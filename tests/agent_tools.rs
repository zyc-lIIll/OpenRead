use super::{shared_registry, source::pdf::page_range, validate_tool_arguments};
use serde_json::json;

#[test]
fn source_read_limits_are_inclusive_and_max_five_pages() {
    assert_eq!(
        page_range(&json!({"page_start":2,"page_end":6})).unwrap(),
        (2, 6)
    );
    assert!(page_range(&json!({"page_start":2,"page_end":7})).is_err());
    assert!(page_range(&json!({"page_start":0,"page_end":1})).is_err());
}

#[test]
fn tool_arguments_must_be_json_objects() {
    assert!(validate_tool_arguments(r#"{"skill_id":"math"}"#).is_ok());
    assert!(validate_tool_arguments("[]").is_err());
    assert!(validate_tool_arguments("[\"math\"]").is_err());
    assert!(validate_tool_arguments("not-json").is_err());
}

#[test]
fn overview_tool_accepts_a_list_of_initialized_source_ids() {
    let schema = shared_registry()
        .find("get_overview")
        .unwrap()
        .schema
        .clone();
    assert_eq!(schema["parameters"]["required"], json!(["source_ids"]));
    assert_eq!(
        schema["parameters"]["properties"]["source_ids"]["type"],
        "array"
    );
}
