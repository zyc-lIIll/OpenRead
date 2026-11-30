use serde_json::json;

use super::{
    append_plan_context, append_web_citation_context, control_call, encode_new_plan_output,
    encode_plan_output, request_input, request_instructions, request_tools,
    required_call_shape_is_valid, BootstrapStep, ControlAction, ExplanationPlan, OutputRoute,
    PlanDraft, PlanProgress, PlanStatus, RequestRound,
};
use crate::agent::tool::explanation::{
    CONTINUE_COLLECTION, FINISH_EXPLANATION, ORGANIZE_OUTPUT, ORGANIZE_PLAN, OVERVIEW_EXPLANATION,
    SELECT_WORK_TYPE, SHOULD_CREATE_NEW_EXPLANATION, UPDATE_PLAN,
};
use crate::agent::{
    model,
    tool::{self, explanation as explanation_tools, ToolRegistry},
};

fn registry() -> ToolRegistry {
    let mut registry = tool::shared_registry();
    registry.extend([
        explanation_tools::select_work_type_tool(),
        explanation_tools::should_create_new_explanation_tool(),
    ]);
    registry
}

fn tool_names(tools: &[serde_json::Value]) -> Vec<&str> {
    tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(serde_json::Value::as_str))
        .collect()
}

#[test]
fn first_thread_message_has_three_isolated_required_bootstrap_rounds() {
    let registry = registry();
    for (step, expected) in [
        (BootstrapStep::ListSources, "list_sources"),
        (BootstrapStep::GetOverview, "get_overview"),
    ] {
        let (_, tools) = request_tools(&registry, RequestRound::Bootstrap(step)).unwrap();
        assert_eq!(tool_names(&tools), [expected]);
        assert_eq!(
            RequestRound::Bootstrap(step).tool_choice(),
            model::ToolChoice::Required
        );
        assert!(required_call_shape_is_valid(
            RequestRound::Bootstrap(step),
            &[model::ModelToolCall {
                id: "expected".into(),
                name: expected.into(),
                arguments: "{}".into(),
            }]
        ));
    }
    let (_, work_type_tools) = request_tools(
        &registry,
        RequestRound::Bootstrap(BootstrapStep::SelectWorkType),
    )
    .unwrap();
    assert_eq!(tool_names(&work_type_tools), [SELECT_WORK_TYPE]);
    let work_type_round = RequestRound::Bootstrap(BootstrapStep::SelectWorkType);
    assert_eq!(work_type_round.tool_choice(), model::ToolChoice::Required);
    assert!(required_call_shape_is_valid(
        work_type_round,
        &[model::ModelToolCall {
            id: "work-type".into(),
            name: SELECT_WORK_TYPE.into(),
            arguments: "{}".into(),
        }]
    ));
    assert_eq!(
        BootstrapStep::ListSources.next(false),
        Some(BootstrapStep::GetOverview)
    );
    assert_eq!(
        BootstrapStep::GetOverview.next(false),
        Some(BootstrapStep::SelectWorkType)
    );
    assert_eq!(
        BootstrapStep::GetOverview.next(true),
        Some(BootstrapStep::ShouldCreateNewExplanation)
    );
    assert_eq!(
        BootstrapStep::ShouldCreateNewExplanation.next(true),
        Some(BootstrapStep::SelectWorkTypeAfterGate)
    );
    assert_eq!(BootstrapStep::SelectWorkTypeAfterGate.next(true), None);
    let (_, after_gate_tools) = request_tools(
        &registry,
        RequestRound::Bootstrap(BootstrapStep::SelectWorkTypeAfterGate),
    )
    .unwrap();
    assert_eq!(tool_names(&after_gate_tools), [SELECT_WORK_TYPE]);
}

#[test]
fn follow_up_bootstrap_round_adds_only_the_required_new_explanation_tool() {
    let registry = registry();
    let round = RequestRound::Bootstrap(BootstrapStep::ShouldCreateNewExplanation);
    let (_, tools) = request_tools(&registry, round).unwrap();
    assert_eq!(tool_names(&tools), [SHOULD_CREATE_NEW_EXPLANATION]);
    assert_eq!(round.tool_choice(), model::ToolChoice::Required);
    assert!(required_call_shape_is_valid(
        round,
        &[model::ModelToolCall {
            id: "expected".into(),
            name: SHOULD_CREATE_NEW_EXPLANATION.into(),
            arguments: r#"{"should_create_new_explanation":true}"#.into(),
        }]
    ));
}

#[test]
fn bootstrap_prompts_are_added_to_input_without_changing_instructions() {
    let input = vec![model::text_message("user", "原始用户问题")];
    for (step, tool_name) in [
        (BootstrapStep::ListSources, "list_sources"),
        (BootstrapStep::GetOverview, "get_overview"),
        (BootstrapStep::SelectWorkType, SELECT_WORK_TYPE),
        (
            BootstrapStep::ShouldCreateNewExplanation,
            SHOULD_CREATE_NEW_EXPLANATION,
        ),
    ] {
        let request = request_input(&input, RequestRound::Bootstrap(step));
        assert_eq!(request.len(), 2);
        assert_eq!(request[0], input[0]);
        assert_eq!(request[1]["role"], "user");
        let prompt = request[1]["content"][0]["text"].as_str().unwrap();
        assert!(prompt.contains(tool_name));
        assert!(prompt.contains("结合用户的提示词"));
        assert!(prompt.contains("并由你决定查看的内容"));
        let instructions =
            request_instructions("system", RequestRound::Bootstrap(step), None, None, 0);
        assert!(!instructions.contains("结合用户的提示词调用"));
    }
    for step in [
        BootstrapStep::ShouldCreateNewExplanation,
        BootstrapStep::SelectWorkTypeAfterGate,
    ] {
        let instructions =
            request_instructions("system", RequestRound::Bootstrap(step), None, None, 0);
        assert!(!instructions.contains("以上是目前搜集到的资料"));
    }
    assert_eq!(
        request_input(
            &input,
            RequestRound::Bootstrap(BootstrapStep::SelectWorkTypeAfterGate)
        ),
        input
    );
    assert_eq!(request_input(&input, RequestRound::Collect), input);
}

#[test]
fn ordinary_stage_tools_are_auto_and_work_type_is_only_in_bootstrap() {
    let registry = registry();
    let (allowed, collect) = request_tools(&registry, RequestRound::Collect).unwrap();
    let names = tool_names(&collect);
    for name in [
        "list_sources",
        "get_overview",
        "read_source",
        "get_skill_menu",
        "get_skill",
        ORGANIZE_OUTPUT,
    ] {
        assert!(names.contains(&name));
    }
    assert!(!names.contains(&SELECT_WORK_TYPE));
    assert!(collect.iter().any(|tool| tool["type"] == "web_search"));
    assert!(allowed.find("read_source").is_some());
    assert_eq!(RequestRound::Collect.tool_choice(), model::ToolChoice::Auto);

    let (compose_allowed, compose) = request_tools(&registry, RequestRound::Compose).unwrap();
    assert_eq!(tool_names(&compose), ["get_skill_menu", "get_skill"]);
    assert_eq!(compose_allowed.schemas().len(), 2);
    assert_eq!(RequestRound::Compose.tool_choice(), model::ToolChoice::Auto);
}

#[test]
fn internal_rounds_expose_only_the_required_tool_or_exit_choice() {
    let registry = registry();
    for (round, expected) in [
        (RequestRound::UpdatePlan, vec![UPDATE_PLAN]),
        (
            RequestRound::OverviewExplanation,
            vec![OVERVIEW_EXPLANATION],
        ),
        (
            RequestRound::StageDecision,
            vec![CONTINUE_COLLECTION, FINISH_EXPLANATION],
        ),
    ] {
        let (_, tools) = request_tools(&registry, round).unwrap();
        assert_eq!(tool_names(&tools), expected);
        assert_eq!(round.tool_choice(), model::ToolChoice::Required);
        assert_eq!(round.output_route(), OutputRoute::Hidden, "{round:?}");
    }
    let (_, forced) = request_tools(&registry, RequestRound::ForceOrganize).unwrap();
    assert_eq!(tool_names(&forced), [ORGANIZE_OUTPUT]);
    let (_, organize_plan) = request_tools(&registry, RequestRound::OrganizePlan).unwrap();
    assert_eq!(tool_names(&organize_plan), [ORGANIZE_PLAN]);
    assert_eq!(
        RequestRound::OrganizePlan.output_route(),
        OutputRoute::Activity
    );
    assert_eq!(
        RequestRound::ForceOrganize.output_route(),
        OutputRoute::Activity
    );
    assert_eq!(RequestRound::Compose.output_route(), OutputRoute::Formal);
}

#[test]
fn required_stage_decision_accepts_exactly_one_continue_or_finish_call() {
    for name in [CONTINUE_COLLECTION, FINISH_EXPLANATION] {
        assert!(required_call_shape_is_valid(
            RequestRound::StageDecision,
            &[model::ModelToolCall {
                id: "decision".into(),
                name: name.into(),
                arguments: "{}".into(),
            }]
        ));
    }
    assert!(!required_call_shape_is_valid(
        RequestRound::StageDecision,
        &[]
    ));
    assert!(!required_call_shape_is_valid(
        RequestRound::StageDecision,
        &[
            model::ModelToolCall {
                id: "continue".into(),
                name: CONTINUE_COLLECTION.into(),
                arguments: "{}".into(),
            },
            model::ModelToolCall {
                id: "finish".into(),
                name: FINISH_EXPLANATION.into(),
                arguments: "{}".into(),
            },
        ]
    ));
}

#[test]
fn control_tools_are_validated_for_their_request_round() {
    let organize = control_call(RequestRound::Collect, ORGANIZE_OUTPUT, "{}")
        .unwrap()
        .unwrap();
    assert_eq!(organize.action, ControlAction::Organize);
    assert!(control_call(RequestRound::Collect, ORGANIZE_OUTPUT, r#"{"extra":true}"#).is_err());
    assert_eq!(
        control_call(RequestRound::StageDecision, CONTINUE_COLLECTION, "{}")
            .unwrap()
            .unwrap()
            .action,
        ControlAction::ContinueCollection
    );
    assert_eq!(
        control_call(RequestRound::StageDecision, FINISH_EXPLANATION, "{}")
            .unwrap()
            .unwrap()
            .action,
        ControlAction::Finish
    );
    assert!(control_call(RequestRound::StageDecision, CONTINUE_COLLECTION, "[]").is_err());
    assert!(
        control_call(RequestRound::Compose, CONTINUE_COLLECTION, "{}")
            .unwrap()
            .is_none()
    );
    assert!(
        control_call(RequestRound::Compose, FINISH_EXPLANATION, "{}")
            .unwrap()
            .is_none()
    );
    assert!(control_call(RequestRound::Compose, ORGANIZE_OUTPUT, "{}")
        .unwrap()
        .is_none());
    assert!(
        control_call(RequestRound::Collect, FINISH_EXPLANATION, "{}")
            .unwrap()
            .is_none()
    );
}

#[test]
fn source_and_review_plan_progress_is_monotonic_and_completion_is_derived() {
    let draft: PlanDraft = serde_json::from_value(json!({
        "cycles":[
            {"cycle":1,"collection":"Read the definitions","output":"Explain the definitions"},
            {"cycle":2,"collection":"Read the proof","output":"Explain the proof"}
        ]
    }))
    .unwrap();
    let mut plan = ExplanationPlan::from_draft(draft).unwrap();
    assert!(!plan
        .update(PlanProgress {
            completed_cycles: vec![1],
            current_cycle: Some(2),
        })
        .unwrap());
    assert_eq!(plan.cycles[0].status, PlanStatus::Completed);
    assert_eq!(plan.cycles[1].status, PlanStatus::InProgress);
    assert!(plan
        .update(PlanProgress {
            completed_cycles: vec![1, 2],
            current_cycle: None,
        })
        .unwrap());
    assert!(plan.is_complete());
    assert!(plan
        .update(PlanProgress {
            completed_cycles: vec![99],
            current_cycle: None,
        })
        .is_err());
}

#[test]
fn rejected_plan_progress_does_not_mutate_the_last_accepted_plan() {
    let draft: PlanDraft = serde_json::from_value(json!({
        "cycles":[{"cycle":1,"collection":"Read section","output":"Explain section"}]
    }))
    .unwrap();
    let accepted = ExplanationPlan::from_draft(draft).unwrap();
    let mut candidate = accepted.clone();
    assert!(candidate
        .update(PlanProgress {
            completed_cycles: vec![1],
            current_cycle: None,
        })
        .unwrap());
    assert!(candidate.is_complete());
    assert!(!accepted.is_complete());
}

#[test]
fn plan_tool_results_obey_the_shared_output_size_limit() {
    let oversized = json!({"plan":"x".repeat(tool::MAX_TOOL_OUTPUT_BYTES)});
    assert!(encode_plan_output(oversized).is_err());

    let plan_with_output = |size| {
        ExplanationPlan::from_draft(
            serde_json::from_value(json!({
                "cycles":[{"cycle":1,"collection":"Read","output":"x".repeat(size)}]
            }))
            .unwrap(),
        )
        .unwrap()
    };
    let mut low = 0;
    let mut high = tool::MAX_TOOL_OUTPUT_BYTES;
    while low < high {
        let middle = (low + high + 1) / 2;
        let plan = plan_with_output(middle);
        if encode_plan_output(json!({"plan":&plan})).is_ok() {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let near_limit = plan_with_output(low);
    assert!(encode_plan_output(json!({"plan":&near_limit})).is_ok());
    assert!(encode_new_plan_output(&near_limit).is_err());
}

#[test]
fn phase_prompts_and_plan_context_are_added_to_the_correct_requests() {
    let base = "system";
    let collect = request_instructions(base, RequestRound::Collect, None, None, 0);
    assert!(collect.contains("以上是目前搜集到的资料"));
    let compose = request_instructions(base, RequestRound::Compose, None, None, 0);
    assert!(compose.contains("只对用户的问题给出最终的回答"));
    let decision = request_instructions(base, RequestRound::StageDecision, None, None, 0);
    assert!(decision.contains("必须且只能调用"));

    let draft: PlanDraft = serde_json::from_value(json!({
        "cycles":[{"cycle":1,"collection":"Read section","output":"Explain section"}]
    }))
    .unwrap();
    let plan = ExplanationPlan::from_draft(draft).unwrap();
    let mut input = Vec::new();
    append_plan_context(&mut input, &plan);
    assert_eq!(input.len(), 1);
    assert!(input[0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Read section"));
}

#[test]
fn tool_registry_rejects_an_unregistered_selection() {
    let registry = tool::shared_registry();
    assert!(registry.select(&["read_source"]).is_ok());
    assert!(registry.select(&["not_registered"]).is_err());
}

#[test]
fn web_source_metadata_is_added_as_untrusted_ordered_input() {
    let mut input = vec![model::text_message("user", "Explain the evidence.")];
    append_web_citation_context(
        &mut input,
        &[json!({"id":"w1","title":"source","url":"https://example.com"})],
    );
    assert_eq!(input[1]["role"], "user");
    assert!(input[1]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("https://example.com"));
}

#[test]
fn output_history_uses_complete_function_call_and_result_items() {
    let call = model::ModelToolCall {
        id: "call-1".into(),
        name: "read_source".into(),
        arguments: json!({"page_start":1}).to_string(),
    };
    let mut input = vec![model::text_message("user", "Explain this section.")];
    input.push(model::function_call(&call));
    input.push(model::function_call_output(&call.id, "source text"));
    assert_eq!(input[1]["type"], "function_call");
    assert_eq!(input[2]["type"], "function_call_output");
    assert_eq!(input[2]["call_id"], "call-1");
}
