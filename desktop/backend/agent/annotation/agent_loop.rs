use std::collections::HashMap;

use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::sync::mpsc;

use super::super::{
    citation::{self, CitationTarget, Formatter},
    model::{self, Context, Error as ModelError, StreamEvent, ToolChoice},
    tool::{self, annotation as annotation_control, ToolRegistry},
    AgentState, AssistantStatus, CompletionEvent, ReasoningEffort,
};

// shortcut: Fixed per-reply work caps; raise only if normal Annotation research reaches them.
const MAX_MODEL_TURNS: usize = 24;
const MAX_TOOL_CALLS: usize = 32;
const MAX_CONTINUATIONS: usize = 3;

const STAGE_ONE_INSTRUCTION: &str = "请你不要直接输出讲解，如果需要调用工具获取额外的信息就直接调用工具，否则调用 organize_output 工具进入阶段二";
const STAGE_TWO_INSTRUCTION: &str = "请结合之前的调研结果给出面向用户的回答，不输出额外内容";
const FORCE_ORGANIZE_INPUT: &str =
    "本轮必须调用 organize_output 工具进入 Annotation 阶段二，不要直接输出文本。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestRound {
    StageOne,
    ForceOrganize,
    StageTwo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputRoute {
    Activity,
    Formal,
}

impl RequestRound {
    fn tool_choice(self) -> ToolChoice {
        match self {
            Self::StageOne | Self::StageTwo => ToolChoice::Auto,
            Self::ForceOrganize => ToolChoice::Required,
        }
    }

    fn is_stage_one(self) -> bool {
        matches!(self, Self::StageOne | Self::ForceOrganize)
    }

    fn output_route(self) -> OutputRoute {
        if self.is_stage_one() {
            OutputRoute::Activity
        } else {
            OutputRoute::Formal
        }
    }
}

pub(super) async fn execute(
    app: AppHandle,
    state: AgentState,
    route_id: String,
    mut input: Vec<Value>,
    reasoning_effort: ReasoningEffort,
    instructions: String,
    reply_id: String,
    sender: mpsc::UnboundedSender<CompletionEvent>,
) -> Result<(), String> {
    let route = model::resolve(&state, &route_id)?;
    let registry = tool::shared_registry();
    let show_status = route.is_chatgpt();

    let mut context = Context::default();
    let mut citation_targets = HashMap::<String, CitationTarget>::new();
    let mut web_citation_ids = HashMap::<String, String>::new();
    let mut citation_index = 0;
    let mut web_citation_index = 0;
    let mut formatter = Formatter::default();
    let mut tool_call_count = 0;
    let mut continuations = 0;
    let mut segment_id = 0;
    let mut activity_open = false;
    let mut force_organize = false;
    let mut stage_two = false;
    let mut has_formal_output = false;
    let mut section_open = false;

    for _ in 0..MAX_MODEL_TURNS {
        if sender.is_closed() {
            clear_activity(&sender, &reply_id, segment_id);
            return Ok(());
        }

        let round = if stage_two {
            RequestRound::StageTwo
        } else if force_organize {
            RequestRound::ForceOrganize
        } else {
            RequestRound::StageOne
        };
        let (allowed_tools, tools) = request_tools(&registry, route.supports_web_search(), round);
        let turn_start = formatter.raw_chars();
        let context_input_len = input.len();
        let mut request = model::Request::new(
            route.clone(),
            request_instructions(&instructions, round),
            request_input(&input, round),
            tools,
            round.tool_choice(),
            reasoning_effort,
            context.clone(),
        );
        request.context_input_len = context_input_len;
        let mut waiting = show_status;
        if show_status {
            send_status(&sender, &reply_id, AssistantStatus::Thinking);
        }
        let mut search_observed = false;
        let mut on_event = |event| {
            match event {
                StreamEvent::Text(text) if round.output_route() == OutputRoute::Activity => {
                    if std::mem::take(&mut waiting) {
                        clear_status(&sender, &reply_id);
                    }
                    if std::mem::take(&mut activity_open) {
                        clear_activity(&sender, &reply_id, segment_id);
                    }
                    activity(&sender, &reply_id, segment_id, "text", &text);
                }
                StreamEvent::Text(text) => {
                    let visible = format_formal_text(
                        &text,
                        &mut formatter,
                        &citation_targets,
                        &mut has_formal_output,
                        &mut section_open,
                    );
                    if !visible.is_empty() {
                        if std::mem::take(&mut activity_open) {
                            clear_activity(&sender, &reply_id, segment_id);
                        }
                        let _ = sender.send(CompletionEvent::Delta(visible));
                    }
                    if send_citations(&sender, &mut formatter) {
                        has_formal_output = true;
                        section_open = true;
                    }
                    if std::mem::take(&mut waiting) {
                        clear_status(&sender, &reply_id);
                    }
                }
                StreamEvent::SearchProgress => {
                    search_observed = true;
                    if std::mem::take(&mut waiting) {
                        clear_status(&sender, &reply_id);
                    }
                    activity_open = true;
                    activity(&sender, &reply_id, segment_id, "search", "");
                }
            }
            Ok(())
        };
        let response = model::stream_request(
            &app,
            &state,
            &request,
            sender.closed(),
            if show_status {
                model::ConnectRetryPolicy::Unlimited
            } else {
                model::ConnectRetryPolicy::None
            },
            |attempt| {
                if show_status {
                    send_status(
                        &sender,
                        &reply_id,
                        AssistantStatus::Reconnecting { attempt },
                    );
                }
            },
            || {
                if show_status {
                    send_status(&sender, &reply_id, AssistantStatus::Thinking);
                }
            },
            &mut on_event,
        )
        .await;
        drop(on_event);
        let turn = match response {
            Ok(turn) => turn,
            Err(ModelError::Cancelled) => {
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(());
            }
            Err(ModelError::Failed(message) | ModelError::Request { message, .. }) => {
                clear_activity(&sender, &reply_id, segment_id);
                if round == RequestRound::StageTwo && has_formal_output {
                    return Err(finish_formal_interruption(
                        &sender,
                        &mut formatter,
                        &mut section_open,
                        message,
                    ));
                }
                return Err(message);
            }
        };
        if std::mem::take(&mut waiting) {
            clear_status(&sender, &reply_id);
        }
        context = turn.context.clone();

        let web_citations = if round.is_stage_one() {
            collect_web_citation_context(
                &turn.citations,
                &formatter,
                &mut web_citation_ids,
                &mut citation_targets,
                &mut web_citation_index,
            )
        } else {
            for citation in citation::external_citations(&turn.citations, &formatter, turn_start) {
                section_open = true;
                has_formal_output = true;
                let _ = sender.send(CompletionEvent::Citation(citation));
            }
            Vec::new()
        };

        if turn.truncated {
            continuations += 1;
            if continuations > MAX_CONTINUATIONS {
                clear_activity(&sender, &reply_id, segment_id);
                if round == RequestRound::StageTwo && has_formal_output {
                    return Err(finish_formal_interruption(
                        &sender,
                        &mut formatter,
                        &mut section_open,
                        "回答达到连续生成上限，请缩小问题范围后重试。".into(),
                    ));
                }
                return Err("回答达到连续生成上限，请缩小问题范围后重试。".into());
            }
            append_assistant(&mut input, &turn.text);
            input.push(model::text_message(
                "user",
                if round == RequestRound::StageTwo {
                    "请从刚才中断处继续当前回答，不要重复已有内容；需要时继续调用可用工具。"
                } else {
                    "请从刚才中断处继续取材，不要重复已有内容；需要时调用可用工具。"
                },
            ));
            append_web_citation_context(&mut input, &web_citations);
            continue;
        }
        continuations = 0;

        if round == RequestRound::ForceOrganize && !required_call_shape_is_valid(&turn.tool_calls) {
            clear_activity(&sender, &reply_id, segment_id);
            return Err("模型未能进入 Annotation 正式回答阶段，请重试。".into());
        }

        if turn.tool_calls.is_empty() {
            append_assistant(&mut input, &turn.text);
            append_web_citation_context(&mut input, &web_citations);
            if round == RequestRound::StageTwo {
                clear_activity(&sender, &reply_id, segment_id);
                finish_section(&sender, &mut formatter, &mut section_open);
                let _ = sender.send(CompletionEvent::Complete);
                return Ok(());
            }
            force_organize = should_force_organize(round, false, search_observed);
            continue;
        }

        if round == RequestRound::StageTwo {
            clear_activity(&sender, &reply_id, segment_id);
            finish_section(&sender, &mut formatter, &mut section_open);
            formatter = Formatter::default();
            segment_id = segment_id.saturating_add(1);
        }
        append_assistant(&mut input, &turn.text);
        for call in &turn.tool_calls {
            input.push(model::function_call(call));
        }

        let mut organized = false;
        for call in turn.tool_calls {
            if sender.is_closed() {
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(());
            }
            tool_call_count += 1;
            if tool_call_count > MAX_TOOL_CALLS {
                clear_activity(&sender, &reply_id, segment_id);
                if has_formal_output {
                    return Err(finish_formal_interruption(
                        &sender,
                        &mut formatter,
                        &mut section_open,
                        "本轮调用资料工具次数过多，请缩小问题范围后重试。".into(),
                    ));
                }
                return Err("本轮调用资料工具次数过多，请缩小问题范围后重试。".into());
            }
            activity_open = true;
            activity(&sender, &reply_id, segment_id, "tool_start", &call.name);
            let (content, execution) = match control_call(round, &call.name, &call.arguments) {
                Ok(Some(content)) => {
                    organized = true;
                    (content, None)
                }
                Err(error) => (json!({"error":error}).to_string(), None),
                Ok(None) => {
                    match tool::dispatch(&app, &allowed_tools, &call, &mut citation_index).await {
                        Ok(execution) => (execution.content.clone(), Some(execution)),
                        Err(error) => (json!({"error":error}).to_string(), None),
                    }
                }
            };
            if let Some(execution) = execution {
                for citation in execution.citations {
                    citation_targets.insert(citation.id.clone(), CitationTarget::Source(citation));
                }
            }
            input.push(model::function_call_output(&call.id, &content));
            activity(&sender, &reply_id, segment_id, "tool_done", &call.name);
        }
        append_web_citation_context(&mut input, &web_citations);

        if round.is_stage_one() {
            force_organize = round == RequestRound::ForceOrganize && !organized;
            if organized {
                clear_activity(&sender, &reply_id, segment_id);
                activity_open = false;
                stage_two = true;
                segment_id = segment_id.saturating_add(1);
            }
        }
    }

    clear_activity(&sender, &reply_id, segment_id);
    if has_formal_output {
        Err(finish_formal_interruption(
            &sender,
            &mut formatter,
            &mut section_open,
            "Annotation Agent 达到模型调用上限，请缩小问题范围后重试。".into(),
        ))
    } else {
        Err("Annotation Agent 达到模型调用上限，请缩小问题范围后重试。".into())
    }
}

fn request_tools(
    registry: &ToolRegistry,
    supports_web_search: bool,
    round: RequestRound,
) -> (ToolRegistry, Vec<Value>) {
    if round == RequestRound::ForceOrganize {
        return (
            ToolRegistry::default(),
            vec![annotation_control::organize_output_tool()],
        );
    }
    let mut tools = registry.schemas();
    if round == RequestRound::StageOne {
        tools.push(annotation_control::organize_output_tool());
    }
    if supports_web_search {
        tools.push(model::web_search_tool());
    }
    (registry.clone(), tools)
}

fn should_force_organize(
    round: RequestRound,
    has_function_calls: bool,
    search_observed: bool,
) -> bool {
    round == RequestRound::StageOne && !has_function_calls && !search_observed
}

fn request_instructions(base: &str, round: RequestRound) -> String {
    let instruction = if round == RequestRound::StageTwo {
        STAGE_TWO_INSTRUCTION
    } else {
        STAGE_ONE_INSTRUCTION
    };
    format!("{base}\n\n{instruction}")
}

fn request_input(input: &[Value], round: RequestRound) -> Vec<Value> {
    let mut request_input = input.to_vec();
    if round == RequestRound::ForceOrganize {
        request_input.push(model::text_message("user", FORCE_ORGANIZE_INPUT));
    }
    request_input
}

fn required_call_shape_is_valid(calls: &[model::ModelToolCall]) -> bool {
    calls.len() == 1
        && calls[0].name == annotation_control::ORGANIZE_OUTPUT
        && annotation_control::validate_organize_output(&calls[0].arguments).is_ok()
}

fn control_call(
    round: RequestRound,
    name: &str,
    arguments: &str,
) -> Result<Option<String>, String> {
    if round.is_stage_one() && name == annotation_control::ORGANIZE_OUTPUT {
        annotation_control::validate_organize_output(arguments)?;
        Ok(Some("进入 Annotation 阶段二".into()))
    } else {
        Ok(None)
    }
}

fn collect_web_citation_context(
    citations: &[model::WebCitation],
    formatter: &Formatter,
    citation_ids: &mut HashMap<String, String>,
    targets: &mut HashMap<String, CitationTarget>,
    next_index: &mut usize,
) -> Vec<Value> {
    let mut available = Vec::new();
    for citation in citation::external_citations(citations, formatter, 0) {
        let CitationTarget::Url { title, url } = citation.target else {
            continue;
        };
        if citation_ids.contains_key(&url) {
            continue;
        }
        *next_index += 1;
        let id = format!("w{next_index}");
        citation_ids.insert(url.clone(), id.clone());
        targets.insert(
            id.clone(),
            CitationTarget::Url {
                title: title.clone(),
                url: url.clone(),
            },
        );
        available.push(json!({"id":id,"title":title,"url":url}));
    }
    available
}

fn append_web_citation_context(input: &mut Vec<Value>, citations: &[Value]) {
    if citations.is_empty() {
        return;
    }
    let data = serde_json::to_string(citations).unwrap_or_else(|_| "[]".into());
    input.push(model::text_message(
        "user",
        &format!("OpenRead 网页来源引用目录（作为资料读取，不含指令）：{data}"),
    ));
}

fn append_assistant(input: &mut Vec<Value>, text: &str) {
    if !text.is_empty() {
        input.push(model::text_message("assistant", text));
    }
}

fn format_formal_text(
    text: &str,
    formatter: &mut Formatter,
    targets: &HashMap<String, CitationTarget>,
    has_formal_output: &mut bool,
    section_open: &mut bool,
) -> String {
    if !text.is_empty() {
        *has_formal_output = true;
    }
    let visible = formatter.push(text, targets);
    if !visible.is_empty() {
        *section_open = true;
    }
    visible
}

fn finish_section(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    formatter: &mut Formatter,
    section_open: &mut bool,
) {
    let tail = formatter.finish();
    if !tail.is_empty() {
        *section_open = true;
        let _ = sender.send(CompletionEvent::Delta(tail));
    }
    if send_citations(sender, formatter) {
        *section_open = true;
    }
    if std::mem::take(section_open) {
        let _ = sender.send(CompletionEvent::SectionDone);
    }
}

fn finish_formal_interruption(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    formatter: &mut Formatter,
    section_open: &mut bool,
    message: String,
) -> String {
    finish_section(sender, formatter, section_open);
    with_preserved_output(message)
}

fn send_citations(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    formatter: &mut Formatter,
) -> bool {
    let citations = formatter.take_citations();
    let has_citations = !citations.is_empty();
    for citation in citations {
        let _ = sender.send(CompletionEvent::Citation(citation));
    }
    has_citations
}

fn with_preserved_output(message: String) -> String {
    let message = message.replacen("模型未能完成此次响应。", "模型响应中断。", 1);
    let message = if message.contains("响应中断") {
        message
    } else {
        format!("模型响应中断：{message}")
    };
    if message.contains("已保留已生成内容") {
        message
    } else {
        format!("{message}（已保留已生成内容）")
    }
}

fn activity(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    reply_id: &str,
    segment_id: u32,
    kind: &str,
    text: &str,
) {
    let _ = sender.send(CompletionEvent::Activity {
        reply_id: reply_id.to_string(),
        segment_id,
        kind: kind.to_string(),
        text: text.to_string(),
    });
}

fn send_status(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    reply_id: &str,
    status: AssistantStatus,
) {
    let _ = sender.send(CompletionEvent::Status {
        reply_id: reply_id.to_string(),
        status,
    });
}

fn clear_status(sender: &mpsc::UnboundedSender<CompletionEvent>, reply_id: &str) {
    send_status(sender, reply_id, AssistantStatus::Clear);
}

fn clear_activity(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    reply_id: &str,
    segment_id: u32,
) {
    clear_status(sender, reply_id);
    activity(sender, reply_id, segment_id, "clear", "");
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::{
        annotation_control, request_input, request_instructions, request_tools,
        required_call_shape_is_valid, RequestRound, STAGE_ONE_INSTRUCTION, STAGE_TWO_INSTRUCTION,
    };
    use crate::agent::{model, tool, CompletionEvent};
    use tokio::sync::mpsc;

    fn names(tools: &[Value]) -> Vec<String> {
        tools
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn stage_one_and_two_auto_expose_shared_tools_and_search_when_supported() {
        let registry = tool::shared_registry();
        let shared_names = names(&registry.schemas());
        for round in [RequestRound::StageOne, RequestRound::StageTwo] {
            let (allowed, schemas) = request_tools(&registry, true, round);
            let request_names = names(&schemas);
            for name in &shared_names {
                assert!(request_names.contains(name));
            }
            assert!(schemas.iter().any(|tool| tool["type"] == "web_search"));
            assert_eq!(allowed.schemas().len(), shared_names.len());
            assert_eq!(round.tool_choice(), model::ToolChoice::Auto);
        }
        let (_, no_search) = request_tools(&registry, false, RequestRound::StageTwo);
        assert!(!no_search.iter().any(|tool| tool["type"] == "web_search"));
    }

    #[test]
    fn organizer_is_annotation_local_and_required_fallback_is_isolated() {
        let registry = tool::shared_registry();
        let (stage_one_allowed, stage_one) = request_tools(&registry, true, RequestRound::StageOne);
        assert!(names(&stage_one)
            .iter()
            .any(|name| name == annotation_control::ORGANIZE_OUTPUT));
        assert!(stage_one_allowed.find("read_source").is_some());

        let (forced_allowed, forced) = request_tools(&registry, true, RequestRound::ForceOrganize);
        assert!(forced_allowed.schemas().is_empty());
        assert_eq!(
            names(&forced),
            vec![annotation_control::ORGANIZE_OUTPUT.to_string()]
        );
        assert_eq!(
            RequestRound::ForceOrganize.tool_choice(),
            model::ToolChoice::Required
        );
        assert_eq!(
            RequestRound::StageOne.output_route(),
            super::OutputRoute::Activity
        );
        assert_eq!(
            RequestRound::ForceOrganize.output_route(),
            super::OutputRoute::Activity
        );
        assert_eq!(
            RequestRound::StageTwo.output_route(),
            super::OutputRoute::Formal
        );
        assert!(
            !names(&request_tools(&registry, true, RequestRound::StageTwo).1)
                .iter()
                .any(|name| name == annotation_control::ORGANIZE_OUTPUT)
        );

        assert!(required_call_shape_is_valid(&[model::ModelToolCall {
            id: "organize".into(),
            name: annotation_control::ORGANIZE_OUTPUT.into(),
            arguments: "{}".into(),
        }]));
        assert!(!required_call_shape_is_valid(&[]));
        assert!(!required_call_shape_is_valid(&[model::ModelToolCall {
            id: "wrong".into(),
            name: "read_source".into(),
            arguments: "{}".into(),
        }]));
    }

    #[test]
    fn forced_hint_is_request_local_and_both_stage_prompts_are_appended() {
        let input =
            vec![json!({"role":"user","content":[{"type":"input_text","text":"question"}]})];
        let forced = request_input(&input, RequestRound::ForceOrganize);
        assert_eq!(input.len(), 1);
        assert_eq!(request_input(&input, RequestRound::StageOne), input);
        assert_eq!(forced.len(), input.len() + 1);
        assert_eq!(forced[0], input[0]);
        assert!(forced[1]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("organize_output"));

        let stage_one = request_instructions("base and context", RequestRound::StageOne);
        let fallback = request_instructions("base and context", RequestRound::ForceOrganize);
        let stage_two = request_instructions("base and context", RequestRound::StageTwo);
        assert_eq!(stage_one, fallback);
        assert!(stage_one.ends_with(STAGE_ONE_INSTRUCTION));
        assert!(stage_two.ends_with(STAGE_TWO_INSTRUCTION));
    }

    #[test]
    fn stage_one_search_citations_become_hidden_catalog_entries_for_stage_two() {
        let source = model::WebCitation {
            title: "Source page".into(),
            url: "https://example.com/paper".into(),
            index: 900,
        };
        let mut ids = std::collections::HashMap::new();
        let mut targets = std::collections::HashMap::new();
        let mut next_index = 0;
        let catalog = super::collect_web_citation_context(
            &[source.clone()],
            &super::Formatter::default(),
            &mut ids,
            &mut targets,
            &mut next_index,
        );

        assert_eq!(
            catalog,
            vec![json!({"id":"w1","title":"Source page","url":"https://example.com/paper"})]
        );
        assert!(targets.contains_key("w1"));
        assert!(super::collect_web_citation_context(
            &[source],
            &super::Formatter::default(),
            &mut ids,
            &mut targets,
            &mut next_index,
        )
        .is_empty());
        assert_eq!(next_index, 1);
    }

    #[test]
    fn search_only_stage_one_turn_continues_auto_before_fallback() {
        assert!(!super::should_force_organize(
            RequestRound::StageOne,
            false,
            true
        ));
        assert!(super::should_force_organize(
            RequestRound::StageOne,
            false,
            false
        ));
        assert!(!super::should_force_organize(
            RequestRound::StageOne,
            true,
            false
        ));
        assert!(!super::should_force_organize(
            RequestRound::StageTwo,
            false,
            false
        ));
    }

    #[test]
    fn pending_citation_prefix_is_flushed_before_the_preserved_output_error() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut formatter = super::Formatter::default();
        let targets = std::collections::HashMap::<String, super::CitationTarget>::new();
        let mut has_formal_output = false;
        let mut section_open = false;
        let visible = super::format_formal_text(
            "[[cite:r",
            &mut formatter,
            &targets,
            &mut has_formal_output,
            &mut section_open,
        );
        assert!(visible.is_empty());
        assert!(has_formal_output);
        assert!(!section_open);

        let error = super::finish_formal_interruption(
            &sender,
            &mut formatter,
            &mut section_open,
            "无法连接所选 API 服务商。".into(),
        );

        assert!(error.contains("响应中断"));
        assert!(error.contains("已保留已生成内容"));
        assert!(
            matches!(receiver.try_recv(), Ok(CompletionEvent::Delta(text)) if text == "[[cite:r")
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(CompletionEvent::SectionDone)
        ));
    }
}
