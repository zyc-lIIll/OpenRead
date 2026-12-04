pub mod annotation;
mod chatkit;
pub(crate) mod citation;
pub mod explanation;
pub mod initial;
pub mod model;
pub mod tool;

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

use crate::{
    ai_verification::chatgpt::{self, ChatGptService},
    providers,
};

#[derive(Clone)]
pub struct AgentState {
    address: SocketAddr,
    token: String,
    routes: Arc<Mutex<RouteRegistry>>,
    catalog_refresh_lock: Arc<tokio::sync::Mutex<()>>,
    initializations:
        Arc<Mutex<HashMap<String, (uuid::Uuid, tokio::sync::watch::Sender<bool>)>>>,
    threads: chatkit::ThreadStore,
    client: Client,
    chatgpt_client: Client,
}

#[derive(Default)]
struct RouteRegistry {
    chatgpt_generation: u64,
    api: ModelCatalog,
    chatgpt: ModelCatalog,
}

impl RouteRegistry {
    fn begin_chatgpt_refresh(&mut self) -> u64 {
        self.chatgpt_generation = self.chatgpt_generation.wrapping_add(1);
        self.chatgpt_generation
    }

    fn is_chatgpt_refresh_current(&self, generation: u64) -> bool {
        self.chatgpt_generation == generation
    }

    fn accepts_chatgpt_snapshot(&self, generation: u64, registration_id: Option<&str>) -> bool {
        self.chatgpt_generation == generation
            || self.chatgpt.registration_id.as_deref() == registration_id
    }

    fn publish_chatgpt(
        &mut self,
        generation: u64,
        registration_id: &str,
        entries: Vec<CatalogEntry>,
    ) -> bool {
        if self.chatgpt_generation != generation
            || self.chatgpt.registration_id.as_deref() != Some(registration_id)
        {
            return false;
        }
        self.chatgpt.replace(entries);
        self.begin_chatgpt_refresh();
        true
    }

    fn load_chatgpt_cache(
        &mut self,
        registration_id: Option<String>,
        entries: Vec<CatalogEntry>,
    ) -> Vec<ChatModel> {
        if self.chatgpt.registration_id != registration_id {
            self.begin_chatgpt_refresh();
            self.chatgpt.registration_id = registration_id;
        }
        self.chatgpt.replace(entries);
        self.chatgpt.models.clone()
    }

    fn replace_api(&mut self, entries: Vec<CatalogEntry>) -> Vec<ChatModel> {
        self.api.replace(entries);
        self.api.models.clone()
    }

    fn models(&self, source: ModelSource) -> Vec<ChatModel> {
        match source {
            ModelSource::Api => self.api.models.clone(),
            ModelSource::Chatgpt => self.chatgpt.models.clone(),
        }
    }

    fn route(&self, id: &str) -> Option<ModelRoute> {
        self.api
            .routes
            .get(id)
            .or_else(|| self.chatgpt.routes.get(id))
            .cloned()
    }
}

#[derive(Default)]
struct ModelCatalog {
    models: Vec<ChatModel>,
    routes: HashMap<String, ModelRoute>,
    registration_id: Option<String>,
}

impl ModelCatalog {
    fn replace(&mut self, entries: Vec<CatalogEntry>) {
        let existing = self
            .models
            .iter()
            .filter_map(|model| {
                self.routes.get(&model.id).map(|route| {
                    (
                        model.preference_key.clone(),
                        (model.id.clone(), route.clone()),
                    )
                })
            })
            .collect::<HashMap<_, _>>();
        let mut models = Vec::with_capacity(entries.len());
        let mut routes = HashMap::with_capacity(entries.len());
        for entry in entries {
            let id = existing
                .get(entry.preference_key.as_str())
                .filter(|(_, route)| route == &entry.route)
                .map(|(id, _)| id.clone())
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            models.push(ChatModel {
                id: id.clone(),
                label: entry.label,
                preference_key: entry.preference_key,
            });
            routes.insert(id, entry.route);
        }
        self.models = models;
        self.routes = routes;
    }
}

struct CatalogEntry {
    preference_key: String,
    label: String,
    route: ModelRoute,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum ModelSource {
    Api,
    Chatgpt,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum ModelRoute {
    Api {
        provider_id: String,
        model_id: String,
    },
    Chatgpt {
        model_id: String,
        registration_id: String,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatModel {
    id: String,
    label: String,
    preference_key: String,
}

#[derive(Serialize)]
pub struct ChatKitConnection {
    url: String,
    token: String,
}

#[derive(Clone)]
pub(crate) enum ThreadAgent {
    Explanation,
    Annotation(annotation::Context),
}

#[derive(Debug)]
pub(crate) enum CompletionEvent {
    Status {
        reply_id: String,
        status: AssistantStatus,
    },
    Activity {
        reply_id: String,
        segment_id: u32,
        kind: String,
        text: String,
    },
    Delta(String),
    Citation(citation::Citation),
    SectionDone,
    ExplanationOffer {
        reply_id: String,
        decision: tokio::sync::oneshot::Sender<bool>,
    },
    ExplanationOfferDismissed {
        reply_id: String,
    },
    ExplanationHandoff,
    Complete,
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssistantStatus {
    Thinking,
    Reconnecting { attempt: u32 },
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReasoningEffort {
    Auto,
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    pub(crate) fn api_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
        }
    }
}

pub fn initialize(app: AppHandle) -> Result<AgentState, String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|_| "无法启动本机聊天服务。".to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "无法启动本机聊天服务。".to_string())?;
    let address = listener
        .local_addr()
        .map_err(|_| "无法启动本机聊天服务。".to_string())?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let mut routes = RouteRegistry::default();
    if let Ok(entries) = api_catalog(&app) {
        routes.replace_api(entries);
    }
    if let Ok(Some((registration_id, models))) =
        chatgpt::cached_model_catalog(app.state::<ChatGptService>().inner())
    {
        routes.load_chatgpt_cache(
            Some(registration_id.clone()),
            chatgpt_catalog(&registration_id, models),
        );
    }
    let threads = chatkit::ThreadStore::default();
    let state = AgentState {
        address,
        token,
        routes: Arc::new(Mutex::new(routes)),
        catalog_refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
        initializations: Arc::default(),
        threads: threads.clone(),
        client: Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| "无法配置本机聊天服务。".to_string())?,
        chatgpt_client: Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(300))
            .timeout(Duration::from_secs(600))
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "无法配置 ChatGPT 网络客户端。".to_string())?,
    };
    chatkit::start(listener, app, state.clone(), threads);
    Ok(state)
}

pub(crate) fn restore_acr_threads(
    app: &AppHandle,
    state: &AgentState,
    archive: &crate::acr::ArchiveBootstrap,
) -> Result<(), String> {
    chatkit::restore_archive_threads(app, state, archive)
}

#[tauri::command]
pub fn get_chatkit_connection(state: State<'_, AgentState>) -> ChatKitConnection {
    ChatKitConnection {
        url: format!("http://{}/chatkit", state.address),
        token: state.token.clone(),
    }
}

#[tauri::command]
pub async fn list_chat_models(
    app: AppHandle,
    state: State<'_, AgentState>,
    source: String,
) -> Result<Vec<ChatModel>, String> {
    let source: ModelSource =
        serde_json::from_value(Value::String(source)).map_err(|_| "模型来源无效。".to_string())?;
    if source == ModelSource::Api {
        let entries = api_catalog(&app)?;
        return state
            .routes
            .lock()
            .map_err(|_| "模型列表暂不可用。".to_string())
            .map(|mut routes| routes.replace_api(entries));
    }
    let generation = state
        .routes
        .lock()
        .map_err(|_| "模型列表暂不可用。".to_string())?
        .chatgpt_generation;
    let service = app.state::<ChatGptService>().inner().clone();
    let catalog =
        tauri::async_runtime::spawn_blocking(move || chatgpt::cached_model_catalog(&service))
            .await
            .map_err(|_| "无法读取 ChatGPT 模型缓存。".to_string())??;
    let (registration_id, entries) = catalog
        .map(|(registration_id, models)| {
            (
                Some(registration_id.clone()),
                chatgpt_catalog(&registration_id, models),
            )
        })
        .unwrap_or_else(|| (None, Vec::new()));
    let mut routes = state
        .routes
        .lock()
        .map_err(|_| "模型列表暂不可用。".to_string())?;
    if routes.is_chatgpt_refresh_current(generation) {
        routes.load_chatgpt_cache(registration_id, entries);
    }
    Ok(routes.models(source))
}

fn api_catalog(app: &AppHandle) -> Result<Vec<CatalogEntry>, String> {
    let providers = app.state::<providers::Store>().agent_providers()?;
    let mut catalog = Vec::new();
    for provider in providers {
        for model_id in provider.models {
            catalog.push(CatalogEntry {
                label: format!("{} · {}", provider.name, model_id),
                preference_key: format!("api:{}:{}", provider.id, model_id),
                route: ModelRoute::Api {
                    provider_id: provider.id.clone(),
                    model_id,
                },
            });
        }
    }
    Ok(catalog)
}

#[tauri::command]
pub async fn refresh_chatgpt_model_catalog(
    app: AppHandle,
    state: State<'_, AgentState>,
) -> Result<(), String> {
    let _refresh = state.catalog_refresh_lock.lock().await;
    let generation_snapshot = state
        .routes
        .lock()
        .map_err(|_| "模型列表暂不可用。".to_string())?
        .chatgpt_generation;
    let service = app.state::<ChatGptService>().inner().clone();
    let active_catalog = tauri::async_runtime::spawn_blocking({
        let service = service.clone();
        move || chatgpt::cached_model_catalog(&service)
    })
    .await
    .map_err(|_| "无法读取 ChatGPT 模型缓存。".to_string())??;
    let Some((cached_registration_id, cached_models)) = active_catalog else {
        let mut routes = state
            .routes
            .lock()
            .map_err(|_| "模型列表暂不可用。".to_string())?;
        if !routes.accepts_chatgpt_snapshot(generation_snapshot, None) {
            return Ok(());
        }
        routes.load_chatgpt_cache(None, Vec::new());
        return Ok(());
    };
    let service_for_token = service.clone();
    let token = tauri::async_runtime::spawn_blocking(move || {
        chatgpt::model_access_token(&service_for_token)
    })
    .await
    .map_err(|_| "无法读取 ChatGPT 授权。".to_string())??;
    let Some((registration_id, access_token)) = token else {
        let mut routes = state
            .routes
            .lock()
            .map_err(|_| "模型列表暂不可用。".to_string())?;
        if !routes.accepts_chatgpt_snapshot(generation_snapshot, Some(&cached_registration_id)) {
            return Ok(());
        }
        routes.load_chatgpt_cache(None, Vec::new());
        return Ok(());
    };
    if registration_id != cached_registration_id {
        return Ok(());
    }

    let generation = {
        let mut routes = state
            .routes
            .lock()
            .map_err(|_| "模型列表暂不可用。".to_string())?;
        if !routes.accepts_chatgpt_snapshot(generation_snapshot, Some(&cached_registration_id)) {
            return Ok(());
        }
        routes.load_chatgpt_cache(
            Some(cached_registration_id.clone()),
            chatgpt_catalog(&cached_registration_id, cached_models),
        );
        routes.begin_chatgpt_refresh()
    };

    let catalog = fetch_chatgpt_catalog(&state.chatgpt_client, &access_token).await?;
    if !state
        .routes
        .lock()
        .map_err(|_| "模型列表暂不可用。".to_string())?
        .is_chatgpt_refresh_current(generation)
    {
        return Ok(());
    }
    let service_for_store = service.clone();
    let expected_id = registration_id.clone();
    let expected_token = access_token.clone();
    let catalog_for_store = catalog.clone();
    let persisted = tauri::async_runtime::spawn_blocking(move || {
        chatgpt::store_model_catalog(
            &service_for_store,
            &expected_id,
            &expected_token,
            catalog_for_store,
        )
    })
    .await
    .map_err(|_| "无法保存 ChatGPT 模型缓存。".to_string())??;
    if !persisted {
        return Ok(());
    }
    let entries = chatgpt_catalog(&registration_id, catalog);
    let _ = publish_chatgpt_catalog(&state, generation, &registration_id, entries)?;
    Ok(())
}

fn publish_chatgpt_catalog(
    state: &AgentState,
    generation: u64,
    registration_id: &str,
    entries: Vec<CatalogEntry>,
) -> Result<bool, String> {
    let published = state
        .routes
        .lock()
        .map_err(|_| "模型列表暂不可用。".to_string())?
        .publish_chatgpt(generation, registration_id, entries);
    Ok(published)
}

fn chatgpt_catalog(
    registration_id: &str,
    models: Vec<chatgpt::CachedChatModel>,
) -> Vec<CatalogEntry> {
    models
        .into_iter()
        .map(|model| CatalogEntry {
            preference_key: format!("chatgpt:{}", model.slug),
            label: format!("ChatGPT · {}", model.display_name),
            route: ModelRoute::Chatgpt {
                model_id: model.slug,
                registration_id: registration_id.to_string(),
            },
        })
        .collect()
}

fn parse_chatgpt_catalog(bytes: &[u8]) -> Result<Vec<chatgpt::CachedChatModel>, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| "ChatGPT 返回了无效的模型列表。".to_string())?;
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| "ChatGPT 返回了无效的模型列表。".to_string())?;
    let mut catalog = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in models {
        if item.get("visibility").and_then(Value::as_str) != Some("list") {
            continue;
        }
        let (Some(slug), Some(display_name)) = (
            item.get("slug").and_then(Value::as_str),
            item.get("display_name").and_then(Value::as_str),
        ) else {
            return Err("ChatGPT 返回了无效的模型列表。".into());
        };
        if slug.trim().is_empty() || display_name.trim().is_empty() {
            return Err("ChatGPT 返回了无效的模型列表。".into());
        }
        if seen.insert(slug.to_string()) {
            catalog.push(chatgpt::CachedChatModel {
                slug: slug.to_string(),
                display_name: display_name.to_string(),
            });
        }
    }
    Ok(catalog)
}

async fn fetch_chatgpt_catalog(
    client: &Client,
    access_token: &str,
) -> Result<Vec<chatgpt::CachedChatModel>, String> {
    for attempt in 0..=1 {
        let response = client
            .get("https://api.openai.com/v1/models")
            .timeout(Duration::from_secs(15))
            .bearer_auth(access_token)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) if attempt == 0 && (error.is_connect() || error.is_timeout()) => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            Err(_) => return Err("无法读取 ChatGPT 可用模型，请检查网络后重试。".into()),
        };
        if !response.status().is_success() {
            if attempt == 0 && matches!(response.status().as_u16(), 408 | 502 | 503 | 504) {
                if let Some(delay) = retry_after(&response) {
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err("无法读取 ChatGPT 可用模型，请检查登录或额度授权。".into());
            }
            return Err("无法读取 ChatGPT 可用模型，请检查登录或额度授权。".into());
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) if attempt == 0 && (error.is_connect() || error.is_timeout()) => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            Err(_) => return Err("ChatGPT 返回了无效的模型列表。".into()),
        };
        return parse_chatgpt_catalog(&bytes);
    }
    Err("无法读取 ChatGPT 可用模型，请检查网络后重试。".into())
}

fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let Some(value) = response.headers().get(reqwest::header::RETRY_AFTER) else {
        return Some(Duration::from_millis(500));
    };
    value
        .to_str()
        .ok()
        .and_then(|value| retry_delay(Some(value)))
}

fn retry_delay(retry_after: Option<&str>) -> Option<Duration> {
    match retry_after {
        None => Some(Duration::from_millis(500)),
        Some(value) => value
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds <= 2)
            .map(Duration::from_secs),
    }
}

impl AgentState {
    pub(crate) fn route(&self, route_id: &str) -> Result<ModelRoute, String> {
        self.routes
            .lock()
            .map_err(|_| "模型列表暂不可用。".to_string())?
            .route(route_id)
            .ok_or_else(|| "所选模型已不可用，请重新选择模型。".into())
    }
}

pub(crate) async fn stream_completion(
    app: AppHandle,
    state: AgentState,
    route_id: String,
    messages: Vec<Value>,
    reasoning_effort: ReasoningEffort,
    thread_agent: ThreadAgent,
    work_type_state: Arc<Mutex<explanation::WorkTypeState>>,
    user_message_id: String,
    is_follow_up: bool,
    reply_id: String,
    sender: tokio::sync::mpsc::UnboundedSender<CompletionEvent>,
) {
    if let ThreadAgent::Annotation(context) = thread_agent {
        if let Err(error) = annotation::stream(
            app,
            state,
            route_id,
            messages,
            reasoning_effort,
            context,
            reply_id,
            sender.clone(),
        )
        .await
        {
            let _ = sender.send(CompletionEvent::Error(error));
        }
        return;
    }
    match explanation::stream(
        app,
        state,
        route_id,
        messages,
        reasoning_effort,
        work_type_state,
        user_message_id,
        is_follow_up,
        reply_id,
        sender.clone(),
    )
    .await
    {
        Ok(()) => (),
        Err(error) => {
            let _ = sender.send(CompletionEvent::Error(error));
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/agent_stream.rs"]
mod tests;
