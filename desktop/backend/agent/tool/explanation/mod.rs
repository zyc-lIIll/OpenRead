use serde::Deserialize;
use serde_json::{json, Value};

use crate::agent::explanation::WorkType;

use super::{ToolAction, ToolCall, ToolDefinition, ToolExecution, ToolFuture};

pub(crate) const OPEN_EXPLANATION_ACTION: &str = "open_explanation";
pub(crate) const SELECT_WORK_TYPE: &str = "select_work_type";
pub(crate) const SHOULD_CREATE_NEW_EXPLANATION: &str = "should_create_new_explanation";
pub(crate) const ORGANIZE_OUTPUT: &str = "organize_output";
pub(crate) const CONTINUE_COLLECTION: &str = "continue_collection";
pub(crate) const FINISH_EXPLANATION: &str = "finish_explanation";
pub(crate) const ORGANIZE_PLAN: &str = "organize_plan";
pub(crate) const UPDATE_PLAN: &str = "update_plan";
pub(crate) const OVERVIEW_EXPLANATION: &str = "overview_explanation";

pub(crate) fn select_work_type_tool() -> ToolDefinition {
    ToolDefinition {
        schema: json!({
            "type":"function",
            "name":SELECT_WORK_TYPE,
            "description":"选择或更换当前 Explanation 的 work_type。",
            "parameters": {
                "type":"object",
                "properties": {
                    "work_type":{"type":"string","enum":["source_explanation","knowledge_question","reading_discussion","review","other"]},
                },
                "required":["work_type"],
                "additionalProperties":false
            }
        }),
        handler: select_work_type,
    }
}

pub(crate) fn should_create_new_explanation_tool() -> ToolDefinition {
    ToolDefinition {
        schema: json!({
            "type":"function",
            "name":SHOULD_CREATE_NEW_EXPLANATION,
            "description":"结合最新用户消息和当前 Explanation 的主话题，判断是否建议为本条消息新建 Explanation；用户明确要求另开或话题关联较小时返回 true，否则返回 false。",
            "parameters": {
                "type":"object",
                "properties": {
                    "should_create_new_explanation":{"type":"boolean"}
                },
                "required":["should_create_new_explanation"],
                "additionalProperties":false
            }
        }),
        handler: should_create_new_explanation,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    work_type: WorkType,
}

fn select_work_type<'a>(
    _: &'a tauri::AppHandle,
    call: &'a ToolCall,
    _: &'a mut usize,
) -> ToolFuture<'a> {
    Box::pin(async move {
        let selection: Selection = serde_json::from_str(&call.arguments)
            .map_err(|_| "work_type 选择参数无效。".to_string())?;
        let actions = vec![ToolAction::SetWorkType(selection.work_type)];
        let content = serde_json::to_string(&json!({
            "work_type": selection.work_type,
        }))
        .map_err(|_| "work_type 选择结果无法编码。".to_string())?;
        Ok(ToolExecution {
            content,
            citations: Vec::new(),
            actions,
        })
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewExplanationDecision {
    should_create_new_explanation: bool,
}

fn should_create_new_explanation<'a>(
    _: &'a tauri::AppHandle,
    call: &'a ToolCall,
    _: &'a mut usize,
) -> ToolFuture<'a> {
    Box::pin(async move {
        let decision: NewExplanationDecision = serde_json::from_str(&call.arguments)
            .map_err(|_| "是否新建 Explanation 的参数无效。".to_string())?;
        let content = serde_json::to_string(&json!({
            "should_create_new_explanation": decision.should_create_new_explanation,
        }))
        .map_err(|_| "新建 Explanation 判断结果无法编码。".to_string())?;
        Ok(ToolExecution {
            content,
            citations: Vec::new(),
            actions: Vec::new(),
        })
    })
}

pub(crate) fn control_tool(name: &str) -> Value {
    let description = match name {
        ORGANIZE_OUTPUT => "结束当前取材片段并开始面向用户的正式输出。",
        CONTINUE_COLLECTION => "结束当前正式输出片段，并回到阶段一补充资料。",
        FINISH_EXPLANATION => "确认本次 Explanation 已结束。",
        _ => "未知的 Explanation 阶段控制。",
    };
    json!({
        "type":"function",
        "name":name,
        "description":description,
        "parameters":{"type":"object","properties":{},"additionalProperties":false}
    })
}

pub(crate) fn organize_plan_tool() -> Value {
    json!({
        "type":"function",
        "name":ORGANIZE_PLAN,
        "description":"为本次 source_explanation 或 review 建立按阶段一/阶段二循环划分的讲解计划。",
        "parameters":{
            "type":"object",
            "properties":{
                "cycles":{"type":"array","minItems":1,"items":{
                    "type":"object",
                    "properties":{
                        "cycle":{"type":"integer","minimum":1},
                        "collection":{"type":"string","minLength":1},
                        "output":{"type":"string","minLength":1}
                    },
                    "required":["cycle","collection","output"],
                    "additionalProperties":false
                }}
            },
            "required":["cycles"],
            "additionalProperties":false
        }
    })
}

pub(crate) fn update_plan_tool() -> Value {
    json!({
        "type":"function",
        "name":UPDATE_PLAN,
        "description":"更新本次讲解计划的完成进度，并判断计划是否已完成。",
        "parameters":{
            "type":"object",
            "properties":{
                "completed_cycles":{"type":"array","items":{"type":"integer","minimum":1},"uniqueItems":true},
                "current_cycle":{"type":["integer","null"],"minimum":1}
            },
            "required":["completed_cycles","current_cycle"],
            "additionalProperties":false
        }
    })
}

pub(crate) fn overview_explanation_tool() -> Value {
    json!({
        "type":"function",
        "name":OVERVIEW_EXPLANATION,
        "description":"仅供 OpenRead 内部更新当前 Explanation 的概览，不要在此工具之外输出用户可见内容。",
        "parameters":{
            "type":"object",
            "properties":{"markdown":{"type":"string","minLength":1,"maxLength":12000}},
            "required":["markdown"],
            "additionalProperties":false
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        select_work_type_tool, should_create_new_explanation_tool, NewExplanationDecision,
        Selection, SHOULD_CREATE_NEW_EXPLANATION,
    };
    use crate::agent::explanation::WorkType;

    #[test]
    fn work_type_selection_accepts_only_the_five_supported_ids() {
        let selection: Selection = serde_json::from_value(json!({
            "work_type":"knowledge_question"
        }))
        .unwrap();
        assert_eq!(selection.work_type, WorkType::KnowledgeQuestion);
        assert!(serde_json::from_value::<Selection>(json!({
            "work_type":"unknown"
        }))
        .is_err());
        assert!(serde_json::from_value::<Selection>(json!({
            "work_type":"review",
            "path":"skill/explanation/review.md"
        }))
        .is_err());
    }

    #[test]
    fn selection_tool_exposes_only_the_work_type() {
        let schema = select_work_type_tool().schema;
        assert_eq!(schema["name"], "select_work_type");
        assert_eq!(
            schema["parameters"]["properties"]["work_type"]["enum"],
            json!([
                "source_explanation",
                "knowledge_question",
                "reading_discussion",
                "review",
                "other"
            ])
        );
        assert_eq!(schema["parameters"]["required"], json!(["work_type"]));
        assert!(schema["parameters"]["properties"]["suggest_new_explanation"].is_null());
    }

    #[test]
    fn new_explanation_tool_returns_a_strict_boolean_decision() {
        let schema = should_create_new_explanation_tool().schema;
        assert_eq!(schema["name"], SHOULD_CREATE_NEW_EXPLANATION);
        assert_eq!(
            schema["parameters"]["required"],
            json!(["should_create_new_explanation"])
        );
        assert!(
            serde_json::from_value::<NewExplanationDecision>(json!({
                "should_create_new_explanation":true
            }))
            .unwrap()
            .should_create_new_explanation
        );
        assert!(
            !serde_json::from_value::<NewExplanationDecision>(json!({
                "should_create_new_explanation":false
            }))
            .unwrap()
            .should_create_new_explanation
        );
        assert!(serde_json::from_value::<NewExplanationDecision>(json!({
            "should_create_new_explanation":"yes"
        }))
        .is_err());
    }
}
