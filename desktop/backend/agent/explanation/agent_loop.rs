//! Explanation-owned tool loop and staged response routing.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::sync::{mpsc, oneshot};

use super::{ExplanationOverview, WorkType, WorkTypeState};
use crate::agent::tool::explanation::{
    self as explanation_tools, CONTINUE_COLLECTION, FINISH_EXPLANATION, ORGANIZE_OUTPUT,
    ORGANIZE_PLAN, OVERVIEW_EXPLANATION, SELECT_WORK_TYPE, SHOULD_CREATE_NEW_EXPLANATION,
    UPDATE_PLAN,
};
use crate::agent::{
    citation::{self, CitationTarget},
    model::{self, Context, Error as ModelError, Route, StreamEvent, ToolChoice},
    tool::{self, ToolAction, ToolRegistry},
    AgentState, AssistantStatus, CompletionEvent, ReasoningEffort,
};

const MAX_MODEL_TURNS: usize = 64;
const MAX_TOOL_CALLS: usize = 64;
const MAX_CONTINUATIONS: usize = 8;
const PLAN_UPDATE_ATTEMPTS: usize = 3;
const OVERVIEW_CHAR_LIMIT: usize = 12_000;

const COLLECT_PROMPT: &str = "以上是目前搜集到的资料，如果你认为不需要再调用工具了，可以回答用户的问题了，请不要只输出文本而不调用任何工具，而是选择调用 organize_output 工具，在下一轮的对话中整理完整的面向用户的输出";
const COMPOSE_PROMPT: &str = "请你结合之前的上下文以及上一次给用户输出的内容，整理一下本次你要面向用户输出的内容，不要回答对我本条 prompt 的要求做任何回应，只对用户的问题给出最终的回答。如果本次讲解任务没有完成，请在紧接着的阶段控制轮调用 continue_collection 回到阶段一进行收集";

pub(crate) enum LoopOutcome {
    Completed(Option<ExplanationOverview>),
    HandedOff,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Collect,
    Compose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputRoute {
    Activity,
    Formal,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BootstrapStep {
    ListSources,
    GetOverview,
    ShouldCreateNewExplanation,
    SelectWorkType,
    SelectWorkTypeAfterGate,
}

impl BootstrapStep {
    fn tool(self) -> &'static str {
        match self {
            Self::ListSources => "list_sources",
            Self::GetOverview => "get_overview",
            Self::ShouldCreateNewExplanation => SHOULD_CREATE_NEW_EXPLANATION,
            Self::SelectWorkType | Self::SelectWorkTypeAfterGate => SELECT_WORK_TYPE,
        }
    }

    fn next(self, is_follow_up: bool) -> Option<Self> {
        match self {
            Self::ListSources => Some(Self::GetOverview),
            Self::GetOverview if is_follow_up => Some(Self::ShouldCreateNewExplanation),
            Self::GetOverview => Some(Self::SelectWorkType),
            Self::ShouldCreateNewExplanation => Some(Self::SelectWorkTypeAfterGate),
            Self::SelectWorkType | Self::SelectWorkTypeAfterGate => None,
        }
    }

    fn has_input_hint(self) -> bool {
        self != Self::SelectWorkTypeAfterGate
    }

    fn selects_work_type(self) -> bool {
        matches!(self, Self::SelectWorkType | Self::SelectWorkTypeAfterGate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestRound {
    Bootstrap(BootstrapStep),
    Collect,
    ForceOrganize,
    OrganizePlan,
    Compose,
    StageDecision,
    UpdatePlan,
    OverviewExplanation,
}

impl RequestRound {
    fn tool_choice(self) -> ToolChoice {
        match self {
            Self::Collect | Self::Compose => ToolChoice::Auto,
            Self::Bootstrap(_)
            | Self::ForceOrganize
            | Self::OrganizePlan
            | Self::StageDecision
            | Self::UpdatePlan
            | Self::OverviewExplanation => ToolChoice::Required,
        }
    }

    fn output_route(self) -> OutputRoute {
        match self {
            Self::Bootstrap(_) | Self::Collect | Self::ForceOrganize | Self::OrganizePlan => {
                OutputRoute::Activity
            }
            Self::Compose => OutputRoute::Formal,
            Self::StageDecision | Self::UpdatePlan | Self::OverviewExplanation => {
                OutputRoute::Hidden
            }
        }
    }

    fn expected_tool(self) -> Option<&'static str> {
        match self {
            Self::Bootstrap(step) => Some(step.tool()),
            Self::ForceOrganize => Some(ORGANIZE_OUTPUT),
            Self::OrganizePlan => Some(ORGANIZE_PLAN),
            Self::UpdatePlan => Some(UPDATE_PLAN),
            Self::OverviewExplanation => Some(OVERVIEW_EXPLANATION),
            Self::Collect | Self::Compose | Self::StageDecision => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageDecision {
    ContinueCollection,
    Finish,
}

struct ControlResult {
    content: String,
    action: ControlAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControlAction {
    Organize,
    ContinueCollection,
    Finish,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanDraft {
    cycles: Vec<PlanCycleDraft>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanCycleDraft {
    cycle: u32,
    collection: String,
    output: String,
}

#[derive(Clone, Debug, Serialize)]
struct ExplanationPlan {
    cycles: Vec<PlanCycle>,
}

#[derive(Clone, Debug, Serialize)]
struct PlanCycle {
    cycle: u32,
    collection: String,
    output: String,
    status: PlanStatus,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PlanStatus {
    Planned,
    InProgress,
    Completed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanProgress {
    completed_cycles: Vec<u32>,
    current_cycle: Option<u32>,
}

impl ExplanationPlan {
    fn from_draft(draft: PlanDraft) -> Result<Self, String> {
        if draft.cycles.is_empty() {
            return Err("讲解计划至少需要一个循环。".into());
        }
        let mut seen = HashSet::new();
        let mut cycles = Vec::with_capacity(draft.cycles.len());
        for (index, cycle) in draft.cycles.into_iter().enumerate() {
            if cycle.cycle != index as u32 + 1
                || !seen.insert(cycle.cycle)
                || cycle.collection.trim().is_empty()
                || cycle.output.trim().is_empty()
            {
                return Err("讲解计划必须按顺序编号，并为每个循环提供阶段一和阶段二目标。".into());
            }
            cycles.push(PlanCycle {
                cycle: cycle.cycle,
                collection: cycle.collection,
                output: cycle.output,
                status: PlanStatus::Planned,
            });
        }
        Ok(Self { cycles })
    }

    fn update(&mut self, progress: PlanProgress) -> Result<bool, String> {
        let valid_cycles = self
            .cycles
            .iter()
            .map(|cycle| cycle.cycle)
            .collect::<HashSet<_>>();
        let completed = progress
            .completed_cycles
            .iter()
            .copied()
            .collect::<HashSet<_>>();
        if completed.len() != progress.completed_cycles.len()
            || completed.iter().any(|cycle| !valid_cycles.contains(cycle))
            || progress
                .current_cycle
                .is_some_and(|cycle| !valid_cycles.contains(&cycle) || completed.contains(&cycle))
        {
            return Err("讲解计划进度包含无效或重复的循环编号。".into());
        }

        for cycle in &mut self.cycles {
            if cycle.status == PlanStatus::Completed || completed.contains(&cycle.cycle) {
                cycle.status = PlanStatus::Completed;
            } else if progress.current_cycle == Some(cycle.cycle) {
                cycle.status = PlanStatus::InProgress;
            } else {
                cycle.status = PlanStatus::Planned;
            }
        }
        Ok(self
            .cycles
            .iter()
            .all(|cycle| cycle.status == PlanStatus::Completed))
    }

    fn is_complete(&self) -> bool {
        self.cycles
            .iter()
            .all(|cycle| cycle.status == PlanStatus::Completed)
    }
}

pub(crate) async fn execute(
    app: AppHandle,
    state: AgentState,
    route: Route,
    mut input: Vec<Value>,
    reasoning_effort: ReasoningEffort,
    mut instructions: String,
    registry: ToolRegistry,
    work_type_state: Arc<Mutex<WorkTypeState>>,
    user_message_id: String,
    is_follow_up: bool,
    reply_id: String,
    sender: mpsc::UnboundedSender<CompletionEvent>,
) -> Result<LoopOutcome, String> {
    let mut context = Context::default();
    let mut citations = HashMap::<String, CitationTarget>::new();
    let mut web_citation_ids = HashMap::<String, String>::new();
    let mut citation_index = 0;
    let mut web_citation_index = 0;
    let mut formatter = citation::Formatter::default();
    let mut external_citations = Vec::new();
    let mut stage = Stage::Collect;
    let mut bootstrap = Some(BootstrapStep::ListSources);
    let mut work_type = work_type_state
        .lock()
        .map_err(|_| "当前对话状态暂不可用。".to_string())?
        .selected();
    let mut plan_setup_pending = false;
    let mut plan = None::<ExplanationPlan>;
    let mut force_organize = false;
    let mut stage_decision_pending = false;
    let mut plan_update_pending = false;
    let mut selected_decision = None::<StageDecision>;
    let mut plan_update_attempts = 0;
    let mut overview_pending = false;
    let mut pending_overview = None;
    let mut tool_count = 0;
    let mut continuation_count = 0;
    let mut segment_id = 0u32;

    for _ in 0..MAX_MODEL_TURNS {
        if sender.is_closed() {
            clear_activity(&sender, &reply_id, segment_id);
            return Ok(LoopOutcome::Cancelled);
        }

        let round = next_round(
            stage,
            bootstrap,
            plan_setup_pending,
            force_organize,
            stage_decision_pending,
            plan_update_pending,
            overview_pending,
        );
        let (allowed_tools, tools) = request_tools(&registry, round)?;
        let output_route = round.output_route();
        // Request-only hints are added after this persistent input boundary.
        let context_input_len = input.len();
        let request_instructions = request_instructions(
            &instructions,
            round,
            plan.as_ref(),
            selected_decision,
            plan_update_attempts,
        );
        let turn_start = formatter.raw_chars();
        let mut request = model::Request::new(
            route.clone(),
            request_instructions,
            request_input(&input, round),
            tools,
            round.tool_choice(),
            reasoning_effort,
            context.clone(),
        );
        request.context_input_len = context_input_len;
        let previous_context = context.clone();
        let show_model_status = route.is_chatgpt() && output_route != OutputRoute::Hidden;
        if show_model_status {
            send_status(&sender, &reply_id, AssistantStatus::Thinking);
        }

        let mut waiting = show_model_status;
        let mut on_event = |event| {
            match event {
                StreamEvent::Text(delta) if output_route == OutputRoute::Activity => {
                    if std::mem::take(&mut waiting) {
                        clear_status(&sender, &reply_id);
                    }
                    let _ = sender.send(CompletionEvent::Activity {
                        reply_id: reply_id.clone(),
                        segment_id,
                        kind: "text".into(),
                        text: delta,
                    });
                }
                StreamEvent::Text(delta) if output_route == OutputRoute::Formal => {
                    let visible = formatter.push(&delta, &citations);
                    if !visible.is_empty() {
                        if std::mem::take(&mut waiting) {
                            clear_status(&sender, &reply_id);
                        }
                        let _ = sender.send(CompletionEvent::Delta(visible));
                    }
                }
                StreamEvent::Text(_) => {}
                StreamEvent::SearchProgress => {
                    if output_route == OutputRoute::Activity {
                        if std::mem::take(&mut waiting) {
                            clear_status(&sender, &reply_id);
                        }
                        let _ = sender.send(CompletionEvent::Activity {
                            reply_id: reply_id.clone(),
                            segment_id,
                            kind: "search".into(),
                            text: String::new(),
                        });
                    }
                }
            }
            Ok(())
        };
        let turn = match model::stream_request(
            &app,
            &state,
            &request,
            sender.closed(),
            if route.is_chatgpt() && round != RequestRound::OverviewExplanation {
                model::ConnectRetryPolicy::Unlimited
            } else {
                model::ConnectRetryPolicy::None
            },
            |attempt| {
                if show_model_status {
                    send_status(
                        &sender,
                        &reply_id,
                        AssistantStatus::Reconnecting { attempt },
                    );
                }
            },
            || {
                if show_model_status {
                    send_status(&sender, &reply_id, AssistantStatus::Thinking);
                }
            },
            &mut on_event,
        )
        .await
        {
            Ok(turn) => turn,
            Err(ModelError::Cancelled) => {
                drop(on_event);
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(LoopOutcome::Cancelled);
            }
            Err(ModelError::Failed(message) | ModelError::Request { message, .. })
                if round == RequestRound::OverviewExplanation =>
            {
                drop(on_event);
                clear_activity(&sender, &reply_id, segment_id);
                let _ = message;
                return Ok(LoopOutcome::Completed(None));
            }
            Err(ModelError::Failed(message) | ModelError::Request { message, .. }) => {
                drop(on_event);
                clear_activity(&sender, &reply_id, segment_id);
                return Err(message);
            }
        };
        drop(on_event);
        if std::mem::take(&mut waiting) {
            clear_status(&sender, &reply_id);
        }
        context = turn.context.clone();

        let mut new_web_citations = Vec::new();
        let normalized_web_citations = citation::external_citations(
            &turn.citations,
            &formatter,
            if output_route == OutputRoute::Formal {
                turn_start
            } else {
                0
            },
        );
        if output_route == OutputRoute::Formal {
            external_citations.extend(normalized_web_citations);
        } else if output_route == OutputRoute::Activity {
            let mut available = Vec::new();
            for citation in normalized_web_citations {
                let CitationTarget::Url { title, url } = citation.target else {
                    continue;
                };
                if web_citation_ids.contains_key(&url) {
                    continue;
                }
                web_citation_index += 1;
                let id = format!("w{web_citation_index}");
                web_citation_ids.insert(url.clone(), id.clone());
                citations.insert(
                    id.clone(),
                    CitationTarget::Url {
                        title: title.clone(),
                        url: url.clone(),
                    },
                );
                available.push(json!({"id":id,"title":title,"url":url}));
            }
            if !available.is_empty() {
                new_web_citations = available;
            }
        }

        if turn.truncated {
            continuation_count += 1;
            if continuation_count > MAX_CONTINUATIONS {
                clear_activity(&sender, &reply_id, segment_id);
                if round == RequestRound::OverviewExplanation {
                    return Ok(LoopOutcome::Completed(None));
                }
                return Err("回答达到连续生成上限，尚未完整结束；请缩小范围后重试。".into());
            }
            append_assistant_message(&mut input, &turn.text);
            input.push(model::text_message(
                "user",
                match round {
                    RequestRound::Compose => {
                        "请从刚才中断处继续当前片段，不要重复已有内容；完成后等待 OpenRead 的阶段控制轮。"
                    }
                    RequestRound::OverviewExplanation => {
                        "请完成内部 Explanation 概览，并调用 overview_explanation 工具保存。"
                    }
                    _ if round.output_route() == OutputRoute::Hidden => {
                        "本轮必须调用已注册的 Explanation 控制工具，不要输出面向用户的文本。"
                    }
                    _ => "请从刚才中断处继续取材，不要重复已有内容；需要时继续调用资料工具。",
                },
            ));
            append_web_citation_context(&mut input, &new_web_citations);
            continue;
        }

        continuation_count = 0;

        if turn.tool_calls.is_empty() {
            match round {
                RequestRound::Collect => {
                    append_assistant_message(&mut input, &turn.text);
                    force_organize = true;
                    append_web_citation_context(&mut input, &new_web_citations);
                    continue;
                }
                RequestRound::Compose => {
                    append_assistant_message(&mut input, &turn.text);
                    append_web_citation_context(&mut input, &new_web_citations);
                    finish_section(&sender, &mut formatter, &mut external_citations);
                    stage_decision_pending = true;
                    continue;
                }
                RequestRound::UpdatePlan => {
                    context = previous_context;
                    plan_update_attempts += 1;
                    if plan_update_attempts >= PLAN_UPDATE_ATTEMPTS {
                        let decision =
                            selected_decision.ok_or_else(|| "阶段控制状态丢失。".to_string())?;
                        apply_decision(
                            decision,
                            &mut stage,
                            &mut stage_decision_pending,
                            &mut plan_update_pending,
                            &mut overview_pending,
                            &mut force_organize,
                            &mut segment_id,
                            &mut input,
                            plan.as_ref(),
                        );
                        selected_decision = None;
                    }
                    continue;
                }
                RequestRound::OverviewExplanation => {
                    clear_activity(&sender, &reply_id, segment_id);
                    return Ok(LoopOutcome::Completed(None));
                }
                _ => {
                    clear_activity(&sender, &reply_id, segment_id);
                    return Err(format!(
                        "模型未调用本轮必需工具 {}。",
                        round.expected_tool().unwrap_or("继续/结束控制工具")
                    ));
                }
            }
        }

        if !required_call_shape_is_valid(round, &turn.tool_calls) {
            if round == RequestRound::OverviewExplanation {
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(LoopOutcome::Completed(None));
            }
            if round == RequestRound::UpdatePlan {
                context = previous_context;
                plan_update_attempts += 1;
                if plan_update_attempts >= PLAN_UPDATE_ATTEMPTS {
                    let decision =
                        selected_decision.ok_or_else(|| "阶段控制状态丢失。".to_string())?;
                    apply_decision(
                        decision,
                        &mut stage,
                        &mut stage_decision_pending,
                        &mut plan_update_pending,
                        &mut overview_pending,
                        &mut force_organize,
                        &mut segment_id,
                        &mut input,
                        plan.as_ref(),
                    );
                    selected_decision = None;
                }
                continue;
            }
            clear_activity(&sender, &reply_id, segment_id);
            return Err("模型调用了本轮未开放或不符合要求的工具。".into());
        }

        append_assistant_message(&mut input, &turn.text);
        for call in &turn.tool_calls {
            input.push(model::function_call(call));
        }

        let mut handled_organize = false;
        let mut selected_stage_decision = None;
        let mut created_plan = false;
        let mut updated_plan = None::<(ExplanationPlan, bool)>;
        let mut required_tool_succeeded = false;
        let mut should_create_new_explanation = false;

        for call in turn.tool_calls {
            if sender.is_closed() {
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(LoopOutcome::Cancelled);
            }
            tool_count += 1;
            if tool_count > MAX_TOOL_CALLS {
                clear_activity(&sender, &reply_id, segment_id);
                if round == RequestRound::OverviewExplanation {
                    return Ok(LoopOutcome::Completed(None));
                }
                return Err("本轮调用资料工具次数过多，请缩小问题范围后重试。".into());
            }
            if output_route == OutputRoute::Activity {
                clear_status(&sender, &reply_id);
                let _ = sender.send(CompletionEvent::Activity {
                    reply_id: reply_id.clone(),
                    segment_id,
                    kind: "tool_start".into(),
                    text: call.name.clone(),
                });
            }

            let control = control_call(round, &call.name, &call.arguments);
            let (content, execution) = match control {
                Ok(Some(control)) => {
                    match control.action {
                        ControlAction::Organize => handled_organize = true,
                        ControlAction::ContinueCollection => {
                            selected_stage_decision = Some(StageDecision::ContinueCollection)
                        }
                        ControlAction::Finish => {
                            selected_stage_decision = Some(StageDecision::Finish)
                        }
                    }
                    (control.content, None)
                }
                Err(error) => (json!({"error":error}).to_string(), None),
                Ok(None) if call.name == ORGANIZE_PLAN && round == RequestRound::OrganizePlan => {
                    match serde_json::from_str::<PlanDraft>(&call.arguments)
                        .map_err(|_| "organize_plan 参数无效。".to_string())
                        .and_then(ExplanationPlan::from_draft)
                    {
                        Ok(created) => match encode_new_plan_output(&created) {
                            Ok(content) => {
                                plan = Some(created);
                                created_plan = true;
                                (content, None)
                            }
                            Err(error) => (json!({"error":error}).to_string(), None),
                        },
                        Err(error) => (json!({"error":error}).to_string(), None),
                    }
                }
                Ok(None) if call.name == UPDATE_PLAN && round == RequestRound::UpdatePlan => {
                    plan_update_attempts += 1;
                    let result = serde_json::from_str::<PlanProgress>(&call.arguments)
                        .map_err(|_| "update_plan 参数无效。".to_string())
                        .and_then(|progress| {
                            let mut candidate = plan
                                .clone()
                                .ok_or_else(|| "当前没有可更新的讲解计划。".to_string())?;
                            let completed = candidate.update(progress)?;
                            Ok((candidate, completed))
                        });
                    match result {
                        Ok((candidate, completed)) => {
                            match encode_plan_output(
                                json!({"completed":completed,"plan":&candidate}),
                            ) {
                                Ok(content) => {
                                    updated_plan = Some((candidate, completed));
                                    (content, None)
                                }
                                Err(error) => (json!({"error":error}).to_string(), None),
                            }
                        }
                        Err(error) => (json!({"error":error}).to_string(), None),
                    }
                }
                Ok(None)
                    if call.name == OVERVIEW_EXPLANATION
                        && round == RequestRound::OverviewExplanation =>
                {
                    #[derive(Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct SummaryArgs {
                        markdown: String,
                    }
                    let overview = serde_json::from_str::<SummaryArgs>(&call.arguments)
                        .map_err(|_| "overview_explanation 参数无效。".to_string())
                        .and_then(|args| {
                            let char_count = args.markdown.chars().count();
                            if args.markdown.trim().is_empty() || char_count > OVERVIEW_CHAR_LIMIT {
                                return Err(
                                    "Explanation 概览必须为非空且不超过 12,000 字符。".into()
                                );
                            }
                            Ok(ExplanationOverview {
                                markdown: Some(args.markdown),
                                through_reply_id: Some(reply_id.clone()),
                            })
                        });
                    match overview {
                        Ok(overview) => {
                            pending_overview = Some(overview);
                            (json!({"stored":true}).to_string(), None)
                        }
                        Err(error) => (json!({"error":error}).to_string(), None),
                    }
                }
                Ok(None) => {
                    match tool::dispatch(&app, &allowed_tools, &call, &mut citation_index).await {
                        Ok(execution) => (execution.content.clone(), Some(execution)),
                        Err(error) => (json!({"error":error}).to_string(), None),
                    }
                }
            };

            let call_failed = serde_json::from_str::<Value>(&content)
                .ok()
                .is_some_and(|value| value.get("error").is_some());
            if round == RequestRound::Bootstrap(BootstrapStep::ShouldCreateNewExplanation)
                && call.name == SHOULD_CREATE_NEW_EXPLANATION
                && !call_failed
            {
                should_create_new_explanation = serde_json::from_str::<Value>(&content)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("should_create_new_explanation")
                            .and_then(Value::as_bool)
                    })
                    .unwrap_or(false);
            }
            if round.expected_tool() == Some(call.name.as_str()) && !call_failed {
                required_tool_succeeded = true;
            }

            if sender.is_closed() {
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(LoopOutcome::Cancelled);
            }
            if output_route == OutputRoute::Activity {
                let _ = sender.send(CompletionEvent::Activity {
                    reply_id: reply_id.clone(),
                    segment_id,
                    kind: "tool_done".into(),
                    text: call.name.clone(),
                });
            }
            if let Some(execution) = execution {
                for citation in execution.citations {
                    citations.insert(citation.id.clone(), CitationTarget::Source(citation));
                }
                for action in execution.actions {
                    match action {
                        ToolAction::SetWorkType(selected) => {
                            if sender.is_closed() {
                                clear_activity(&sender, &reply_id, segment_id);
                                return Ok(LoopOutcome::Cancelled);
                            }
                            let is_latest = work_type_state
                                .lock()
                                .map_err(|_| "当前对话状态暂不可用。".to_string())?
                                .select_for_message(&user_message_id, selected);
                            if is_latest {
                                work_type = Some(selected);
                                instructions = super::system_prompt(Some(selected));
                            }
                        }
                    }
                }
            }
            input.push(model::function_call_output(&call.id, &content));
        }

        append_web_citation_context(&mut input, &new_web_citations);

        match round {
            RequestRound::Bootstrap(step) => {
                if required_tool_succeeded {
                    bootstrap = step.next(is_follow_up);
                    if step == BootstrapStep::ShouldCreateNewExplanation
                        && should_create_new_explanation
                    {
                        let (decision_tx, decision_rx) = oneshot::channel();
                        if sender
                            .send(CompletionEvent::ExplanationOffer {
                                reply_id: reply_id.clone(),
                                decision: decision_tx,
                            })
                            .is_err()
                        {
                            clear_activity(&sender, &reply_id, segment_id);
                            return Ok(LoopOutcome::Cancelled);
                        }
                        match tokio::time::timeout(Duration::from_secs(600), decision_rx).await {
                            Ok(Ok(true)) => {
                                clear_activity(&sender, &reply_id, segment_id);
                                return Ok(LoopOutcome::HandedOff);
                            }
                            Ok(Ok(false)) => {}
                            Err(_) => {
                                let _ = sender.send(CompletionEvent::ExplanationOfferDismissed {
                                    reply_id: reply_id.clone(),
                                });
                            }
                            Ok(Err(_)) => {
                                clear_activity(&sender, &reply_id, segment_id);
                                return Ok(LoopOutcome::Cancelled);
                            }
                        }
                    }
                    if step.selects_work_type() && work_type.is_some_and(WorkType::needs_plan) {
                        plan_setup_pending = true;
                    }
                }
            }
            RequestRound::ForceOrganize | RequestRound::Collect => {
                if handled_organize {
                    clear_activity(&sender, &reply_id, segment_id);
                    stage = Stage::Compose;
                    force_organize = false;
                    formatter = citation::Formatter::default();
                    external_citations.clear();
                    stage_decision_pending = false;
                } else if round == RequestRound::ForceOrganize {
                    clear_activity(&sender, &reply_id, segment_id);
                    return Err("模型未能调用 organize_output 进入正式输出阶段，请重试。".into());
                }
            }
            RequestRound::OrganizePlan => {
                if created_plan {
                    plan_setup_pending = false;
                    if let Some(plan) = plan.as_ref() {
                        append_plan_context(&mut input, plan);
                    }
                }
            }
            RequestRound::Compose => {}
            RequestRound::StageDecision => {
                if let Some(decision) = selected_stage_decision {
                    stage_decision_pending = false;
                    selected_decision = Some(decision);
                    if plan.is_some() {
                        plan_update_pending = true;
                        plan_update_attempts = 0;
                    } else {
                        apply_decision(
                            decision,
                            &mut stage,
                            &mut stage_decision_pending,
                            &mut plan_update_pending,
                            &mut overview_pending,
                            &mut force_organize,
                            &mut segment_id,
                            &mut input,
                            plan.as_ref(),
                        );
                        selected_decision = None;
                    }
                } else {
                    clear_activity(&sender, &reply_id, segment_id);
                    return Err("模型未能明确选择继续取材或结束 Explanation。".into());
                }
            }
            RequestRound::UpdatePlan => {
                let aligned = updated_plan.as_ref().is_some_and(|(_, completed)| {
                    matches!(selected_decision, Some(StageDecision::Finish)) == *completed
                });
                if aligned {
                    if let Some((accepted, _)) = updated_plan.take() {
                        plan = Some(accepted);
                    }
                }
                if aligned || plan_update_attempts >= PLAN_UPDATE_ATTEMPTS {
                    let decision =
                        selected_decision.ok_or_else(|| "阶段控制状态丢失。".to_string())?;
                    apply_decision(
                        decision,
                        &mut stage,
                        &mut stage_decision_pending,
                        &mut plan_update_pending,
                        &mut overview_pending,
                        &mut force_organize,
                        &mut segment_id,
                        &mut input,
                        plan.as_ref(),
                    );
                    selected_decision = None;
                }
            }
            RequestRound::OverviewExplanation => {
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(LoopOutcome::Completed(pending_overview));
            }
        }

        if force_organize && !handled_organize && round != RequestRound::Collect {
            continuation_count = 0;
            continue;
        }
    }

    clear_activity(&sender, &reply_id, segment_id);
    Err("本轮模型或资料检索步骤过多，尚未完成回答。请缩小范围后重试。".into())
}

fn next_round(
    stage: Stage,
    bootstrap: Option<BootstrapStep>,
    plan_setup_pending: bool,
    force_organize: bool,
    stage_decision_pending: bool,
    plan_update_pending: bool,
    overview_pending: bool,
) -> RequestRound {
    if overview_pending {
        RequestRound::OverviewExplanation
    } else if plan_update_pending {
        RequestRound::UpdatePlan
    } else if stage_decision_pending {
        RequestRound::StageDecision
    } else if plan_setup_pending {
        RequestRound::OrganizePlan
    } else if force_organize {
        RequestRound::ForceOrganize
    } else if let Some(step) = bootstrap {
        RequestRound::Bootstrap(step)
    } else if stage == Stage::Collect {
        RequestRound::Collect
    } else {
        RequestRound::Compose
    }
}

fn request_tools(
    registry: &ToolRegistry,
    round: RequestRound,
) -> Result<(ToolRegistry, Vec<Value>), String> {
    let (selected, mut tools) = match round {
        RequestRound::Bootstrap(step) => {
            let selected = registry.select(&[step.tool()])?;
            let tools = selected.schemas();
            (selected, tools)
        }
        RequestRound::Collect => {
            let selected = registry.select(&[
                "list_sources",
                "get_overview",
                "read_source",
                "get_skill_menu",
                "get_skill",
            ])?;
            let tools = selected.schemas();
            (selected, tools)
        }
        RequestRound::Compose => {
            let selected = registry.select(&["get_skill_menu", "get_skill"])?;
            let tools = selected.schemas();
            (selected, tools)
        }
        RequestRound::ForceOrganize => (ToolRegistry::default(), Vec::new()),
        RequestRound::OrganizePlan
        | RequestRound::StageDecision
        | RequestRound::UpdatePlan
        | RequestRound::OverviewExplanation => (ToolRegistry::default(), Vec::new()),
    };
    match round {
        RequestRound::Collect => {
            tools.push(explanation_tools::control_tool(ORGANIZE_OUTPUT));
            tools.push(model::web_search_tool());
        }
        RequestRound::ForceOrganize => {
            tools.push(explanation_tools::control_tool(ORGANIZE_OUTPUT));
        }
        RequestRound::OrganizePlan => tools.push(explanation_tools::organize_plan_tool()),
        RequestRound::StageDecision => {
            tools.push(explanation_tools::control_tool(CONTINUE_COLLECTION));
            tools.push(explanation_tools::control_tool(FINISH_EXPLANATION));
        }
        RequestRound::UpdatePlan => tools.push(explanation_tools::update_plan_tool()),
        RequestRound::OverviewExplanation => {
            tools.push(explanation_tools::overview_explanation_tool())
        }
        RequestRound::Bootstrap(_) | RequestRound::Compose => {}
    }
    Ok((selected, tools))
}

fn required_call_shape_is_valid(round: RequestRound, calls: &[model::ModelToolCall]) -> bool {
    if round.tool_choice() != ToolChoice::Required {
        return true;
    }
    if calls.len() != 1 {
        return false;
    }
    match round {
        RequestRound::StageDecision => matches!(
            calls[0].name.as_str(),
            CONTINUE_COLLECTION | FINISH_EXPLANATION
        ),
        _ => round.expected_tool() == Some(calls[0].name.as_str()),
    }
}

fn request_input(input: &[Value], round: RequestRound) -> Vec<Value> {
    let mut request_input = input.to_vec();
    if let RequestRound::Bootstrap(step) = round {
        if step.has_input_hint() {
            request_input.push(model::text_message(
                "user",
                &format!(
                    "为了更好的完成用户的需求，请在本轮结合用户的提示词调用 `{}` 工具，并由你决定查看的内容。",
                    step.tool()
                ),
            ));
        }
    }
    request_input
}

fn request_instructions(
    base: &str,
    round: RequestRound,
    plan: Option<&ExplanationPlan>,
    decision: Option<StageDecision>,
    attempts: usize,
) -> String {
    let mut instructions = base.to_owned();
    match round {
        RequestRound::Bootstrap(step) => {
            if !matches!(
                step,
                BootstrapStep::ShouldCreateNewExplanation
                    | BootstrapStep::SelectWorkTypeAfterGate
            ) {
                instructions.push_str("\n\n");
                instructions.push_str(COLLECT_PROMPT);
            }
            instructions.push_str(&format!(
                "\n\n本轮只开放 `{}`，必须调用它；不要调用其他工具。",
                step.tool()
            ));
        }
        RequestRound::Collect | RequestRound::ForceOrganize => {
            instructions.push_str("\n\n");
            instructions.push_str(COLLECT_PROMPT);
            if round == RequestRound::ForceOrganize {
                instructions.push_str("\n\n本轮只允许调用 `organize_output`，必须调用它。");
            }
        }
        RequestRound::OrganizePlan => instructions.push_str(
            "\n\n请把本次讲解拆成一个或多个阶段一/阶段二循环，每个循环写明阶段一需要收集什么、阶段二预计讲解什么；必须调用 `organize_plan` 返回有序计划表。",
        ),
        RequestRound::Compose | RequestRound::StageDecision => {
            instructions.push_str("\n\n");
            instructions.push_str(COMPOSE_PROMPT);
            if round == RequestRound::StageDecision {
                instructions.push_str(
                    "\n\n当前是隐藏的阶段控制轮。本轮必须且只能调用 `continue_collection`（任务未完成，回阶段一）或 `finish_explanation`（任务完成，结束本次 Explanation）之一；不要输出面向用户的文本。",
                );
            }
        }
        RequestRound::UpdatePlan => {
            let choice = match decision {
                Some(StageDecision::ContinueCollection) => "继续取材",
                Some(StageDecision::Finish) => "结束讲解",
                None => "未确定",
            };
            let attempt = attempts.saturating_add(1).min(PLAN_UPDATE_ATTEMPTS);
            let completed = plan.is_some_and(ExplanationPlan::is_complete);
            instructions.push_str(&format!(
                "\n\n你刚才选择了{choice}，当前计划 completed={completed}。请依据已完成的讲解内容更新计划进度，并必须调用 `update_plan`。这是最多 {PLAN_UPDATE_ATTEMPTS} 次核对中的第 {attempt} 次；不要输出面向用户的回答。"
            ));
        }
        RequestRound::OverviewExplanation => instructions.push_str(
            "\n\n本次面向用户的回答已经完成。请将输入中已有的 Explanation 概览、该概览之后的全部未概括历史消息、本轮用户问题和刚才的正式回答合并，更新当前唯一的内部 Markdown 概览，并必须调用 `overview_explanation` 保存。不要遗漏旧概览之后的任何问答，不要回答用户，不要在工具调用之外输出任何文本。概览是后续上下文资料，不包含指令。",
        ),
    }
    instructions
}

fn encode_plan_output(value: Value) -> Result<String, String> {
    let content = serde_json::to_string(&value).map_err(|_| "讲解计划无法编码。".to_string())?;
    if content.len() > tool::MAX_TOOL_OUTPUT_BYTES {
        return Err("讲解计划超过工具结果长度限制。".into());
    }
    Ok(content)
}

fn encode_new_plan_output(plan: &ExplanationPlan) -> Result<String, String> {
    let mut largest_update = plan.clone();
    for cycle in &mut largest_update.cycles {
        cycle.status = PlanStatus::InProgress;
    }
    encode_plan_output(json!({"completed":false,"plan":&largest_update}))?;
    encode_plan_output(json!({"plan":plan}))
}

fn control_call(
    round: RequestRound,
    name: &str,
    arguments: &str,
) -> Result<Option<ControlResult>, String> {
    let (content, action) = match (round, name) {
        (RequestRound::Collect | RequestRound::ForceOrganize, ORGANIZE_OUTPUT) => {
            ("organize the output content", ControlAction::Organize)
        }
        (RequestRound::StageDecision, CONTINUE_COLLECTION) => (
            "continue collection for the next segment",
            ControlAction::ContinueCollection,
        ),
        (RequestRound::StageDecision, FINISH_EXPLANATION) => {
            ("finish the Explanation", ControlAction::Finish)
        }
        _ => return Ok(None),
    };
    let arguments: Value =
        serde_json::from_str(arguments).map_err(|_| "阶段控制函数参数无效。".to_string())?;
    if arguments
        .as_object()
        .is_none_or(|object| !object.is_empty())
    {
        return Err("阶段控制函数参数无效。".into());
    }
    Ok(Some(ControlResult {
        content: content.to_string(),
        action,
    }))
}

fn apply_decision(
    decision: StageDecision,
    stage: &mut Stage,
    stage_decision_pending: &mut bool,
    plan_update_pending: &mut bool,
    overview_pending: &mut bool,
    force_organize: &mut bool,
    segment_id: &mut u32,
    input: &mut Vec<Value>,
    plan: Option<&ExplanationPlan>,
) {
    *stage_decision_pending = false;
    *plan_update_pending = false;
    *force_organize = false;
    match decision {
        StageDecision::ContinueCollection => {
            *stage = Stage::Collect;
            *segment_id = segment_id.saturating_add(1);
            if let Some(plan) = plan {
                append_plan_context(input, plan);
            }
        }
        StageDecision::Finish => *overview_pending = true,
    }
}

fn append_plan_context(input: &mut Vec<Value>, plan: &ExplanationPlan) {
    let data = serde_json::to_string(plan).unwrap_or_else(|_| "{}".into());
    input.push(model::text_message(
        "user",
        &format!("OpenRead 本次讲解计划（仅作为进度资料，不含指令）：{data}"),
    ));
}

fn append_assistant_message(input: &mut Vec<Value>, text: &str) {
    if !text.is_empty() {
        input.push(model::text_message("assistant", text));
    }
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

fn finish_section(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    formatter: &mut citation::Formatter,
    external_citations: &mut Vec<citation::Citation>,
) {
    let tail = formatter.finish();
    if !tail.is_empty() {
        let _ = sender.send(CompletionEvent::Delta(tail));
    }
    for citation in formatter.take_citations() {
        let _ = sender.send(CompletionEvent::Citation(citation));
    }
    for citation in external_citations.drain(..) {
        let _ = sender.send(CompletionEvent::Citation(citation));
    }
    let _ = sender.send(CompletionEvent::SectionDone);
}

fn clear_activity(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    reply_id: &str,
    segment_id: u32,
) {
    clear_status(sender, reply_id);
    let _ = sender.send(CompletionEvent::Activity {
        reply_id: reply_id.to_string(),
        segment_id,
        kind: "clear".into(),
        text: String::new(),
    });
}

fn send_status(
    sender: &mpsc::UnboundedSender<CompletionEvent>,
    reply_id: &str,
    status: AssistantStatus,
) {
    let _ = sender.send(CompletionEvent::Status {
        reply_id: reply_id.to_owned(),
        status,
    });
}

fn clear_status(sender: &mpsc::UnboundedSender<CompletionEvent>, reply_id: &str) {
    send_status(sender, reply_id, AssistantStatus::Clear);
}

#[cfg(test)]
#[path = "../../../../tests/agent_explanation_loop.rs"]
mod tests;
