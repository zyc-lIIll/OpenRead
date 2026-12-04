use serde_json::{json, Value};
use crate::source::Workspace;

pub fn get(workspace: &Workspace, id: &str) -> Result<Value, String> {
    let source = workspace.source_name(id)?;
    let markdown = workspace
        .overview(id)?
        .ok_or_else(|| "Source 尚未初始化，当前不可供 Explanation 读取。".to_string())?;
    Ok(json!({"source_id":id,"name":source,"markdown":markdown}))
}
