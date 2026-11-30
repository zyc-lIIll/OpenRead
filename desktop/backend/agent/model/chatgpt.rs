use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use reqwest::{Response, StatusCode};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use crate::ai_verification::chatgpt::{self as auth, ChatGptService};

use super::{
    retry_on_connect, AgentState, ConnectRetryPolicy, ModelRoute, Request, ToolChoice, WebCitation,
};

pub(super) struct SentResponse {
    pub response: Response,
    pub client_request_id: String,
}

// Keep failures actionable without exposing request details.
pub(super) fn send_error_message(is_timeout: bool, is_connect: bool) -> &'static str {
    if is_timeout {
        "连接 ChatGPT 超时，请检查网络后重试。"
    } else if is_connect {
        "无法连接 ChatGPT，请检查网络或代理设置。"
    } else {
        "ChatGPT 请求发送失败，请重试。"
    }
}

pub(super) async fn send(
    app: &AppHandle,
    state: &AgentState,
    route: &ModelRoute,
    request: &Request,
    use_search: bool,
    retry_policy: ConnectRetryPolicy,
    on_retry: &mut impl FnMut(u32),
) -> Result<SentResponse, String> {
    let ModelRoute::Chatgpt {
        model_id,
        registration_id,
    } = route
    else {
        return Err("模型路由与 ChatGPT 适配器不匹配。".into());
    };
    if request.tools.iter().any(|tool| {
        tool.get("type").and_then(Value::as_str) != Some("function") && !is_search_tool(tool)
    }) {
        return Err("ChatGPT 适配器不支持当前请求中的工具类型。".into());
    }
    let service = app.state::<ChatGptService>().inner().clone();
    let expected_registration_id = registration_id.clone();
    let client = state.chatgpt_client.clone();
    let url = "https://api.openai.com/v1/responses";
    let body = request_body(model_id, request, use_search);
    retry_on_connect(
        retry_policy,
        || {
            let service = service.clone();
            let expected_registration_id = expected_registration_id.clone();
            let client = client.clone();
            let body = &body;
            async move {
                let token = tauri::async_runtime::spawn_blocking(move || {
                    auth::model_access_token_for(&service, &expected_registration_id)
                })
                .await
                .map_err(|_| SendError::Failure("无法读取 ChatGPT 授权。".into()))?
                .map_err(SendError::Refresh)?
                .ok_or_else(|| SendError::Failure("请先登录并授权使用 ChatGPT 额度。".into()))?;
                let request_id = Uuid::new_v4().to_string();
                client
                    .post(url)
                    .bearer_auth(token)
                    .header("x-client-request-id", &request_id)
                    .json(body)
                    .timeout(Duration::from_secs(600))
                    .send()
                    .await
                    .map(|response| SentResponse {
                        response,
                        client_request_id: request_id.clone(),
                    })
                    .map_err(|error| SendError::Request { error, request_id })
            }
        },
        SendError::is_connect,
        |attempt| on_retry(attempt),
    )
    .await
    .map_err(SendError::message)
}

enum SendError {
    Refresh(String),
    Request {
        error: reqwest::Error,
        request_id: String,
    },
    Failure(String),
}

impl SendError {
    fn is_connect(&self) -> bool {
        match self {
            Self::Refresh(message) => message == auth::TEMPORARY_REFRESH_CONNECT_ERROR,
            Self::Request { error, .. } => error.is_connect(),
            Self::Failure(_) => false,
        }
    }

    fn message(self) -> String {
        match self {
            Self::Refresh(message) | Self::Failure(message) => message,
            Self::Request { error, request_id } => {
                format!(
                    "{}（请求编号：{request_id}）",
                    send_error_message(error.is_timeout(), error.is_connect())
                )
            }
        }
    }
}

pub(super) fn request_body(model: &str, request: &Request, use_search: bool) -> Value {
    let mut body = json!({
        "model":model,
        "instructions":instructions(request, use_search),
        "input":responses_input(request),
        "store":request.store,
        "stream":request.stream
    });
    let functions = request
        .tools
        .iter()
        .filter(|tool| tool.get("type").and_then(Value::as_str) == Some("function"))
        .map(|tool| {
            json!({
                "type":"function",
                "name":tool["name"],
                "description":tool["description"],
                "parameters":tool["parameters"],
                "strict":false
            })
        })
        .collect::<Vec<_>>();
    let mut tools = Vec::new();
    if !functions.is_empty() {
        tools.push(json!({
            "type":"namespace",
            "name":"openread",
            "description":"Read imported sources, load skills, and select an Explanation work type.",
            "tools":functions
        }));
    }
    if use_search && has_search_tool(request) {
        tools.push(json!({"type":"web_search"}));
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
        body["tool_choice"] = json!(match request.tool_choice {
            ToolChoice::None => "none",
            ToolChoice::Auto => "auto",
            ToolChoice::Required => "required",
        });
    }
    if let Some(effort) = request.reasoning_effort.api_value() {
        body["reasoning"] = json!({"effort":effort});
    }
    body
}

fn instructions(request: &Request, use_search: bool) -> String {
    if !has_search_tool(request) || use_search {
        request.instructions.clone()
    } else {
        format!(
            "{}\n\n当前 ChatGPT 请求未提供联网搜索工具；本轮未执行搜索，不得声称已检索外部资料。",
            request.instructions
        )
    }
}

fn responses_input(request: &Request) -> Vec<Value> {
    let contexts = &request.context.0;
    let mut skipped_calls = HashSet::new();
    let mut skip_assistant_at = HashSet::new();
    let mut contexts_at = HashMap::<usize, Vec<&Vec<Value>>>::new();
    for context in contexts {
        contexts_at
            .entry(context.input_index)
            .or_default()
            .push(&context.output);
        let has_output_text = context.output.iter().any(|item| {
            item.get("type").and_then(Value::as_str) == Some("message")
                && item
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts.iter().any(|part| {
                            part.get("type").and_then(Value::as_str) == Some("output_text")
                        })
                    })
        });
        if has_output_text {
            skip_assistant_at.insert(context.input_index);
        }
        skipped_calls.extend(context.output.iter().filter_map(|item| {
            (item.get("type").and_then(Value::as_str) == Some("function_call"))
                .then(|| {
                    item.get("call_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .flatten()
        }));
    }

    let mut input = Vec::new();
    for index in 0..=request.input.len() {
        if let Some(outputs) = contexts_at.get(&index) {
            for output in outputs {
                input.extend(output.iter().cloned());
            }
        }
        let Some(item) = request.input.get(index) else {
            continue;
        };
        let role = item.get("role").and_then(Value::as_str);
        let call_id = item.get("call_id").and_then(Value::as_str);
        let is_replayed_function_call = item.get("type").and_then(Value::as_str)
            == Some("function_call")
            && call_id.is_some_and(|id| skipped_calls.contains(id));
        if skip_assistant_at.contains(&index) && role == Some("assistant")
            || is_replayed_function_call
        {
            continue;
        }
        input.push(item.clone());
    }
    input
}

pub(super) fn has_search_tool(request: &Request) -> bool {
    request
        .tools
        .iter()
        .any(|tool| tool.get("type").and_then(Value::as_str) == Some("web_search"))
}

pub(super) fn error_rejects_search(body: &str, request: &Request) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let search_index = usize::from(has_function_tool(request));
    let expected = format!("tools[{search_index}]");
    value
        .pointer("/error/param")
        .and_then(Value::as_str)
        .or_else(|| value.get("param").and_then(Value::as_str))
        .is_some_and(|param| param == format!("{expected}.type"))
}

fn is_search_tool(tool: &Value) -> bool {
    tool.get("type").and_then(Value::as_str) == Some("web_search")
}

pub(super) fn has_function_tool(request: &Request) -> bool {
    request
        .tools
        .iter()
        .any(|tool| tool.get("type").and_then(Value::as_str) == Some("function"))
}

pub(super) fn decode(value: &Value, event_name: Option<&str>) -> Result<Vec<super::Event>, String> {
    use super::Event;
    let name = value.get("type").and_then(Value::as_str).or(event_name);
    Ok(match name {
        Some("response.output_text.delta") => value
            .get("delta")
            .and_then(Value::as_str)
            .map(|text| vec![Event::Text(text.to_string())])
            .unwrap_or_default(),
        Some(
            "response.function_call_arguments.delta" | "response.function_call_arguments.done",
        ) => Vec::new(),
        Some(name) if name.starts_with("response.web_search_call.") => vec![Event::SearchProgress],
        Some("response.completed") => {
            vec![Event::Completed(value.pointer("/response/output").cloned())]
        }
        Some("response.incomplete")
            if value
                .pointer("/response/incomplete_details/reason")
                .and_then(Value::as_str)
                == Some("max_output_tokens") =>
        {
            vec![Event::Truncated(value.pointer("/response/output").cloned())]
        }
        Some("response.failed" | "response.incomplete" | "error") => vec![Event::Failed(
            value
                .pointer("/response/error/code")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )],
        _ => Vec::new(),
    })
}

pub(super) fn tool_calls(output: &[Value]) -> Result<Vec<super::ModelToolCall>, String> {
    output
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call"))
        .map(|item| {
            let id = item
                .get("call_id")
                .and_then(Value::as_str)
                .ok_or("ChatGPT 函数调用缺少调用 ID。")?;
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or("ChatGPT 函数调用缺少名称。")?;
            let arguments = item
                .get("arguments")
                .and_then(Value::as_str)
                .ok_or("ChatGPT 函数调用缺少完整参数。")?;
            Ok(super::ModelToolCall {
                id: id.to_owned(),
                name: match item.get("namespace").and_then(Value::as_str) {
                    Some("openread") | None => name.to_owned(),
                    Some(namespace) => format!("{namespace}.{name}"),
                },
                arguments: arguments.to_owned(),
            })
        })
        .collect()
}

pub(super) fn citations(output: &[Value]) -> Vec<WebCitation> {
    let mut citations = Vec::new();
    let mut message_offset = 0;
    for item in output {
        let Some(parts) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        let part_text_len = parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(|text| text.chars().count())
            .sum::<usize>();
        let mut part_offset = 0;
        for part in parts {
            let current_offset = part_offset;
            part_offset += part
                .get("text")
                .and_then(Value::as_str)
                .map(|text| text.chars().count())
                .unwrap_or(0);
            let Some(annotations) = part.get("annotations").and_then(Value::as_array) else {
                continue;
            };
            for annotation in annotations {
                if annotation.get("type").and_then(Value::as_str) != Some("url_citation") {
                    continue;
                }
                let Some(raw_url) = annotation.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let Ok(url) = url::Url::parse(raw_url) else {
                    continue;
                };
                if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
                    continue;
                }
                citations.push(WebCitation {
                    title: annotation
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(raw_url)
                        .to_owned(),
                    url: url.to_string(),
                    index: message_offset
                        + current_offset
                        + annotation
                            .get("end_index")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as usize,
                });
            }
        }
        message_offset += part_text_len;
    }
    citations
}

pub(super) fn error_rejects_images(body: &str) -> bool {
    super::error_rejects_images(body)
}

pub(super) fn request_error(status: u16, request: &Request, search_unavailable: bool) -> String {
    if status == StatusCode::BAD_REQUEST.as_u16()
        && request.reasoning_effort.api_value().is_some()
        && (search_unavailable || !has_search_tool(request))
    {
        return "模型请求失败（HTTP 400）。如果该模型不支持当前思考强度，请改用“自动”后重试。"
            .into();
    }
    super::http_error_message(status)
}
