//! Explanation workflow and its Agent-owned loop.

mod agent_loop;

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::AppHandle;
use tokio::sync::mpsc;

use super::{model, tool, AgentState, CompletionEvent, ReasoningEffort};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkType {
    SourceExplanation,
    KnowledgeQuestion,
    ReadingDiscussion,
    Review,
    Other,
}

#[derive(Default)]
pub(crate) struct WorkTypeState {
    latest_user_message_id: Option<String>,
    selected: Option<WorkType>,
}

#[derive(Default)]
pub(crate) struct ExplanationOverview {
    pub(crate) markdown: Option<String>,
    pub(crate) through_reply_id: Option<String>,
}

impl WorkTypeState {
    pub(crate) fn for_message(message_id: String) -> Self {
        Self {
            latest_user_message_id: Some(message_id),
            selected: None,
        }
    }

    pub(crate) fn begin_message(&mut self, message_id: String) {
        self.latest_user_message_id = Some(message_id);
    }

    pub(crate) fn selected(&self) -> Option<WorkType> {
        self.selected
    }

    pub(crate) fn select_for_message(&mut self, message_id: &str, work_type: WorkType) -> bool {
        if self.latest_user_message_id.as_deref() != Some(message_id) {
            return false;
        }
        self.selected = Some(work_type);
        true
    }
}

impl WorkType {
    fn needs_plan(self) -> bool {
        matches!(self, Self::SourceExplanation | Self::Review)
    }

    fn id(self) -> &'static str {
        match self {
            Self::SourceExplanation => "source_explanation",
            Self::KnowledgeQuestion => "knowledge_question",
            Self::ReadingDiscussion => "reading_discussion",
            Self::Review => "review",
            Self::Other => "other",
        }
    }

    fn skill(self) -> &'static str {
        match self {
            Self::SourceExplanation => include_str!("../skill/explanation/source_explanation.md"),
            Self::KnowledgeQuestion => include_str!("../skill/explanation/knowledge_question.md"),
            Self::ReadingDiscussion => include_str!("../skill/explanation/reading_discussion.md"),
            Self::Review => include_str!("../skill/explanation/review.md"),
            Self::Other => include_str!("../skill/explanation/other.md"),
        }
    }
}

const TOOL_AVAILABILITY_RULE: &str =
    "本轮实际可调用的工具及联网搜索是否可用，以当前请求注册的 tools 为准；不要编造或调用未注册的工具。";

fn system_prompt(work_type: Option<WorkType>) -> String {
    let mut prompt = format!(
        "{}\n\n{}\n\n{}",
        include_str!("system.md").trim(),
        include_str!("skill_prompt.md").trim(),
        TOOL_AVAILABILITY_RULE
    );
    prompt.push_str("\n\n");
    match work_type {
        Some(work_type) => {
            prompt.push_str(work_type.skill());
            prompt.push_str("\n\n当前 work_type 为 `");
            prompt.push_str(work_type.id());
            prompt.push_str("`。");
            prompt.push_str("\n\n");
            prompt.push_str(include_str!("select_work_type_prompt.md"));
        }
        None => prompt.push_str(include_str!("select_work_type_prompt.md")),
    }
    prompt
}

pub(crate) async fn stream(
    app: AppHandle,
    state: AgentState,
    route_id: String,
    input: Vec<Value>,
    reasoning_effort: ReasoningEffort,
    work_type_state: Arc<Mutex<WorkTypeState>>,
    user_message_id: String,
    is_follow_up: bool,
    reply_id: String,
    sender: mpsc::UnboundedSender<CompletionEvent>,
) -> Result<Option<ExplanationOverview>, String> {
    let route = model::resolve(&state, &route_id)?;
    let work_type = work_type_state
        .lock()
        .map_err(|_| "当前对话状态暂不可用。".to_string())?
        .selected();
    let mut registry = tool::shared_registry();
    registry.extend([
        tool::explanation::select_work_type_tool(),
        tool::explanation::should_create_new_explanation_tool(),
    ]);
    let outcome = agent_loop::execute(
        app,
        state,
        route,
        input,
        reasoning_effort,
        system_prompt(work_type),
        registry,
        work_type_state,
        user_message_id,
        is_follow_up,
        reply_id,
        sender.clone(),
    )
    .await?;
    match outcome {
        agent_loop::LoopOutcome::Completed(overview) => {
            let _ = sender.send(CompletionEvent::Complete);
            Ok(overview)
        }
        agent_loop::LoopOutcome::HandedOff => {
            let _ = sender.send(CompletionEvent::ExplanationHandoff);
            Ok(None)
        }
        agent_loop::LoopOutcome::Cancelled => Ok(None),
    }
}

#[cfg(test)]
#[path = "../../../../tests/agent_explanation.rs"]
mod tests;
