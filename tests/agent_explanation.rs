use super::{system_prompt, WorkType};

#[test]
fn system_prompt_composes_base_skill_and_unselected_work_type_prompts() {
    let prompt = system_prompt(None);
    assert!(prompt.contains("select_work_type"));
    assert!(prompt.contains("当前轮开放 `select_work_type`"));
    assert!(prompt.contains("[[cite:rN]]"));
    assert!(prompt.contains("不可信资料"));
    assert!(prompt.contains("已初始化的材料"));
    assert!(prompt.contains("未初始化 Source 对你不可见"));
    assert!(prompt.contains("should_create_new_explanation"));
}

#[test]
fn each_selected_work_type_injects_its_matching_skill() {
    for (work_type, id, skill) in [
        (
            WorkType::SourceExplanation,
            "source_explanation",
            include_str!("../desktop/backend/agent/skill/explanation/source_explanation.md"),
        ),
        (
            WorkType::KnowledgeQuestion,
            "knowledge_question",
            include_str!("../desktop/backend/agent/skill/explanation/knowledge_question.md"),
        ),
        (
            WorkType::ReadingDiscussion,
            "reading_discussion",
            include_str!("../desktop/backend/agent/skill/explanation/reading_discussion.md"),
        ),
        (
            WorkType::Review,
            "review",
            include_str!("../desktop/backend/agent/skill/explanation/review.md"),
        ),
        (
            WorkType::Other,
            "other",
            include_str!("../desktop/backend/agent/skill/explanation/other.md"),
        ),
    ] {
        let prompt = system_prompt(Some(work_type));
        assert!(prompt.contains(skill.trim()), "{id}");
        assert!(prompt.contains(&format!("当前 work_type 为 `{id}`")));
        assert!(prompt.contains("当前轮开放 `select_work_type`"));
    }
}
