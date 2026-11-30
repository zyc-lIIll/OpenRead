//! Shared Agent tools and the registry used by each Agent's own loop.

use std::{future::Future, pin::Pin};

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use crate::source::{pdf, Workspace};

pub(crate) mod explanation;
mod markdown;
pub mod overview;
pub mod source;

pub use crate::agent::model::ModelToolCall as ToolCall;

pub(crate) const MAX_TOOL_OUTPUT_BYTES: usize = 48_000;

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = Result<ToolExecution, String>> + Send + 'a>>;
pub type ToolHandler = for<'a> fn(&'a AppHandle, &'a ToolCall, &'a mut usize) -> ToolFuture<'a>;

#[derive(Clone)]
pub struct ToolDefinition {
    pub schema: Value,
    pub handler: ToolHandler,
}

impl ToolDefinition {
    pub fn name(&self) -> Option<&str> {
        self.schema.get("name").and_then(Value::as_str)
    }
}

#[derive(Clone, Default)]
pub struct ToolRegistry(Vec<ToolDefinition>);

impl ToolRegistry {
    pub fn new(tools: Vec<ToolDefinition>) -> Self {
        Self(tools)
    }

    pub fn extend(&mut self, tools: impl IntoIterator<Item = ToolDefinition>) {
        self.0.extend(tools);
    }

    pub fn select(&self, names: &[&str]) -> Result<Self, String> {
        names
            .iter()
            .map(|name| {
                self.find(name)
                    .cloned()
                    .ok_or_else(|| "Agent 工具配置引用了未注册工具。".to_string())
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    pub fn schemas(&self) -> Vec<Value> {
        self.0.iter().map(|tool| tool.schema.clone()).collect()
    }

    pub fn find(&self, name: &str) -> Option<&ToolDefinition> {
        self.0.iter().find(|tool| tool.name() == Some(name))
    }
}

#[derive(Debug, Default)]
pub struct ToolExecution {
    pub content: String,
    pub citations: Vec<SourceCitation>,
    pub actions: Vec<ToolAction>,
}

#[derive(Debug)]
pub enum ToolAction {
    SetWorkType(super::explanation::WorkType),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCitation {
    pub id: String,
    pub source_id: String,
    pub source_name: String,
    pub page_number: u32,
}

pub fn shared_registry() -> ToolRegistry {
    ToolRegistry::new(vec![
        ToolDefinition {
            schema: json!({"type":"function","name":"list_sources","description":"列出已初始化、当前可供 Explanation 使用的 Source 及页数。每条新消息的第一轮必须调用。未初始化的 Source 不会出现在结果中。","parameters":{"type":"object","properties":{},"additionalProperties":false}}),
            handler: list_sources,
        },
        ToolDefinition {
            schema: json!({"type":"function","name":"get_overview","description":"读取所选的一个或多个已初始化 Source 的 Markdown 概览。传空列表表示当前没有相关材料。每条新消息的第二轮必须调用。","parameters":{"type":"object","properties":{"source_ids":{"type":"array","items":{"type":"string"}}},"required":["source_ids"],"additionalProperties":false}}),
            handler: get_overview,
        },
        ToolDefinition {
            schema: json!({"type":"function","name":"read_source","description":"读取已初始化 PDF 指定页范围的原文。每次最多 5 页；结果包含可引用的页码锚点。","parameters":{"type":"object","properties":{"source_id":{"type":"string"},"page_start":{"type":"integer","minimum":1},"page_end":{"type":"integer","minimum":1}},"required":["source_id","page_start","page_end"],"additionalProperties":false}}),
            handler: read_source,
        },
        ToolDefinition {
            schema: json!({"type":"function","name":"get_skill_menu","description":"查看 skill/ 根目录下可按需获取的开放 skill 及其概括。","parameters":{"type":"object","properties":{},"additionalProperties":false}}),
            handler: get_skill_menu,
        },
        ToolDefinition {
            schema: json!({"type":"function","name":"get_skill","description":"按 skill ID 读取 skill/ 根目录下某个开放 skill 的完整内容。","parameters":{"type":"object","properties":{"skill_id":{"type":"string","enum":markdown::OPEN_SKILL_IDS}},"required":["skill_id"],"additionalProperties":false}}),
            handler: get_skill,
        },
    ])
}

pub async fn dispatch(
    app: &AppHandle,
    registry: &ToolRegistry,
    call: &ToolCall,
    citation_index: &mut usize,
) -> Result<ToolExecution, String> {
    let definition = registry
        .find(&call.name)
        .ok_or_else(|| "请求了未注册或当前请求不可用的 Agent 工具。".to_string())?;
    validate_tool_arguments(&call.arguments)?;
    (definition.handler)(app, call, citation_index).await
}

fn validate_tool_arguments(arguments: &str) -> Result<(), String> {
    let value: Value =
        serde_json::from_str(arguments).map_err(|_| "工具参数不是有效 JSON。".to_string())?;
    if !value.is_object() {
        return Err("工具参数必须是 JSON 对象。".into());
    }
    Ok(())
}

fn list_sources<'a>(app: &'a AppHandle, call: &'a ToolCall, _: &'a mut usize) -> ToolFuture<'a> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {}
        let _: Args = serde_json::from_str(&call.arguments)
            .map_err(|_| "list_sources 参数无效。".to_string())?;
        let workspace = app.state::<Workspace>();
        let bridge = app.state::<pdf::ParserBridge>();
        let mut sources = Vec::new();
        for source in workspace.list_sources()? {
            let page_count = source::pdf::page_count(&bridge, &workspace, &source.id).await;
            sources.push(json!({"id": source.id, "name": source.name, "page_count": page_count}));
        }
        encode_output(json!({"sources": sources}), Vec::new())
    })
}

fn get_overview<'a>(app: &'a AppHandle, call: &'a ToolCall, _: &'a mut usize) -> ToolFuture<'a> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            source_ids: Vec<String>,
        }
        let args: Args = serde_json::from_str(&call.arguments)
            .map_err(|_| "get_overview 参数无效。".to_string())?;
        let workspace = app.state::<Workspace>();
        let mut overviews = Vec::with_capacity(args.source_ids.len());
        for source_id in args.source_ids {
            let id = Uuid::parse_str(&source_id).map_err(|_| "Source ID 无效。".to_string())?;
            overviews.push(overview::get(&workspace, id)?);
        }
        encode_output(json!({"sources":overviews}), Vec::new())
    })
}

fn read_source<'a>(
    app: &'a AppHandle,
    call: &'a ToolCall,
    citation_index: &'a mut usize,
) -> ToolFuture<'a> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            source_id: String,
            page_start: u32,
            page_end: u32,
        }
        let args: Args = serde_json::from_str(&call.arguments)
            .map_err(|_| "read_source 参数无效。".to_string())?;
        let source_id =
            Uuid::parse_str(&args.source_id).map_err(|_| "Source ID 无效。".to_string())?;
        let workspace = app.state::<Workspace>();
        if workspace.overview(source_id)?.is_none() {
            return Err("Source 尚未初始化，当前不可供 Explanation 读取。".into());
        }
        let (start, end) = source::pdf::page_range(
            &json!({"page_start":args.page_start,"page_end":args.page_end}),
        )?;
        let bridge = app.state::<pdf::ParserBridge>();
        let (value, citations) =
            source::pdf::read_source(&bridge, &workspace, source_id, start, end, citation_index)
                .await?;
        encode_output(value, citations)
    })
}

fn get_skill_menu<'a>(_: &'a AppHandle, call: &'a ToolCall, _: &'a mut usize) -> ToolFuture<'a> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {}
        let _: Args = serde_json::from_str(&call.arguments)
            .map_err(|_| "get_skill_menu 参数无效。".to_string())?;
        encode_output(
            json!({"skills":markdown::load_markdown("skill/README.md")?}),
            Vec::new(),
        )
    })
}

fn get_skill<'a>(_: &'a AppHandle, call: &'a ToolCall, _: &'a mut usize) -> ToolFuture<'a> {
    Box::pin(async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            skill_id: String,
        }
        let args: Args = serde_json::from_str(&call.arguments)
            .map_err(|_| "get_skill 参数无效。".to_string())?;
        let content = markdown::load_open_skill(&args.skill_id)?;
        encode_output(
            json!({"skill_id":args.skill_id,"content":content}),
            Vec::new(),
        )
    })
}

fn encode_output(value: Value, citations: Vec<SourceCitation>) -> Result<ToolExecution, String> {
    let content = serde_json::to_string(&value).map_err(|_| "工具结果无法编码。".to_string())?;
    if content.len() > MAX_TOOL_OUTPUT_BYTES {
        return Err("工具结果超过安全长度限制，请缩小查询范围。".into());
    }
    Ok(ToolExecution {
        content,
        citations,
        actions: Vec::new(),
    })
}

#[cfg(test)]
#[path = "../../../../tests/agent_tools.rs"]
mod tests;
