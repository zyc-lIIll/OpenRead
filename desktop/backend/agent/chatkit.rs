use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    net::TcpListener as StdTcpListener,
    sync::{Arc, Mutex},
};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::State,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::Response,
    routing::any,
    Router,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use futures_util::stream;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::sync::{mpsc, oneshot, watch, Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use super::{
    annotation::{Context as AnnotationContext, LaunchContext as AnnotationLaunchContext},
    citation::{Citation, CitationTarget},
    AgentState, AssistantStatus, CompletionEvent, ReasoningEffort, ThreadAgent,
};
use super::{
    explanation::WorkTypeState,
    tool::explanation::OPEN_EXPLANATION_ACTION,
};
use crate::acr::{AnnotationAnchor, ArchiveBootstrap, Conversation, ConversationKind, Message, MessageRole};

const MAX_REQUEST_BYTES: usize = 256 * 1024;

#[derive(Clone)]
struct ServerState {
    app: AppHandle,
    agent: AgentState,
    threads: ThreadStore,
    deleted_client_sessions: Arc<Mutex<HashSet<String>>>,
}

struct ThreadRecord {
    id: String,
    client_session_id: Option<String>,
    created_at: String,
    title: Option<String>,
    items: Vec<Value>,
    latest_user_message_id: Option<String>,
    latest_user_text: Option<String>,
    pending_action: Option<PendingAction>,
    action_replay: Option<ActionReplay>,
    agent: ThreadAgent,
    work_type: Arc<Mutex<WorkTypeState>>,
    request_lock: Arc<AsyncMutex<()>>,
}

#[derive(Clone, Default)]
pub(super) struct ThreadStore(Arc<Mutex<HashMap<String, ThreadRecord>>>);

impl ThreadStore {
    fn lock(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'_, HashMap<String, ThreadRecord>>> {
        self.0.lock()
    }
}

struct PendingAction {
    id: String,
    user_message_id: String,
    issued_at: DateTime<Utc>,
    text: String,
    model_id: String,
    decision: oneshot::Sender<bool>,
    handoff: oneshot::Receiver<()>,
}

struct ActionReplay {
    id: String,
    accepted: bool,
    result: watch::Receiver<Option<ActionResult>>,
}

enum ActionExecution {
    Replay {
        offer_id: String,
        result: watch::Receiver<Option<ActionResult>>,
    },
    Start {
        pending: PendingAction,
        result: watch::Sender<Option<ActionResult>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum ActionResult {
    Handoff {
        offer_id: String,
        text: String,
        model_id: String,
    },
    Dismissed {
        offer_id: String,
    },
}

pub(super) fn start(
    listener: StdTcpListener,
    app: AppHandle,
    agent: AgentState,
    threads: ThreadStore,
) {
    let state = ServerState {
        app,
        agent,
        threads,
        deleted_client_sessions: Arc::default(),
    };
    tauri::async_runtime::spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
            return;
        };
        let router = Router::new()
            .route("/chatkit", any(handle))
            .with_state(state);
        let _ = axum::serve(listener, router).await;
    });
}

pub(super) fn restore_archive_threads(
    app: &AppHandle,
    state: &AgentState,
    archive: &ArchiveBootstrap,
) -> Result<(), String> {
    let workspace = app.state::<crate::source::Workspace>();
    let mut restored = Vec::with_capacity(archive.conversations.len());
    for conversation in &archive.conversations {
        let agent = match conversation.kind {
            ConversationKind::Explanation => ThreadAgent::Explanation,
            ConversationKind::Annotation => ThreadAgent::Annotation(archive_annotation_context(
                &workspace,
                archive,
                conversation,
            )?),
        };
        let items = conversation
            .messages
            .iter()
            .map(|message| archive_message(&conversation.id, message))
            .collect::<Vec<_>>();
        let latest_user = conversation
            .messages
            .iter()
            .rev()
            .find(|message| message.role == MessageRole::User);
        let latest_user_message_id = latest_user.map(|message| message.id.clone());
        let latest_user_text = latest_user.map(|message| archive_message_text(message));
        let created_at = conversation
            .created_at
            .clone()
            .unwrap_or_else(|| Utc::now().to_rfc3339());
        let work_type = latest_user_message_id
            .clone()
            .map(WorkTypeState::for_message)
            .unwrap_or_default();
        restored.push(ThreadRecord {
            id: conversation.id.clone(),
            client_session_id: None,
            created_at,
            title: conversation.title.clone().or_else(|| {
                latest_user_text.as_deref().map(thread_title)
            }),
            items,
            latest_user_message_id,
            latest_user_text,
            pending_action: None,
            action_replay: None,
            agent,
            work_type: Arc::new(Mutex::new(work_type)),
            request_lock: Arc::new(AsyncMutex::new(())),
        });
    }
    let mut threads = state
        .threads
        .lock()
        .map_err(|_| "聊天状态暂不可用。".to_string())?;
    for thread in restored {
        threads.insert(thread.id.clone(), thread);
    }
    Ok(())
}

fn archive_annotation_context(
    workspace: &crate::source::Workspace,
    archive: &ArchiveBootstrap,
    conversation: &Conversation,
) -> Result<AnnotationContext, String> {
    let annotation = archive
        .annotations
        .iter()
        .find(|annotation| annotation.discussion_id.as_deref() == Some(&conversation.id))
        .ok_or_else(|| "ACR Annotation 对话缺少批注锚点。".to_string())?;
    match &annotation.anchor {
        AnnotationAnchor::Pdf {
            source_id,
            page_number,
            excerpt,
            ..
        } => Ok(AnnotationContext::source(
            source_id.clone(),
            workspace.source_name(source_id)?,
            *page_number,
            workspace.overview(source_id)?,
            excerpt.clone(),
        )),
        AnnotationAnchor::Markdown {
            source_id,
            source_range,
            excerpt,
            ..
        } => Ok(AnnotationContext::markdown(
            source_id.clone(),
            workspace.source_name(source_id)?,
            source_range.start,
            source_range.end,
            excerpt.clone(),
        )),
        AnnotationAnchor::Conversation {
            conversation_id,
            excerpt,
            ..
        } => {
            let parent = archive
                .conversations
                .iter()
                .find(|parent| parent.id == *conversation_id)
                .ok_or_else(|| "ACR 批注引用了不存在的对话。".to_string())?;
            Ok(AnnotationContext::thread(
                archive_transcript(parent),
                excerpt.clone(),
            ))
        }
    }
}

fn archive_transcript(conversation: &Conversation) -> String {
    conversation
        .messages
        .iter()
        .map(|message| {
            let role = match message.role {
                MessageRole::User => "用户",
                MessageRole::Assistant => "OpenRead",
            };
            format!("{role}：{}", archive_message_text(message))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn archive_message_text(message: &Message) -> String {
    message
        .parts
        .iter()
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join("")
}

fn archive_message(thread_id: &str, message: &Message) -> Value {
    let content = message
        .parts
        .iter()
        .map(|part| {
            let annotations = part
                .citations
                .iter()
                .map(archive_citation)
                .collect::<Vec<_>>();
            match message.role {
                MessageRole::User => json!({
                    "type":"input_text",
                    "text":part.text,
                    "annotations":annotations
                }),
                MessageRole::Assistant => json!({
                    "type":"output_text",
                    "text":part.text,
                    "annotations":annotations
                }),
            }
        })
        .collect::<Vec<_>>();
    let created_at = message
        .created_at
        .clone()
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    match message.role {
        MessageRole::User => json!({
            "type":"user_message",
            "id":message.id,
            "thread_id":thread_id,
            "created_at":created_at,
            "content":content,
            "attachments":[],
            "quoted_text":null,
            "inference_options":{"model":"","tool_choice":null}
        }),
        MessageRole::Assistant => json!({
            "type":"assistant_message",
            "id":message.id,
            "thread_id":thread_id,
            "created_at":created_at,
            "content":content
        }),
    }
}

fn archive_citation(citation: &crate::acr::Citation) -> Value {
    let source = match &citation.target {
        crate::acr::CitationTarget::Source {
            source_id,
            page_number,
        } => json!({
            "type":"entity",
            "id":format!("{source_id}:{page_number}"),
            "title":source_id,
            "description":format!("PDF 第 {page_number} 页"),
            "label":"原文位置",
            "inline_label":format!("p.{page_number}"),
            "interactive":true,
            "data":{"sourceId":source_id,"pageNumber":page_number.to_string()}
        }),
        crate::acr::CitationTarget::Url { url, title } => json!({
            "type":"url",
            "url":url,
            "title":title
        }),
    };
    json!({"type":"annotation","source":source,"index":citation.offset})
}

async fn handle(State(state): State<ServerState>, request: Request<Body>) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let Some(origin) = origin
        .filter(|origin| allowed_origin(origin))
        .map(str::to_owned)
    else {
        return response(StatusCode::FORBIDDEN, "application/json", "{}", None);
    };
    if request.method() == Method::OPTIONS {
        return preflight_response(&origin);
    }
    if request.method() != Method::POST {
        return response(
            StatusCode::METHOD_NOT_ALLOWED,
            "application/json",
            "{}",
            Some(&origin),
        );
    }
    if !authorized(request.headers(), &state.agent.token) {
        return response(
            StatusCode::UNAUTHORIZED,
            "application/json",
            "{}",
            Some(&origin),
        );
    }
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_none_or(|content_type| {
            !content_type.split(';').next().is_some_and(|media_type| {
                media_type.trim().eq_ignore_ascii_case("application/json")
            })
        })
    {
        return response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "application/json",
            "{}",
            Some(&origin),
        );
    }
    let reasoning_effort = match request.headers().get("x-openread-reasoning-effort") {
        Some(value) => match value.to_str().ok().and_then(ReasoningEffort::parse) {
            Some(effort) => effort,
            None => return chatkit_error(StatusCode::BAD_REQUEST, "思考强度设置无效。", &origin),
        },
        None => ReasoningEffort::Auto,
    };
    let body = match to_bytes(request.into_body(), MAX_REQUEST_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "application/json",
                "{}",
                Some(&origin),
            )
        }
    };
    let request: Value = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            return response(
                StatusCode::BAD_REQUEST,
                "application/json",
                "{}",
                Some(&origin),
            )
        }
    };
    handle_request(state, request, reasoning_effort, &origin).await
}

async fn handle_request(
    state: ServerState,
    request: Value,
    reasoning_effort: ReasoningEffort,
    origin: &str,
) -> Response {
    let Some(operation) = request.get("type").and_then(Value::as_str) else {
        return response(
            StatusCode::BAD_REQUEST,
            "application/json",
            "{}",
            Some(origin),
        );
    };
    match operation {
        "threads.create" | "threads.add_user_message" => {
            let params = &request["params"];
            let input = &params["input"];
            let route_id = input
                .pointer("/inference_options/model")
                .and_then(Value::as_str);
            let Some(route_id) = route_id.filter(|id| !id.is_empty()) else {
                return chatkit_error(StatusCode::BAD_REQUEST, "请选择一个模型。", origin);
            };
            let Some(text) = user_text(input) else {
                return chatkit_error(StatusCode::BAD_REQUEST, "请输入文字消息。", origin);
            };
            if input
                .get("attachments")
                .and_then(Value::as_array)
                .is_some_and(|attachments| !attachments.is_empty())
            {
                return chatkit_error(StatusCode::BAD_REQUEST, "当前聊天暂不支持附件。", origin);
            }
            let (
                thread_id,
                created,
                user_item,
                history,
                thread_agent,
                work_type_state,
                is_follow_up,
                request_guard,
            ) = if operation == "threads.create" {
                let id = format!("thread_{}", Uuid::new_v4().simple());
                let created_at = Utc::now().to_rfc3339();
                let user_item = user_message(&id, &text, route_id);
                let user_message_id = user_item["id"].as_str().unwrap_or_default().to_string();
                let client_session_id =
                    match params.get("client_session_id").and_then(Value::as_str) {
                        Some(id) => match Uuid::parse_str(id) {
                            Ok(id) => Some(id.to_string()),
                            Err(_) => {
                                return chatkit_error(
                                    StatusCode::BAD_REQUEST,
                                    "聊天会话标识无效。",
                                    origin,
                                );
                            }
                        },
                        None => None,
                    };
                let thread_agent = match resolve_thread_agent(&state, params.get("agent")).await {
                    Ok(agent) => agent,
                    Err(error) => return chatkit_error(StatusCode::BAD_REQUEST, &error, origin),
                };
                let request_lock = Arc::new(AsyncMutex::new(()));
                let request_guard = request_lock.clone().lock_owned().await;
                let Ok(deleted_sessions) = state.deleted_client_sessions.lock() else {
                    return chatkit_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "聊天状态暂不可用。",
                        origin,
                    );
                };
                if client_session_id
                    .as_ref()
                    .is_some_and(|id| deleted_sessions.contains(id))
                {
                    return chatkit_error(StatusCode::GONE, "批注会话已关闭。", origin);
                }
                let mut record = ThreadRecord {
                    id: id.clone(),
                    client_session_id,
                    created_at,
                    title: Some(thread_title(&text)),
                    items: Vec::new(),
                    latest_user_message_id: Some(user_message_id.clone()),
                    latest_user_text: Some(text.clone()),
                    pending_action: None,
                    action_replay: None,
                    agent: thread_agent.clone(),
                    work_type: Arc::new(Mutex::new(WorkTypeState::for_message(user_message_id))),
                    request_lock,
                };
                record.items.push(user_item.clone());
                let history = thread_model_history(&record.items, &record.agent);
                let created = thread_created(&record);
                let work_type_state = record.work_type.clone();
                let Ok(mut threads) = state.threads.lock() else {
                    return chatkit_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "聊天状态暂不可用。",
                        origin,
                    );
                };
                threads.insert(id.clone(), record);
                drop(deleted_sessions);
                (
                    id,
                    Some(created),
                    user_item,
                    history,
                    thread_agent,
                    work_type_state,
                    false,
                    request_guard,
                )
            } else {
                if params.get("agent").is_some() {
                    return chatkit_error(
                        StatusCode::BAD_REQUEST,
                        "对话 Agent 必须在创建 thread 时指定。",
                        origin,
                    );
                }
                let Some(thread_id) = params.get("thread_id").and_then(Value::as_str) else {
                    return chatkit_error(StatusCode::BAD_REQUEST, "找不到当前对话。", origin);
                };
                let thread_id = thread_id.to_string();
                let request_lock = {
                    let Ok(threads) = state.threads.lock() else {
                        return chatkit_error(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "聊天状态暂不可用。",
                            origin,
                        );
                    };
                    let Some(record) = threads.get(&thread_id) else {
                        return chatkit_error(
                            StatusCode::NOT_FOUND,
                            "当前对话已结束，请新建对话。",
                            origin,
                        );
                    };
                    record.request_lock.clone()
                };
                let request_guard = request_lock.lock_owned().await;
                let user_item = user_message(&thread_id, &text, route_id);
                let Ok(mut threads) = state.threads.lock() else {
                    return chatkit_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "聊天状态暂不可用。",
                        origin,
                    );
                };
                let Some(record) = threads.get_mut(&thread_id) else {
                    return chatkit_error(
                        StatusCode::NOT_FOUND,
                        "当前对话已结束，请新建对话。",
                        origin,
                    );
                };
                let is_follow_up = has_prior_user_message(&record.items);
                if record.title.is_none() {
                    record.title = Some(thread_title(&text));
                }
                let Some(user_message_id) = user_item["id"].as_str().map(str::to_string) else {
                    return chatkit_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "用户消息状态暂不可用。",
                        origin,
                    );
                };
                let Ok(mut work_type) = record.work_type.lock() else {
                    return chatkit_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "聊天状态暂不可用。",
                        origin,
                    );
                };
                work_type.begin_message(user_message_id.clone());
                drop(work_type);
                record.latest_user_message_id = Some(user_message_id);
                record.latest_user_text = Some(text.clone());
                record.pending_action = None;
                record.action_replay = None;
                record.items.push(user_item.clone());
                let history = thread_model_history(&record.items, &record.agent);
                (
                    thread_id,
                    None,
                    user_item,
                    history,
                    record.agent.clone(),
                    record.work_type.clone(),
                    is_follow_up,
                    request_guard,
                )
            };
            stream_response(
                state,
                thread_id,
                route_id.to_string(),
                user_item,
                created,
                history,
                reasoning_effort,
                thread_agent,
                work_type_state,
                is_follow_up,
                request_guard,
                origin,
            )
        }
        "threads.get_by_id" => {
            let Some(id) = request.pointer("/params/thread_id").and_then(Value::as_str) else {
                return response(
                    StatusCode::BAD_REQUEST,
                    "application/json",
                    "{}",
                    Some(origin),
                );
            };
            let request_lock = match state.threads.lock() {
                Ok(threads) => match threads.get(id) {
                    Some(thread) => thread.request_lock.clone(),
                    None => {
                        return response(
                            StatusCode::NOT_FOUND,
                            "application/json",
                            "{}",
                            Some(origin),
                        )
                    }
                },
                Err(_) => {
                    return response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "application/json",
                        "{}",
                        Some(origin),
                    )
                }
            };
            // The active request saves its partial reply before releasing this guard on disconnect.
            let _request_guard = request_lock.lock().await;
            let Ok(threads) = state.threads.lock() else {
                return response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "application/json",
                    "{}",
                    Some(origin),
                );
            };
            match threads.get(id) {
                Some(thread) => response_json(StatusCode::OK, &thread_value(thread), Some(origin)),
                None => response(
                    StatusCode::NOT_FOUND,
                    "application/json",
                    "{}",
                    Some(origin),
                ),
            }
        }
        "threads.custom_action" => handle_custom_action(state, &request, origin).await,
        "items.list" => {
            let Some(id) = request.pointer("/params/thread_id").and_then(Value::as_str) else {
                return response(
                    StatusCode::BAD_REQUEST,
                    "application/json",
                    "{}",
                    Some(origin),
                );
            };
            let Ok(threads) = state.threads.lock() else {
                return response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "application/json",
                    "{}",
                    Some(origin),
                );
            };
            match threads.get(id) {
                Some(thread) => {
                    response_json(StatusCode::OK, &page(thread.items.clone()), Some(origin))
                }
                None => response(
                    StatusCode::NOT_FOUND,
                    "application/json",
                    "{}",
                    Some(origin),
                ),
            }
        }
        "threads.list" => {
            let Ok(threads) = state.threads.lock() else {
                return response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "application/json",
                    "{}",
                    Some(origin),
                );
            };
            response_json(
                StatusCode::OK,
                &json!({"data": thread_list(&threads), "after": null, "has_more": false}),
                Some(origin),
            )
        }
        "threads.delete" => {
            let client_session_id = match request
                .pointer("/params/client_session_id")
                .and_then(Value::as_str)
            {
                Some(id) => match Uuid::parse_str(id) {
                    Ok(id) => Some(id.to_string()),
                    Err(_) => {
                        return response(
                            StatusCode::BAD_REQUEST,
                            "application/json",
                            "{}",
                            Some(origin),
                        );
                    }
                },
                None => None,
            };
            let thread_id = request.pointer("/params/thread_id").and_then(Value::as_str);
            if client_session_id.is_none() && thread_id.is_none() {
                return response(
                    StatusCode::BAD_REQUEST,
                    "application/json",
                    "{}",
                    Some(origin),
                );
            }
            if let Some(client_session_id) = client_session_id.as_deref() {
                let Ok(mut deleted_sessions) = state.deleted_client_sessions.lock() else {
                    return response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "application/json",
                        "{}",
                        Some(origin),
                    );
                };
                deleted_sessions.insert(client_session_id.to_owned());
                let Ok(mut threads) = state.threads.lock() else {
                    return response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "application/json",
                        "{}",
                        Some(origin),
                    );
                };
                threads.retain(|id, thread| {
                    thread.client_session_id.as_deref() != Some(client_session_id)
                        && Some(id.as_str()) != thread_id
                });
            } else if let Some(thread_id) = thread_id {
                let Ok(mut threads) = state.threads.lock() else {
                    return response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "application/json",
                        "{}",
                        Some(origin),
                    );
                };
                threads.remove(thread_id);
            }
            response_json(StatusCode::OK, &json!({}), Some(origin))
        }
        _ => chatkit_error(
            StatusCode::NOT_IMPLEMENTED,
            "当前聊天操作暂不支持。",
            origin,
        ),
    }
}

async fn handle_custom_action(state: ServerState, request: &Value, origin: &str) -> Response {
    let params = &request["params"];
    let Some(thread_id) = params.get("thread_id").and_then(Value::as_str) else {
        return chatkit_error(StatusCode::BAD_REQUEST, "找不到当前对话。", origin);
    };
    let action = &params["action"];
    if action.get("type").and_then(Value::as_str) != Some(OPEN_EXPLANATION_ACTION) {
        return chatkit_error(StatusCode::BAD_REQUEST, "此对话操作无效。", origin);
    }
    let Some(offer_id) = action.pointer("/payload/offer_id").and_then(Value::as_str) else {
        return chatkit_error(StatusCode::BAD_REQUEST, "新对话建议已失效。", origin);
    };
    let Some(accepted) = action.pointer("/payload/accepted").and_then(Value::as_bool) else {
        return chatkit_error(StatusCode::BAD_REQUEST, "新对话操作无效。", origin);
    };

    let execution = {
        let Ok(mut threads) = state.threads.lock() else {
            return chatkit_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "聊天状态暂不可用。",
                origin,
            );
        };
        let Some(thread) = threads.get_mut(thread_id) else {
            return chatkit_error(StatusCode::NOT_FOUND, "当前对话已结束。", origin);
        };
        if let Some(replay) = thread
            .action_replay
            .as_ref()
            .filter(|replay| replay.id == offer_id && replay.accepted == accepted)
        {
            ActionExecution::Replay {
                offer_id: replay.id.clone(),
                result: replay.result.clone(),
            }
        } else {
            let valid = thread.pending_action.as_ref().is_some_and(|pending| {
                pending_action_valid(
                    pending,
                    offer_id,
                    thread.latest_user_message_id.as_deref(),
                    Utc::now(),
                )
            });
            if !valid {
                if thread
                    .pending_action
                    .as_ref()
                    .is_some_and(|pending| pending.id == offer_id)
                {
                    thread.pending_action = None;
                }
                return action_result_response(
                    ActionResult::Dismissed {
                        offer_id: offer_id.to_string(),
                    },
                    origin,
                );
            }
            let Some(pending) = thread.pending_action.take() else {
                return action_result_response(
                    ActionResult::Dismissed {
                        offer_id: offer_id.to_string(),
                    },
                    origin,
                );
            };
            let (result_sender, result_receiver) = watch::channel(None);
            thread.action_replay = Some(ActionReplay {
                id: offer_id.to_string(),
                accepted,
                result: result_receiver.clone(),
            });
            ActionExecution::Start {
                pending,
                result: result_sender,
            }
        }
    };

    let (offer_id, result_receiver) = match execution {
        ActionExecution::Replay { offer_id, result } => (offer_id, result),
        ActionExecution::Start { pending, result } => {
            let offer_id = pending.id.clone();
            let result_receiver = result.subscribe();
            tauri::async_runtime::spawn(async move {
                result.send_replace(Some(finish_action(pending, accepted).await));
            });
            (offer_id, result_receiver)
        }
    };
    action_result_response(
        wait_for_action_result(result_receiver, &offer_id).await,
        origin,
    )
}

async fn finish_action(pending: PendingAction, accepted: bool) -> ActionResult {
    let PendingAction {
        id,
        text,
        model_id,
        decision,
        handoff,
        ..
    } = pending;
    if decision.send(accepted).is_err() || !accepted {
        return ActionResult::Dismissed { offer_id: id };
    }
    match tokio::time::timeout(std::time::Duration::from_secs(15), handoff).await {
        Ok(Ok(())) => ActionResult::Handoff {
            offer_id: id,
            text,
            model_id,
        },
        _ => ActionResult::Dismissed { offer_id: id },
    }
}

fn action_result_response(result: ActionResult, origin: &str) -> Response {
    match result {
        ActionResult::Handoff {
            offer_id,
            text,
            model_id,
        } => client_effect_response(
            "openread.explanation.draft",
            json!({"offer_id": offer_id, "text": text, "model": model_id}),
            origin,
        ),
        ActionResult::Dismissed { offer_id } => client_effect_response(
            "openread.explanation.dismissed",
            json!({"offer_id": offer_id}),
            origin,
        ),
    }
}

async fn wait_for_action_result(
    mut receiver: watch::Receiver<Option<ActionResult>>,
    offer_id: &str,
) -> ActionResult {
    loop {
        if let Some(result) = receiver.borrow_and_update().clone() {
            return result;
        }
        if receiver.changed().await.is_err() {
            return ActionResult::Dismissed {
                offer_id: offer_id.to_string(),
            };
        }
    }
}

fn stream_response(
    state: ServerState,
    thread_id: String,
    route_id: String,
    user_item: Value,
    created: Option<Value>,
    history: Vec<Value>,
    reasoning_effort: ReasoningEffort,
    thread_agent: ThreadAgent,
    work_type_state: Arc<Mutex<WorkTypeState>>,
    is_follow_up: bool,
    request_guard: OwnedMutexGuard<()>,
    origin: &str,
) -> Response {
    let (event_tx, event_rx) = mpsc::channel::<Bytes>(16);
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let stream_state = state.clone();
    tauri::async_runtime::spawn(async move {
        let _request_guard = request_guard;
        if let Some(created) = created {
            if !send_event(&event_tx, &created).await {
                return;
            }
        }
        if !send_event(
            &event_tx,
            &json!({"type": "thread.item.done", "item": user_item}),
        )
        .await
            || !send_event(
                &event_tx,
                &json!({"type": "stream_options", "stream_options": {"allow_cancel": true}}),
            )
            .await
        {
            return;
        }
        let assistant_id = format!("message_{}", Uuid::new_v4().simple());
        let created_at = Utc::now().to_rfc3339();
        let assistant = json!({
            "type": "assistant_message",
            "id": assistant_id,
            "thread_id": thread_id,
            "created_at": created_at,
            "content": []
        });
        if !send_event(
            &event_tx,
            &json!({"type": "thread.item.added", "item": assistant}),
        )
        .await
        {
            return;
        }
        let user_message_id = user_item["id"].as_str().unwrap_or_default().to_string();
        let (completion_tx, mut completion_rx) = mpsc::unbounded_channel();
        let mut completion_task = Some(tauri::async_runtime::spawn(super::stream_completion(
            stream_state.app.clone(),
            stream_state.agent.clone(),
            route_id.clone(),
            history,
            reasoning_effort,
            thread_agent,
            work_type_state,
            user_message_id.clone(),
            is_follow_up,
            assistant_id.clone(),
            completion_tx,
        )));
        let mut cancelled = cancel_rx;
        let mut current_text = String::new();
        let mut parts = Vec::<Value>::new();
        let mut annotations = Vec::new();
        let mut content_index = 0usize;
        let mut content_open = false;
        let mut handoff_tx = None::<oneshot::Sender<()>>;
        let mut pending_offer_id = None::<String>;
        loop {
            tokio::select! {
                _ = &mut cancelled => {
                    stop_completion(&mut completion_task).await;
                    drain_pending_completion_events(
                        &mut completion_rx,
                        &mut parts,
                        &mut current_text,
                        &mut annotations,
                        &mut content_index,
                        &mut content_open,
                    );
                    clear_action_offer(&stream_state, &thread_id, &user_message_id);
                    save_partial_assistant(
                        &stream_state,
                        &thread_id,
                        &assistant_id,
                        &created_at,
                        &parts,
                        &current_text,
                        &annotations,
                        content_open,
                    );
                    return;
                }
                event = completion_rx.recv() => match event {
                    Some(CompletionEvent::Delta(delta)) => {
                        if !content_open {
                            let update = content_part_added_event(&assistant_id, content_index);
                            if !send_event(&event_tx, &update).await {
                                current_text.push_str(&delta);
                                content_open = true;
                                stop_completion(&mut completion_task).await;
                                drain_pending_completion_events(&mut completion_rx, &mut parts, &mut current_text, &mut annotations, &mut content_index, &mut content_open);
                                save_partial_assistant(&stream_state, &thread_id, &assistant_id, &created_at, &parts, &current_text, &annotations, content_open);
                                return;
                            }
                            content_open = true;
                        }
                        current_text.push_str(&delta);
                        let update = content_part_delta_event(&assistant_id, content_index, &delta);
                        if !send_event(&event_tx, &update).await {
                            stop_completion(&mut completion_task).await;
                            drain_pending_completion_events(&mut completion_rx, &mut parts, &mut current_text, &mut annotations, &mut content_index, &mut content_open);
                            save_partial_assistant(&stream_state, &thread_id, &assistant_id, &created_at, &parts, &current_text, &annotations, content_open);
                            return;
                        }
                    }
                    Some(CompletionEvent::Citation(citation)) => annotations.push(chatkit_citation(citation)),
                    Some(CompletionEvent::Activity { reply_id, segment_id, kind, text }) => {
                        let effect = activity_effect(&reply_id, segment_id, &kind, &text);
                        if !send_event(&event_tx, &effect).await {
                            stop_completion(&mut completion_task).await;
                            drain_pending_completion_events(&mut completion_rx, &mut parts, &mut current_text, &mut annotations, &mut content_index, &mut content_open);
                            save_partial_assistant(&stream_state, &thread_id, &assistant_id, &created_at, &parts, &current_text, &annotations, content_open);
                            return;
                        }
                    }
                    Some(CompletionEvent::Status { reply_id, status }) => {
                        if !send_event(&event_tx, &assistant_status_effect(&reply_id, status)).await {
                            stop_completion(&mut completion_task).await;
                            drain_pending_completion_events(&mut completion_rx, &mut parts, &mut current_text, &mut annotations, &mut content_index, &mut content_open);
                            save_partial_assistant(&stream_state, &thread_id, &assistant_id, &created_at, &parts, &current_text, &annotations, content_open);
                            return;
                        }
                    }
                    Some(CompletionEvent::SectionDone) => {
                        if content_open || !annotations.is_empty() {
                            let completed_index = content_index;
                            let had_open_content = content_open;
                            let completed_text = std::mem::take(&mut current_text);
                            let completed_annotations = std::mem::take(&mut annotations);
                            parts.push(output_text_part(&completed_text, &completed_annotations));
                            save_item(&stream_state, &thread_id, assistant_item_parts(&assistant_id, &thread_id, &created_at, &parts));
                            content_index += 1;
                            content_open = false;
                            if !had_open_content {
                                let update = content_part_added_event(&assistant_id, completed_index);
                                if !send_event(&event_tx, &update).await {
                                    stop_completion(&mut completion_task).await;
                                    drain_pending_completion_events(&mut completion_rx, &mut parts, &mut current_text, &mut annotations, &mut content_index, &mut content_open);
                                    save_partial_assistant(&stream_state, &thread_id, &assistant_id, &created_at, &parts, &current_text, &annotations, content_open);
                                    return;
                                }
                            }
                            let done = content_part_done_event(&assistant_id, completed_index, &completed_text, &completed_annotations);
                            if !send_event(&event_tx, &done).await {
                                stop_completion(&mut completion_task).await;
                                drain_pending_completion_events(&mut completion_rx, &mut parts, &mut current_text, &mut annotations, &mut content_index, &mut content_open);
                                save_partial_assistant(&stream_state, &thread_id, &assistant_id, &created_at, &parts, &current_text, &annotations, content_open);
                                return;
                            }
                        }
                    }
                    Some(CompletionEvent::ExplanationOffer { reply_id, decision }) => {
                        let (done_tx, done_rx) = oneshot::channel();
                        if let Some((offer_id, text)) = create_action_offer(
                            &stream_state,
                            &thread_id,
                            &user_message_id,
                            &route_id,
                            decision,
                            done_rx,
                        ) {
                            let _ = send_status_clear(&event_tx, &assistant_id).await;
                            let _ = send_activity_clear(&event_tx, &assistant_id, content_index as u32).await;
                            handoff_tx = Some(done_tx);
                            pending_offer_id = Some(offer_id.clone());
                            let effect = json!({
                                "type":"client_effect",
                                "name":"openread.explanation.offer",
                                "data":{"reply_id":reply_id,"offer_id":offer_id,"text":text,"model":route_id}
                            });
                            if !send_event(&event_tx, &effect).await {
                                stop_completion(&mut completion_task).await;
                                clear_action_offer(&stream_state, &thread_id, &user_message_id);
                                return;
                            }
                        }
                    }
                    Some(CompletionEvent::ExplanationOfferDismissed { reply_id }) => {
                        if let Some(offer_id) = pending_offer_id.take() {
                            clear_action_offer(&stream_state, &thread_id, &user_message_id);
                            let _ = send_event(
                                &event_tx,
                                &json!({
                                    "type":"client_effect",
                                    "name":"openread.explanation.dismissed",
                                    "data":{"reply_id":reply_id,"offer_id":offer_id}
                                }),
                            )
                            .await;
                        }
                    }
                    Some(CompletionEvent::ExplanationHandoff) => {
                        let _ = wait_completion(&mut completion_task).await;
                        let _ = send_status_clear(&event_tx, &assistant_id).await;
                        let _ = send_activity_clear(&event_tx, &assistant_id, content_index as u32).await;
                        if content_open || !annotations.is_empty() {
                            let done = content_part_done_event(&assistant_id, content_index, &current_text, &annotations);
                            let _ = send_event(&event_tx, &done).await;
                            parts.push(output_text_part(&current_text, &annotations));
                        }
                        let item = assistant_item_parts(&assistant_id, &thread_id, &created_at, &parts);
                        let _ = send_event(&event_tx, &json!({"type":"thread.item.done", "item":item})).await;
                        if let Some(done_tx) = handoff_tx.take() {
                            let _ = done_tx.send(());
                        }
                        return;
                    }
                    Some(CompletionEvent::Complete) => {
        let _ = wait_completion(&mut completion_task).await;
                        let _ = send_status_clear(&event_tx, &assistant_id).await;
                        if content_open || !annotations.is_empty() {
                            let done = content_part_done_event(&assistant_id, content_index, &current_text, &annotations);
                            let _ = send_event(&event_tx, &done).await;
                            parts.push(output_text_part(&current_text, &annotations));
                        }
                        let item = assistant_item_parts(&assistant_id, &thread_id, &created_at, &parts);
                        if !parts.is_empty() {
                            save_item(&stream_state, &thread_id, item.clone());
                        }
                        let _ = send_event(&event_tx, &json!({"type": "thread.item.done", "item": item})).await;
                        if let Some(offer_id) = pending_offer_id.take() {
                            clear_action_offer(&stream_state, &thread_id, &user_message_id);
                            let _ = send_event(
                                &event_tx,
                                &json!({"type":"client_effect","name":"openread.explanation.dismissed","data":{"offer_id":offer_id}}),
                            )
                            .await;
                        }
                        return;
                    }
                    Some(CompletionEvent::Error(message)) => {
                        let _ = wait_completion(&mut completion_task).await;
                        let _ = send_status_clear(&event_tx, &assistant_id).await;
                        let _ = send_activity_clear(&event_tx, &assistant_id, content_index as u32).await;
                        if let Some(offer_id) = pending_offer_id.take() {
                            clear_action_offer(&stream_state, &thread_id, &user_message_id);
                            let _ = send_event(
                                &event_tx,
                                &json!({"type":"client_effect","name":"openread.explanation.dismissed","data":{"offer_id":offer_id}}),
                            )
                            .await;
                        }
                        if content_open || !annotations.is_empty() {
                            let done = content_part_done_event(&assistant_id, content_index, &current_text, &annotations);
                            let _ = send_event(&event_tx, &done).await;
                            parts.push(output_text_part(&current_text, &annotations));
                        }
                        if !parts.is_empty() {
                            let item = assistant_item_parts(&assistant_id, &thread_id, &created_at, &parts);
                            save_item(&stream_state, &thread_id, item.clone());
                            let _ = send_event(&event_tx, &json!({"type": "thread.item.done", "item": item})).await;
                        }
                        let _ = send_event(&event_tx, &json!({"type": "error", "code": "custom", "message": message, "allow_retry": false})).await;
                        return;
                    }
                    None => {
                        let _ = wait_completion(&mut completion_task).await;
                        let _ = send_status_clear(&event_tx, &assistant_id).await;
                        let _ = send_activity_clear(&event_tx, &assistant_id, content_index as u32).await;
                        if content_open || !annotations.is_empty() {
                            let done = content_part_done_event(&assistant_id, content_index, &current_text, &annotations);
                            let _ = send_event(&event_tx, &done).await;
                            parts.push(output_text_part(&current_text, &annotations));
                        }
                        if !parts.is_empty() {
                            let item = assistant_item_parts(&assistant_id, &thread_id, &created_at, &parts);
                            save_item(&stream_state, &thread_id, item.clone());
                            let _ = send_event(&event_tx, &json!({"type": "thread.item.done", "item": item})).await;
                        }
                        let _ = send_event(&event_tx, &json!({"type": "error", "code": "stream_error", "message": "模型响应流中断。", "allow_retry": false})).await;
                        return;
                    }
                }
            }
        }
    });
    let stream = stream::unfold(
        (event_rx, CancelOnDrop(Some(cancel_tx))),
        |(mut rx, guard)| async move {
            rx.recv()
                .await
                .map(|event| (Ok::<Bytes, Infallible>(event), (rx, guard)))
        },
    );
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache, no-transform")
        .body(Body::from_stream(stream))
        .unwrap();
    cors_headers(response.headers_mut(), origin);
    response
}

async fn stop_completion(
    task: &mut Option<tauri::async_runtime::JoinHandle<()>>,
) {
    if let Some(task) = task.take() {
        task.abort();
        let _ = task.await;
    }
}

async fn wait_completion(
    task: &mut Option<tauri::async_runtime::JoinHandle<()>>,
) {
    if let Some(task) = task.take() {
        let _ = task.await;
    }
}

fn activity_effect(reply_id: &str, segment_id: u32, kind: &str, text: &str) -> Value {
    json!({
        "type":"client_effect",
        "name":"openread.agent.activity",
        "data":{"reply_id":reply_id,"segment_id":segment_id,"kind":kind,"text":text}
    })
}

fn assistant_status_effect(reply_id: &str, status: AssistantStatus) -> Value {
    let data = match status {
        AssistantStatus::Thinking => json!({"reply_id":reply_id,"status":"thinking"}),
        AssistantStatus::Reconnecting { attempt } => {
            json!({"reply_id":reply_id,"status":"reconnecting","attempt":attempt})
        }
        AssistantStatus::Clear => json!({"reply_id":reply_id,"status":"clear"}),
    };
    json!({"type":"client_effect","name":"openread.agent.status","data":data})
}

async fn send_status_clear(sender: &mpsc::Sender<Bytes>, reply_id: &str) -> bool {
    send_event(
        sender,
        &assistant_status_effect(reply_id, AssistantStatus::Clear),
    )
    .await
}

async fn send_activity_clear(
    sender: &mpsc::Sender<Bytes>,
    reply_id: &str,
    segment_id: u32,
) -> bool {
    send_event(sender, &activity_effect(reply_id, segment_id, "clear", "")).await
}

fn client_effect_response(name: &str, data: Value, origin: &str) -> Response {
    let event = json!({"type":"client_effect","name":name,"data":data});
    let body = serde_json::to_string(&event).unwrap_or_else(|_| "{}".into());
    let body = format!("data: {body}\n\n");
    response(StatusCode::OK, "text/event-stream", &body, Some(origin))
}

struct CancelOnDrop(Option<oneshot::Sender<()>>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            let _ = cancel.send(());
        }
    }
}

async fn send_event(sender: &mpsc::Sender<Bytes>, event: &Value) -> bool {
    let Ok(data) = serde_json::to_vec(event) else {
        return false;
    };
    let mut bytes = b"data: ".to_vec();
    bytes.extend_from_slice(&data);
    bytes.extend_from_slice(b"\n\n");
    sender.send(Bytes::from(bytes)).await.is_ok()
}

fn content_part_added_event(item_id: &str, content_index: usize) -> Value {
    json!({
        "type": "thread.item.updated",
        "item_id": item_id,
        "update": {
            "type": "assistant_message.content_part.added",
            "content_index": content_index,
            "content": {"type": "output_text", "text": "", "annotations": []}
        }
    })
}

fn content_part_delta_event(item_id: &str, content_index: usize, delta: &str) -> Value {
    json!({
        "type": "thread.item.updated",
        "item_id": item_id,
        "update": {
            "type": "assistant_message.content_part.text_delta",
            "content_index": content_index,
            "delta": delta
        }
    })
}

fn content_part_done_event(
    item_id: &str,
    content_index: usize,
    text: &str,
    annotations: &[Value],
) -> Value {
    json!({
        "type": "thread.item.updated",
        "item_id": item_id,
        "update": {
            "type": "assistant_message.content_part.done",
            "content_index": content_index,
            "content": {"type": "output_text", "text": text, "annotations": annotations}
        }
    })
}

fn user_text(input: &Value) -> Option<String> {
    if input
        .get("attachments")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
    {
        return None;
    }
    let content = input.get("content")?.as_array()?;
    let text = content
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("input_text"))
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("");
    (!text.trim().is_empty()).then_some(text)
}

fn user_message(thread_id: &str, text: &str, route_id: &str) -> Value {
    json!({
        "type": "user_message",
        "id": format!("message_{}", Uuid::new_v4().simple()),
        "thread_id": thread_id,
        "created_at": Utc::now().to_rfc3339(),
        "content": [{"type": "input_text", "text": text}],
        "attachments": [],
        "quoted_text": null,
        "inference_options": {"model": route_id, "tool_choice": null}
    })
}

fn model_history(items: &[Value]) -> Vec<Value> {
    let mut history = Vec::new();
    history.extend(items.iter().filter_map(|item| {
        let role = match item.get("type")?.as_str()? {
            "user_message" => "user",
            "assistant_message" => "assistant",
            _ => return None,
        };
        let content = item
            .get("content")?
            .as_array()?
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<String>();
        Some(super::model::text_message(role, &content))
    }));
    history
}

fn thread_model_history(
    items: &[Value],
    agent: &ThreadAgent,
) -> Vec<Value> {
    let mut history = model_history(items);
    if let ThreadAgent::Annotation(context) = agent {
        super::annotation::augment_initial_input(&mut history, context);
    }
    history
}

async fn resolve_thread_agent(
    state: &ServerState,
    value: Option<&Value>,
) -> Result<ThreadAgent, String> {
    let Some(value) = value else {
        return Ok(ThreadAgent::Explanation);
    };
    if value.get("type").and_then(Value::as_str) != Some("annotation") {
        return Err("对话 Agent 类型无效。".into());
    }
    let launch = serde_json::from_value::<AnnotationLaunchContext>(
        value
            .get("context")
            .cloned()
            .ok_or_else(|| "Annotation 上下文无效。".to_string())?,
    )
    .map_err(|_| "Annotation 上下文无效。".to_string())?;

    match launch {
        AnnotationLaunchContext::Source {
            source_id,
            page_number,
            excerpt,
        } => {
            if page_number == 0 {
                return Err("PDF 页码无效。".into());
            }
            let workspace = state.app.state::<crate::source::Workspace>();
            let source_name = workspace.source_name(&source_id)?;
            let overview = workspace.overview(&source_id)?;
            let bridge = state.app.state::<crate::source::pdf::ParserBridge>();
            let document =
                crate::source::pdf::read_document(&bridge, &workspace, &source_id).await?;
            if page_number > document.page_count {
                return Err("PDF 页码超出范围。".into());
            }
            Ok(ThreadAgent::Annotation(AnnotationContext::source(
                source_id,
                source_name,
                page_number,
                overview,
                excerpt,
            )))
        }
        AnnotationLaunchContext::Markdown {
            source_id,
            source_range,
        } => {
            if !crate::source::valid_source_id(&source_id) {
                return Err("Markdown Source ID 无效。".into());
            }
            let workspace = state.app.state::<crate::source::Workspace>();
            let source_name = workspace.source_name(&source_id)?;
            let markdown = {
                let workspace = (*workspace).clone();
                let source_id = source_id.clone();
                tauri::async_runtime::spawn_blocking(move || workspace.read_markdown(&source_id))
                    .await
                    .map_err(|_| "无法读取 Markdown 文件。".to_string())??
            };
            let excerpt = crate::source::markdown::excerpt(&markdown, source_range)?;
            Ok(ThreadAgent::Annotation(AnnotationContext::markdown(
                source_id,
                source_name,
                source_range.start,
                source_range.end,
                excerpt,
            )))
        }
        AnnotationLaunchContext::Thread {
            parent_thread_id,
            excerpt,
        } => {
            if parent_thread_id.trim().is_empty() {
                return Err("批注来源 thread 无效。".into());
            }
            let transcript = {
                let threads = state
                    .threads
                    .lock()
                    .map_err(|_| "聊天状态暂不可用。".to_string())?;
                let parent = threads
                    .get(&parent_thread_id)
                    .ok_or_else(|| "批注来源 thread 已不存在。".to_string())?;
                thread_transcript(&parent.items)
            };
            Ok(ThreadAgent::Annotation(AnnotationContext::thread(
                transcript, excerpt,
            )))
        }
    }
}

fn thread_transcript(items: &[Value]) -> String {
    items
        .iter()
        .filter_map(|item| {
            let role = match item.get("type")?.as_str()? {
                "user_message" => "用户",
                "assistant_message" => "OpenRead",
                _ => return None,
            };
            let content = item
                .get("content")?
                .as_array()?
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>();
            (!content.is_empty()).then(|| format!("{role}：{content}"))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn thread_created(thread: &ThreadRecord) -> Value {
    json!({"type": "thread.created", "thread": thread_value(thread)})
}

fn thread_value(thread: &ThreadRecord) -> Value {
    json!({
        "id": thread.id,
        "created_at": thread.created_at,
        "title": thread.title.clone(),
        "status": {"type": "active"},
        "metadata": {},
        "items": page(thread.items.clone())
    })
}

fn thread_list(threads: &HashMap<String, ThreadRecord>) -> Vec<Value> {
    let mut threads = threads.values().collect::<Vec<_>>();
    threads.sort_by(|a, b| {
        match (
            DateTime::parse_from_rfc3339(&a.created_at),
            DateTime::parse_from_rfc3339(&b.created_at),
        ) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(_), Err(_)) => a.created_at.cmp(&b.created_at),
        }
        .then_with(|| a.id.cmp(&b.id))
    });
    threads
        .into_iter()
        .map(|thread| {
            json!({
                "id": thread.id,
                "created_at": thread.created_at,
                "title": thread.title,
                "status": {"type": "active"},
                "metadata": {}
            })
        })
        .collect()
}

fn page(items: Vec<Value>) -> Value {
    json!({"data": items, "after": null, "has_more": false})
}

fn output_text_part(text: &str, annotations: &[Value]) -> Value {
    json!({"type":"output_text","text":text,"annotations":annotations})
}

fn chatkit_citation(citation: Citation) -> Value {
    let source = match citation.target {
        CitationTarget::Source(source) => json!({
            "type":"entity",
            "id":format!("{}:{}",source.source_id,source.page_number),
            "title":source.source_name,
            "description":format!("PDF 第 {} 页",source.page_number),
            "label":"原文位置",
            "inline_label":format!("p.{}",source.page_number),
            "interactive":true,
            "data":{"sourceId":source.source_id,"pageNumber":source.page_number.to_string()}
        }),
        CitationTarget::Url { title, url } => json!({"type":"url","url":url,"title":title}),
    };
    json!({"type":"annotation","source":source,"index":citation.index})
}

fn assistant_item_parts(id: &str, thread_id: &str, created_at: &str, parts: &[Value]) -> Value {
    json!({
        "type": "assistant_message",
        "id": id,
        "thread_id": thread_id,
        "created_at": created_at,
        "content": parts
    })
}

#[cfg(test)]
fn assistant_item(
    id: &str,
    thread_id: &str,
    created_at: &str,
    text: &str,
    annotations: &[Value],
) -> Value {
    assistant_item_parts(
        id,
        thread_id,
        created_at,
        &[output_text_part(text, annotations)],
    )
}

fn save_item(state: &ServerState, thread_id: &str, item: Value) {
    if let Ok(mut threads) = state.threads.lock() {
        if let Some(thread) = threads.get_mut(thread_id) {
            if let Some(existing) = thread
                .items
                .iter_mut()
                .find(|existing| existing.get("id") == item.get("id"))
            {
                *existing = item;
            } else {
                thread.items.push(item);
            }
        }
    }
}

fn save_partial_assistant(
    state: &ServerState,
    thread_id: &str,
    id: &str,
    created_at: &str,
    completed_parts: &[Value],
    current_text: &str,
    annotations: &[Value],
    content_open: bool,
) {
    if let Some(item) = partial_assistant_item(
        id,
        thread_id,
        created_at,
        completed_parts,
        current_text,
        annotations,
        content_open,
    ) {
        save_item(state, thread_id, item);
    }
}

fn partial_assistant_item(
    id: &str,
    thread_id: &str,
    created_at: &str,
    completed_parts: &[Value],
    current_text: &str,
    annotations: &[Value],
    content_open: bool,
) -> Option<Value> {
    let mut parts = completed_parts.to_vec();
    if content_open || !annotations.is_empty() {
        parts.push(output_text_part(current_text, annotations));
    }
    (!parts.is_empty()).then(|| assistant_item_parts(id, thread_id, created_at, &parts))
}

fn drain_pending_completion_events(
    receiver: &mut mpsc::UnboundedReceiver<CompletionEvent>,
    parts: &mut Vec<Value>,
    current_text: &mut String,
    annotations: &mut Vec<Value>,
    content_index: &mut usize,
    content_open: &mut bool,
) {
    while let Ok(event) = receiver.try_recv() {
        match event {
            CompletionEvent::Delta(delta) => {
                current_text.push_str(&delta);
                *content_open = true;
            }
            CompletionEvent::Citation(citation) => annotations.push(chatkit_citation(citation)),
            CompletionEvent::SectionDone if *content_open || !annotations.is_empty() => {
                parts.push(output_text_part(current_text, annotations));
                current_text.clear();
                annotations.clear();
                *content_index += 1;
                *content_open = false;
            }
            _ => {}
        }
    }
}

fn thread_title(input: &str) -> String {
    let title = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().take(32).collect();
    if title.is_empty() {
        "新对话".into()
    } else {
        title
    }
}

fn has_prior_user_message(items: &[Value]) -> bool {
    items
        .iter()
        .any(|item| item.get("type").and_then(Value::as_str) == Some("user_message"))
}

fn create_action_offer(
    state: &ServerState,
    thread_id: &str,
    user_message_id: &str,
    model_id: &str,
    decision: oneshot::Sender<bool>,
    handoff: oneshot::Receiver<()>,
) -> Option<(String, String)> {
    let mut threads = state.threads.lock().ok()?;
    let thread = threads.get_mut(thread_id)?;
    if thread.latest_user_message_id.as_deref() != Some(user_message_id) {
        let _ = decision.send(false);
        return None;
    }
    let Some(text) = thread.latest_user_text.clone() else {
        let _ = decision.send(false);
        return None;
    };
    let offered_text = text.clone();
    let id = Uuid::new_v4().to_string();
    thread.pending_action = Some(PendingAction {
        id: id.clone(),
        user_message_id: user_message_id.to_string(),
        issued_at: Utc::now(),
        text,
        model_id: model_id.to_string(),
        decision,
        handoff,
    });
    thread.action_replay = None;
    Some((id, offered_text))
}

fn clear_action_offer(state: &ServerState, thread_id: &str, user_message_id: &str) {
    if let Ok(mut threads) = state.threads.lock() {
        if let Some(thread) = threads.get_mut(thread_id) {
            if thread
                .pending_action
                .as_ref()
                .is_some_and(|pending| pending.user_message_id == user_message_id)
            {
                thread.pending_action = None;
            }
        }
    }
}

fn pending_action_valid(
    pending: &PendingAction,
    offer_id: &str,
    latest_user_message_id: Option<&str>,
    now: DateTime<Utc>,
) -> bool {
    pending.id == offer_id
        && latest_user_message_id == Some(pending.user_message_id.as_str())
        && (ChronoDuration::zero()..=ChronoDuration::minutes(10))
            .contains(&now.signed_duration_since(pending.issued_at))
}

fn allowed_origin(origin: &str) -> bool {
    matches!(
        origin,
        "http://tauri.localhost" | "tauri://localhost" | "http://127.0.0.1:1420"
    )
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(candidate) = value.strip_prefix("Bearer ") else {
        return false;
    };
    let expected = token.as_bytes();
    let candidate = candidate.as_bytes();
    expected.len() == candidate.len()
        && expected
            .iter()
            .zip(candidate)
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn chatkit_error(status: StatusCode, message: &str, origin: &str) -> Response {
    response_json(
        status,
        &json!({"error": {"message": message}}),
        Some(origin),
    )
}

fn response_json(status: StatusCode, value: &Value, origin: Option<&str>) -> Response {
    let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    response(status, "application/json", &body, origin)
}

fn response(status: StatusCode, content_type: &str, body: &str, origin: Option<&str>) -> Response {
    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body.to_string()))
        .unwrap();
    if let Some(origin) = origin {
        cors_headers(response.headers_mut(), origin);
    }
    response
}

fn cors_headers(headers: &mut HeaderMap, origin: &str) {
    if let Ok(value) = origin.parse() {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
    }
    headers.insert(header::VARY, "Origin".parse().unwrap());
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        "false".parse().unwrap(),
    );
}

fn preflight_response(origin: &str) -> Response {
    let mut response = response(StatusCode::NO_CONTENT, "text/plain", "", Some(origin));
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        "POST, OPTIONS".parse().unwrap(),
    );
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "authorization, content-type, chatkit-frame-instance-id, x-openread-reasoning-effort"
            .parse()
            .unwrap(),
    );
    response
        .headers_mut()
        .insert(header::ACCESS_CONTROL_MAX_AGE, "60".parse().unwrap());
    response
}

#[cfg(test)]
#[path = "../../../tests/chatkit.rs"]
mod tests;
