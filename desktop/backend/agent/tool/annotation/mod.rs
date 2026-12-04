use serde_json::{json, Value};

pub(crate) const ORGANIZE_OUTPUT: &str = "organize_output";

pub(crate) fn organize_output_tool() -> Value {
    json!({
        "type":"function",
        "name":ORGANIZE_OUTPUT,
        "description":"结束 Annotation 阶段一并进入面向用户的阶段二。",
        "parameters":{"type":"object","properties":{},"additionalProperties":false}
    })
}

pub(crate) fn validate_organize_output(arguments: &str) -> Result<(), String> {
    let arguments: Value =
        serde_json::from_str(arguments).map_err(|_| "阶段控制函数参数无效。".to_string())?;
    if arguments
        .as_object()
        .is_none_or(|object| !object.is_empty())
    {
        return Err("阶段控制函数参数无效。".into());
    }
    Ok(())
}
