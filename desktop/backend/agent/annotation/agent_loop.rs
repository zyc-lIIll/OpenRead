use std::collections::HashMap;

use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::sync::mpsc;

use super::super::{
    citation::{self, CitationTarget, Formatter},
    model::{self, Context, Error as ModelError, StreamEvent, ToolChoice},
    tool, AgentState, AssistantStatus, CompletionEvent, ReasoningEffort,
};

// shortcut: Fixed per-reply work caps; raise only if normal Annotation research reaches them.
const MAX_MODEL_TURNS: usize = 24;
const MAX_TOOL_CALLS: usize = 32;
const MAX_CONTINUATIONS: usize = 3;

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
    let tools = annotation_tools(&registry, route.supports_web_search());
    let show_status = route.is_chatgpt();

    let mut context = Context::default();
    let mut citation_targets = HashMap::<String, CitationTarget>::new();
    let mut formatter = Formatter::default();
    let mut tool_call_count = 0;
    let mut continuations = 0;
    let mut segment_id = 0;
    let mut activity_open = false;

    for _ in 0..MAX_MODEL_TURNS {
        if sender.is_closed() {
            clear_activity(&sender, &reply_id, segment_id);
            return Ok(());
        }

        let request = model::Request::new(
            route.clone(),
            instructions.clone(),
            input.clone(),
            tools.clone(),
            ToolChoice::Auto,
            reasoning_effort,
            context.clone(),
        );
        let turn_start = formatter.raw_chars();
        let mut waiting = show_status;
        if show_status {
            send_status(&sender, &reply_id, AssistantStatus::Thinking);
        }
        let mut on_event = |event| {
            match event {
                StreamEvent::Text(text) => {
                    if std::mem::take(&mut waiting) {
                        clear_status(&sender, &reply_id);
                    }
                    let visible = formatter.push(&text, &citation_targets);
                    if !visible.is_empty() {
                        if std::mem::take(&mut activity_open) {
                            clear_activity(&sender, &reply_id, segment_id);
                        }
                        let _ = sender.send(CompletionEvent::Delta(visible));
                    }
                    send_citations(&sender, &mut formatter);
                }
                StreamEvent::SearchProgress => {
                    if std::mem::take(&mut waiting) {
                        clear_status(&sender, &reply_id);
                    }
                    activity_open = true;
                    activity(&sender, &reply_id, segment_id, "search", "");
                }
            }
            Ok(())
        };
        let turn = match model::stream_request(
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
        .await
        {
            Ok(turn) => turn,
            Err(ModelError::Cancelled) => {
                drop(on_event);
                clear_activity(&sender, &reply_id, segment_id);
                return Ok(());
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
        for citation in citation::external_citations(&turn.citations, &formatter, turn_start) {
            let _ = sender.send(CompletionEvent::Citation(citation));
        }

        if turn.truncated {
            continuations += 1;
            if continuations > MAX_CONTINUATIONS {
                clear_activity(&sender, &reply_id, segment_id);
                return Err("回答达到连续生成上限，请缩小问题范围后重试。".into());
            }
            append_assistant(&mut input, &turn.text);
            input.push(model::text_message(
                "user",
                "请从刚才中断处继续，不要重复已有内容；需要时继续调用可用工具。",
            ));
            continue;
        }
        continuations = 0;

        if turn.tool_calls.is_empty() {
            clear_activity(&sender, &reply_id, segment_id);
            let tail = formatter.finish();
            if !tail.is_empty() {
                let _ = sender.send(CompletionEvent::Delta(tail));
            }
            let _ = sender.send(CompletionEvent::Complete);
            return Ok(());
        }

        if std::mem::take(&mut activity_open) {
            clear_activity(&sender, &reply_id, segment_id);
        }
        let tail = formatter.finish();
        if !tail.is_empty() {
            let _ = sender.send(CompletionEvent::Delta(tail));
        }
        let _ = sender.send(CompletionEvent::SectionDone);
        formatter = Formatter::default();
        append_assistant(&mut input, &turn.text);
        for call in &turn.tool_calls {
            input.push(model::function_call(call));
        }
        segment_id = segment_id.saturating_add(1);
        for call in turn.tool_calls {
            tool_call_count += 1;
            if tool_call_count > MAX_TOOL_CALLS {
                clear_activity(&sender, &reply_id, segment_id);
                return Err("本轮调用资料工具次数过多，请缩小问题范围后重试。".into());
            }
            activity_open = true;
            activity(&sender, &reply_id, segment_id, "tool_start", &call.name);
            let mut citation_index = citation_targets.len();
            let content = match tool::dispatch(&app, &registry, &call, &mut citation_index).await {
                Ok(execution) => {
                    for citation in execution.citations {
                        citation_targets
                            .insert(citation.id.clone(), CitationTarget::Source(citation));
                    }
                    execution.content
                }
                Err(error) => json!({"error":error}).to_string(),
            };
            input.push(model::function_call_output(&call.id, &content));
            activity(&sender, &reply_id, segment_id, "tool_done", &call.name);
        }
    }

    clear_activity(&sender, &reply_id, segment_id);
    Err("Annotation Agent 达到模型调用上限，请缩小问题范围后重试。".into())
}

fn send_citations(sender: &mpsc::UnboundedSender<CompletionEvent>, formatter: &mut Formatter) {
    for citation in formatter.take_citations() {
        let _ = sender.send(CompletionEvent::Citation(citation));
    }
}

fn annotation_tools(registry: &tool::ToolRegistry, supports_web_search: bool) -> Vec<Value> {
    let mut tools = registry.schemas();
    if supports_web_search {
        tools.push(model::web_search_tool());
    }
    tools
}

fn append_assistant(input: &mut Vec<Value>, text: &str) {
    if !text.is_empty() {
        input.push(model::text_message("assistant", text));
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
    send_status(sender, reply_id, AssistantStatus::Clear);
    activity(sender, reply_id, segment_id, "clear", "");
}

#[cfg(test)]
mod tests {
    use super::annotation_tools;
    use crate::agent::tool;

    #[test]
    fn annotation_registers_every_shared_tool_and_only_supported_search() {
        let registry = tool::shared_registry();
        let common = annotation_tools(&registry, false);
        for name in [
            "list_sources",
            "get_overview",
            "read_source",
            "get_skill_menu",
            "get_skill",
        ] {
            assert!(common.iter().any(|schema| schema["name"] == name));
        }
        assert!(!common.iter().any(|schema| schema["name"] == "web_search"));
        assert!(annotation_tools(&registry, true)
            .iter()
            .any(|schema| schema["type"] == "web_search"));
    }
}
