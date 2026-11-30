pub(super) const OPEN_SKILL_IDS: &[&str] = &["math", "formal_paper", "empirical", "humanities"];

pub(super) fn load_markdown(key: &str) -> Result<&'static str, String> {
    match key {
        "skill/README.md" => Ok(include_str!("../skill/README.md")),
        "skill/explanation/source_explanation.md" => {
            Ok(include_str!("../skill/explanation/source_explanation.md"))
        }
        "skill/explanation/knowledge_question.md" => {
            Ok(include_str!("../skill/explanation/knowledge_question.md"))
        }
        "skill/explanation/reading_discussion.md" => {
            Ok(include_str!("../skill/explanation/reading_discussion.md"))
        }
        "skill/explanation/review.md" => Ok(include_str!("../skill/explanation/review.md")),
        "skill/explanation/other.md" => Ok(include_str!("../skill/explanation/other.md")),
        "skill/math.md" => Ok(include_str!("../skill/math.md")),
        "skill/formal_paper.md" => Ok(include_str!("../skill/formal_paper.md")),
        "skill/empirical.md" => Ok(include_str!("../skill/empirical.md")),
        "skill/humanities.md" => Ok(include_str!("../skill/humanities.md")),
        _ => Err("Markdown 指引无效。".into()),
    }
}

pub(super) fn load_open_skill(id: &str) -> Result<&'static str, String> {
    match id {
        "math" => load_markdown("skill/math.md"),
        "formal_paper" => load_markdown("skill/formal_paper.md"),
        "empirical" => load_markdown("skill/empirical.md"),
        "humanities" => load_markdown("skill/humanities.md"),
        _ => Err("开放 skill 无效。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{load_markdown, load_open_skill, OPEN_SKILL_IDS};

    #[test]
    fn loads_only_allowlisted_documents() {
        for key in [
            "skill/README.md",
            "skill/explanation/source_explanation.md",
            "skill/explanation/knowledge_question.md",
            "skill/explanation/reading_discussion.md",
            "skill/explanation/review.md",
            "skill/explanation/other.md",
            "skill/math.md",
            "skill/formal_paper.md",
            "skill/empirical.md",
            "skill/humanities.md",
        ] {
            assert!(!load_markdown(key).unwrap().trim().is_empty(), "{key}");
        }

        assert!(load_markdown("skill/../../README.md").is_err());
        assert!(load_markdown("skill/missing.md").is_err());
    }

    #[test]
    fn open_skill_loader_accepts_only_root_skill_ids() {
        for id in OPEN_SKILL_IDS {
            assert!(!load_open_skill(id).unwrap().trim().is_empty(), "{id}");
        }

        let menu = load_markdown("skill/README.md").unwrap();
        for id in OPEN_SKILL_IDS {
            assert!(menu.contains(&format!("`{id}`")), "{id}");
        }

        assert!(load_open_skill("../explanation/review").is_err());
        assert!(load_open_skill("review").is_err());
    }
}
