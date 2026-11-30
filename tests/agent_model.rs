use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    body::Body,
    extract::State,
    http::{header, StatusCode},
    response::IntoResponse,
    routing::post,
    Router,
};
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

use super::{
    chatgpt, collect_response_output, decode_frame, error_rejects_images, frame_end, other,
    Adapter, Context, Event, ModelToolCall, Request, ResponseContext, ToolChoice, Turn,
};
use crate::agent::{model, ReasoningEffort};

#[test]
fn normalizes_chat_completions_text_and_tool_deltas() {
    let frame = br#"data: {"choices":[{"delta":{"content":"Hi","tool_calls":[{"index":0,"id":"call-1","function":{"name":"read_source","arguments":"{\"page\":"}}]}}]}"#;
    let events = decode_frame(Adapter::Other, frame).unwrap();
    assert_eq!(
        events,
        vec![
            Event::Text("Hi".into()),
            Event::ToolCallDelta {
                index: 0,
                id: Some("call-1".into()),
                name: Some("read_source".into()),
                arguments: Some("{\"page\":".into())
            },
        ]
    );
}

#[test]
fn normalizes_responses_completion_and_finds_frame_boundaries() {
    let frame = br#"event: response.completed
data: {"type":"response.completed","response":{"output":[{"type":"reasoning"}]}}"#;
    assert!(
        matches!(decode_frame(Adapter::Chatgpt, frame).unwrap().as_slice(), [Event::Completed(Some(items))] if items[0]["type"] == "reasoning")
    );
    assert_eq!(frame_end(b"data: x\r\n\r\nrest"), Some((7, 4)));
}

#[test]
fn normalizes_output_length_as_a_continuable_turn() {
    let chat = br#"data: {"choices":[{"delta":{"content":"More"},"finish_reason":"length"}]}"#;
    assert_eq!(
        decode_frame(Adapter::Other, chat).unwrap(),
        vec![Event::Text("More".into()), Event::Truncated(None)]
    );

    let responses = br#"event: response.incomplete
data: {"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message"}]}}"#;
    assert!(matches!(
        decode_frame(Adapter::Chatgpt, responses).unwrap().as_slice(),
        [Event::Truncated(Some(items))] if items[0]["type"] == "message"
    ));

    let filtered = br#"data: {"choices":[{"finish_reason":"content_filter"}]}"#;
    assert!(decode_frame(Adapter::Other, filtered).is_err());
}

#[test]
fn chatgpt_normalizes_tool_calls_citations_and_opaque_context() {
    let response = json!({"output":[
        {"type":"reasoning","encrypted_content":"opaque"},
        {"type":"message","content":[{"type":"output_text","text":"Reference" ,"annotations":[
            {"type":"url_citation","title":"Source","url":"https://example.com","end_index":9},
            {"type":"url_citation","title":"Local","url":"file:///tmp/no","end_index":9}
        ]}]},
        {"type":"function_call","id":"fc_item_1","call_id":"call_1","namespace":"openread","name":"read_source","arguments":"{}"}
    ]});
    let output = response["output"].as_array().unwrap();
    assert_eq!(
        chatgpt::tool_calls(output).unwrap(),
        vec![ModelToolCall {
            id: "call_1".into(),
            name: "read_source".into(),
            arguments: "{}".into()
        }]
    );
    assert_eq!(
        chatgpt::citations(output),
        vec![model::WebCitation {
            title: "Source".into(),
            url: "https://example.com/".into(),
            index: 9
        }]
    );
}

#[test]
fn chatgpt_rejects_function_calls_without_complete_arguments() {
    let output = json!([{
        "type":"function_call",
        "call_id":"call_1",
        "name":"organize_output"
    }]);
    assert!(chatgpt::tool_calls(output.as_array().unwrap()).is_err());
}

#[test]
fn chatgpt_send_errors_are_classified_without_transport_details() {
    assert_eq!(
        chatgpt::send_error_message(true, false),
        "连接 ChatGPT 超时，请检查网络后重试。"
    );
    assert_eq!(
        chatgpt::send_error_message(false, true),
        "无法连接 ChatGPT，请检查网络或代理设置。"
    );
    assert_eq!(
        chatgpt::send_error_message(false, false),
        "ChatGPT 请求发送失败，请重试。"
    );
}

#[test]
fn failed_error_body_diagnostics_keep_current_and_original_request_ids() {
    assert_eq!(
        super::with_request_ids(
            "模型服务返回了无效错误信息。".into(),
            Some("response-123"),
            Some("original-456"),
        ),
        "模型服务返回了无效错误信息。（请求编号：response-123；原始请求编号：original-456）"
    );
}

#[test]
fn adapters_convert_the_same_unified_messages_and_tools() {
    let call = ModelToolCall {
        id: "call-1".into(),
        name: "read_source".into(),
        arguments: "{}".into(),
    };
    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![
            model::text_message("user", "Explain"),
            model::text_message("assistant", "Reading"),
            model::function_call(&call),
            model::function_call_output("call-1", "page text"),
        ],
        vec![
            json!({"type":"function","name":"read_source","description":"Read PDF","parameters":{"type":"object","properties":{}}}),
            model::web_search_tool(),
        ],
        ToolChoice::Auto,
        ReasoningEffort::Medium,
        Context::default(),
    );

    let responses = chatgpt::request_body("chatgpt-model", &request, true);
    assert_eq!(responses["store"], false);
    assert_eq!(responses["input"][2]["type"], "function_call");
    assert_eq!(responses["input"][3]["type"], "function_call_output");
    assert_eq!(responses["tools"][0]["type"], "namespace");
    assert_eq!(responses["tools"][0]["tools"][0]["name"], "read_source");
    assert_eq!(responses["tools"][1]["type"], "web_search");
    assert_eq!(responses["reasoning"]["effort"], "medium");

    let chat = other::request_body("api-model", &request).unwrap();
    assert_eq!(
        chat["messages"][2]["tool_calls"][0]["function"]["name"],
        "read_source"
    );
    assert_eq!(chat["messages"][3]["role"], "tool");
    assert_eq!(chat["tools"][0]["function"]["name"], "read_source");
    assert!(chat["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("没有可用的联网搜索实现"));
    assert!(chat["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["type"] != "web_search"));
    assert!(chat.get("reasoning_effort").is_none());
}

#[test]
fn responses_context_is_inserted_without_leaking_into_unified_input() {
    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![
            model::text_message("user", "Explain"),
            model::text_message("assistant", "Reading"),
            json!({"type":"function_call","call_id":"call-1","name":"read_source","arguments":"{}"}),
            model::function_call_output("call-1", "page text"),
        ],
        vec![],
        ToolChoice::None,
        ReasoningEffort::Auto,
        Context(vec![ResponseContext {
            input_index: 1,
            output: vec![
                json!({"type":"reasoning","encrypted_content":"opaque"}),
                json!({"type":"message","content":[{"type":"output_text","text":"Reading"}]}),
                json!({"type":"function_call","call_id":"call-1","name":"read_source","arguments":"{}"}),
            ],
        }]),
    );
    let body = chatgpt::request_body("model", &request, false);
    assert_eq!(body["input"].as_array().unwrap().len(), 5);
    assert_eq!(body["input"][1]["type"], "reasoning");
    assert_eq!(body["input"][2]["type"], "message");
    assert_eq!(body["input"][3]["type"], "function_call");
    assert_eq!(body["input"][4]["type"], "function_call_output");
    assert_eq!(request.input[1]["role"], "assistant");
    assert_eq!(request.input[2]["type"], "function_call");
}

#[test]
fn transient_input_hints_do_not_shift_responses_context_boundaries() {
    let initial = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![
            model::text_message("user", "Question"),
            model::text_message("user", "One-round tool hint"),
        ],
        vec![],
        ToolChoice::Required,
        ReasoningEffort::Auto,
        Context::default(),
    );
    let mut initial = initial;
    initial.context_input_len = 1;
    let mut turn = Turn::default();
    collect_response_output(
        Adapter::Chatgpt,
        Some(json!([
            {"type":"reasoning","encrypted_content":"opaque"},
            {"type":"message","content":[{"type":"output_text","text":"Reading"}]},
            {"type":"function_call","call_id":"call-1","name":"read_source","arguments":"{}"}
        ])),
        &initial,
        &mut turn,
    )
    .unwrap();
    assert_eq!(turn.context.0[0].input_index, 1);

    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![
            model::text_message("user", "Question"),
            model::text_message("assistant", "Reading"),
            json!({"type":"function_call","call_id":"call-1","name":"read_source","arguments":"{}"}),
            model::function_call_output("call-1", "page text"),
            model::text_message("user", "Next one-round tool hint"),
        ],
        vec![],
        ToolChoice::Required,
        ReasoningEffort::Auto,
        turn.context,
    );
    let body = chatgpt::request_body("model", &request, false);
    assert_eq!(body["input"].as_array().unwrap().len(), 6);
    assert_eq!(body["input"][1]["type"], "reasoning");
    assert_eq!(body["input"][2]["type"], "message");
    assert_eq!(body["input"][3]["type"], "function_call");
    assert_eq!(body["input"][4]["type"], "function_call_output");
    assert_eq!(
        body["input"][5]["content"][0]["text"],
        "Next one-round tool hint"
    );
}

#[test]
fn other_adapter_rejects_required_unavailable_search_and_maps_images() {
    let only_search = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![],
        vec![model::web_search_tool()],
        ToolChoice::Required,
        ReasoningEffort::Auto,
        Context::default(),
    );
    assert!(other::request_body("model", &only_search).is_err());

    let image = super::super::tool::source::pdf::PageImage {
        page_number: 2,
        data_url: "data:image/png;base64,AA==".into(),
    };
    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![model::user_message("Read", &[image])],
        vec![],
        ToolChoice::None,
        ReasoningEffort::Auto,
        Context::default(),
    );
    assert_eq!(
        other::request_body("model", &request).unwrap()["messages"][1]["content"][2]["image_url"]
            ["url"],
        "data:image/png;base64,AA=="
    );
}

#[test]
fn image_error_detection_does_not_treat_missing_models_as_vision_failures() {
    assert!(error_rejects_images(
        r#"{"error":{"message":"model does not support image inputs"}}"#
    ));
    assert!(error_rejects_images("Request entity too large"));
    assert!(!error_rejects_images(
        r#"{"error":{"message":"model was not found"}}"#
    ));
    assert!(!error_rejects_images(
        r#"{"error":{"code":"model_not_found","message":"vision model was not found"}}"#
    ));
}

#[test]
fn shared_tool_schemas_use_provider_neutral_function_definitions() {
    let tools = crate::agent::tool::shared_registry().schemas();
    assert_eq!(tools.len(), 5);
    assert!(tools.iter().all(|tool| tool["type"] == "function"));
    let request = Request::new(
        super::test_route(),
        String::new(),
        vec![],
        tools,
        ToolChoice::Auto,
        ReasoningEffort::Auto,
        Context::default(),
    );
    let body = other::request_body("model", &request).unwrap();
    assert!(body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["function"].get("type").is_none()));
}

#[test]
fn resolved_route_survives_model_catalog_refresh() {
    let mut registry = crate::agent::RouteRegistry::default();
    registry.replace_api(vec![crate::agent::CatalogEntry {
        preference_key: "api:provider:model".into(),
        label: "Provider · model".into(),
        route: crate::agent::ModelRoute::Api {
            provider_id: "provider".into(),
            model_id: "model".into(),
        },
    }]);
    let model_id = registry.api.models[0].id.clone();
    let route = super::Route(registry.api.routes.get(&model_id).unwrap().clone());

    registry.replace_api(vec![crate::agent::CatalogEntry {
        preference_key: "api:provider:model".into(),
        label: "Provider · model renamed".into(),
        route: crate::agent::ModelRoute::Api {
            provider_id: "provider".into(),
            model_id: "model".into(),
        },
    }]);

    assert_eq!(registry.api.models[0].id, model_id);
    assert_eq!(route.adapter(), Adapter::Other);
}

#[test]
fn only_image_requests_with_relevant_client_errors_read_error_bodies() {
    assert!(super::should_read_image_error_body(400, true));
    assert!(super::should_read_image_error_body(415, true));
    assert!(super::should_read_image_error_body(422, true));
    assert!(!super::should_read_image_error_body(413, true));
    assert!(!super::should_read_image_error_body(401, true));
    assert!(!super::should_read_image_error_body(429, true));
    assert!(!super::should_read_image_error_body(400, false));
}

#[test]
fn chatgpt_search_fallback_adds_an_unavailable_instruction() {
    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![],
        vec![model::web_search_tool()],
        ToolChoice::Auto,
        ReasoningEffort::Auto,
        Context::default(),
    );
    let body = chatgpt::request_body("model", &request, false);
    assert!(body["instructions"]
        .as_str()
        .unwrap()
        .contains("本轮未执行搜索"));
    assert!(body.get("tools").is_none());
}

#[test]
fn input_types_match_the_internal_request_contract() {
    let value: Value = model::function_call_output("call-2", "done");
    assert_eq!(value["type"], "function_call_output");
    assert_eq!(value["call_id"], "call-2");
    assert_eq!(value["output"], "done");
}

#[test]
fn chatgpt_search_rejection_must_name_the_current_web_search_parameter() {
    let function = json!({
        "type":"function",
        "name":"read_source",
        "description":"read",
        "parameters":{"type":"object","properties":{}}
    });
    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![],
        vec![function, model::web_search_tool()],
        ToolChoice::Auto,
        ReasoningEffort::Auto,
        Context::default(),
    );
    assert!(chatgpt::error_rejects_search(
        r#"{"error":{"param":"tools[1].type","code":"unsupported_value"}}"#,
        &request
    ));
    assert!(!chatgpt::error_rejects_search(
        r#"{"error":{"param":"tools[0].type","code":"unsupported_value"}}"#,
        &request
    ));
    assert!(!chatgpt::error_rejects_search(
        r#"{"error":{"param":"tools[1].description","code":"invalid_value"}}"#,
        &request
    ));
    assert!(!chatgpt::error_rejects_search(
        r#"{"error":{"param":"model","code":"unsupported_value"}}"#,
        &request
    ));
}

#[tokio::test]
async fn retries_more_than_three_real_connection_failures_then_recovers() {
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);

    let (start_server, server_started) = oneshot::channel();
    let request_count = Arc::new(AtomicUsize::new(0));
    let server_request_count = request_count.clone();
    let server = tokio::spawn(async move {
        let listener = server_started.await.unwrap();
        let app = Router::new()
            .route("/", post(count_ok))
            .with_state(server_request_count);
        axum::serve(listener, app).await.unwrap();
    });

    let client = retry_test_client(Duration::from_secs(1));
    let url = format!("http://{address}/");
    let mut retries = Vec::new();
    let mut start_server = Some(start_server);
    let response = super::retry_on_connect(
        super::ConnectRetryPolicy::Unlimited,
        || {
            let client = client.clone();
            let url = url.clone();
            async move { client.post(url).send().await }
        },
        reqwest::Error::is_connect,
        |retry| {
            retries.push(retry);
            if retry == 4 {
                let listener = std::net::TcpListener::bind(address).unwrap();
                listener.set_nonblocking(true).unwrap();
                let listener = TcpListener::from_std(listener).unwrap();
                start_server.take().unwrap().send(listener).unwrap();
            }
        },
    )
    .await
    .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(retries, [1, 2, 3, 4]);
    assert_eq!(request_count.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn bounded_initial_policy_makes_only_one_retry() {
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    let client = retry_test_client(Duration::from_secs(1));
    let url = format!("http://{address}/");
    let attempts = Arc::new(AtomicUsize::new(0));
    let retries = Arc::new(AtomicUsize::new(0));
    let result = super::retry_on_connect(
        super::ConnectRetryPolicy::Once,
        || {
            let client = client.clone();
            let url = url.clone();
            let attempts = attempts.clone();
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                client.post(url).send().await
            }
        },
        reqwest::Error::is_connect,
        |retry| {
            retries.store(retry as usize, Ordering::SeqCst);
        },
    )
    .await;

    assert!(result.unwrap_err().is_connect());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancellation_during_backoff_prevents_a_second_connection_attempt() {
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    let client = retry_test_client(Duration::from_secs(1));
    let url = format!("http://{address}/");
    let attempts = Arc::new(AtomicUsize::new(0));
    let (failed_connect_tx, failed_connect_rx) = oneshot::channel();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let attempts_for_assert = attempts.clone();
    let task = tokio::spawn(async move {
        let attempts_for_send = attempts.clone();
        let retry = super::retry_on_connect(
            super::ConnectRetryPolicy::Unlimited,
            || {
                let client = client.clone();
                let url = url.clone();
                let attempts = attempts_for_send.clone();
                async move {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    client.post(url).send().await
                }
            },
            {
                let mut failed_connect_tx = Some(failed_connect_tx);
                move |error: &reqwest::Error| {
                    let is_connect = error.is_connect();
                    if is_connect {
                        if let Some(sender) = failed_connect_tx.take() {
                            let _ = sender.send(());
                        }
                    }
                    is_connect
                }
            },
            |_| {},
        );
        tokio::select! {
            biased;
            _ = cancel_rx => false,
            result = retry => result.is_ok(),
        }
    });
    failed_connect_rx.await.unwrap();
    cancel_tx.send(()).unwrap();
    assert!(!timeout(Duration::from_millis(200), task)
        .await
        .unwrap()
        .unwrap());
    // The connection refused before the first 500 ms backoff elapsed.
    assert_eq!(attempts_for_assert.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn waiting_for_response_headers_times_out_without_retry() {
    let request_count = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/", post(slow_headers))
        .with_state(request_count.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = retry_test_client(Duration::from_millis(25));
    let url = format!("http://{address}/");
    let result = timeout(
        Duration::from_millis(150),
        super::retry_on_connect(
            super::ConnectRetryPolicy::Once,
            || {
                let client = client.clone();
                let url = url.clone();
                async move { client.post(url).send().await }
            },
            reqwest::Error::is_connect,
            |_| {},
        ),
    )
    .await
    .expect("read timeout must apply while waiting for response headers");

    assert!(result.unwrap_err().is_timeout());
    assert_eq!(request_count.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn streamed_disconnect_keeps_partial_text_and_never_replays_the_post() {
    let request_count = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/", post(incomplete_stream))
        .with_state(request_count.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = retry_test_client(Duration::from_secs(1));
    let url = format!("http://{address}/");
    let response = super::retry_on_connect(
        super::ConnectRetryPolicy::Unlimited,
        || {
            let client = client.clone();
            let url = url.clone();
            async move { client.post(url).send().await }
        },
        reqwest::Error::is_connect,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(
        super::request_id(&response, Some("client-request-123")),
        Some("client-request-123".into())
    );

    let request = Request::new(
        super::test_route(),
        "instructions".into(),
        vec![model::text_message("user", "question")],
        vec![],
        ToolChoice::None,
        ReasoningEffort::Auto,
        Context::default(),
    );
    let mut cancel = Box::pin(std::future::pending::<()>());
    let mut partial = String::new();
    let mut on_event = |event| {
        if let super::StreamEvent::Text(text) = event {
            partial.push_str(&text);
        }
        Ok(())
    };
    let result = super::read_stream(
        response,
        Adapter::Chatgpt,
        &request,
        &mut cancel,
        &mut on_event,
    )
    .await;
    drop(on_event);

    assert_eq!(partial, "partial text");
    assert!(matches!(result, Err(super::Error::Failed(message)) if message.contains("未正常结束")));
    assert_eq!(request_count.load(Ordering::SeqCst), 1);
    server.abort();
}

fn retry_test_client(read_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(100))
        .read_timeout(read_timeout)
        .timeout(Duration::from_secs(2))
        .retry(reqwest::retry::never())
        .build()
        .unwrap()
}

async fn count_ok(State(count): State<Arc<AtomicUsize>>) -> StatusCode {
    count.fetch_add(1, Ordering::SeqCst);
    StatusCode::OK
}

async fn slow_headers(State(count): State<Arc<AtomicUsize>>) -> StatusCode {
    count.fetch_add(1, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    StatusCode::OK
}

async fn incomplete_stream(State(count): State<Arc<AtomicUsize>>) -> impl IntoResponse {
    count.fetch_add(1, Ordering::SeqCst);
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::HeaderName::from_static("x-request-id"), "bad id/uuid"),
        ],
        Body::from(
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial text\"}\n\n",
        ),
    )
}

#[tokio::test]
#[ignore = "manual Windows smoke test; uses the saved OpenRead ChatGPT account and makes two live requests"]
async fn manual_chatgpt_explanation_two_request_smoke() {
    use std::{env, fs, path::PathBuf};

    let data_dir = env::var_os("OPENREAD_CHATGPT_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("LOCALAPPDATA").map(|path| {
                PathBuf::from(path)
                    .join("io.github.zyc-liill.openread")
                    .join("chatgpt")
            })
        })
        .expect("Set OPENREAD_CHATGPT_DATA_DIR to OpenRead's chatgpt data directory.");
    let sessions = data_dir.join("sessions.dat");
    assert!(
        sessions.is_file(),
        "No OpenRead ChatGPT session found at {}.",
        sessions.display()
    );

    // Keep the blocking HTTP client and its runtime outside the async test thread.
    let (registration_id, models, token) = tokio::task::spawn_blocking(move || {
        // Copy the DPAPI-protected file so a token refresh cannot modify the installed app's account.
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        fs::copy(&sessions, temp.path().join("sessions.dat")).map_err(|error| error.to_string())?;
        let service =
            crate::ai_verification::chatgpt::ChatGptService::new(temp.path().to_path_buf());
        let (registration_id, models) =
            crate::ai_verification::chatgpt::cached_model_catalog(&service)?.ok_or_else(|| {
                "No usable ChatGPT account or direct-use authorization found.".to_string()
            })?;
        let (token_registration_id, token) =
            crate::ai_verification::chatgpt::model_access_token(&service)?
                .ok_or_else(|| "No usable ChatGPT access token found.".to_string())?;
        if registration_id != token_registration_id {
            return Err(
                "The active ChatGPT account changed while preparing the smoke test.".into(),
            );
        }
        Ok::<_, String>((registration_id, models, token))
    })
    .await
    .expect("read ChatGPT credentials on a blocking thread")
    .expect("prepare ChatGPT credentials");

    let model_id = env::var("OPENREAD_CHATGPT_MODEL").unwrap_or_else(|_| {
        models
            .first()
            .map(|model| model.slug.clone())
            .expect("No cached ChatGPT models. Open OpenRead once to refresh its model list.")
    });
    assert!(
        models.iter().any(|model| model.slug == model_id),
        "OPENREAD_CHATGPT_MODEL must match a cached model slug."
    );

    let route = super::Route(super::ModelRoute::Chatgpt {
        model_id: model_id.clone(),
        registration_id,
    });
    let tools = crate::agent::tool::shared_registry()
        .select(&["list_sources"])
        .expect("list_sources must be registered")
        .schemas();
    let first_request = Request::new(
        route.clone(),
        "请回答用户的问题，然后等待下一条用户消息。".into(),
        vec![super::text_message("user", "请用一句话打个招呼。")],
        tools.clone(),
        ToolChoice::None,
        ReasoningEffort::Auto,
        Context::default(),
    );

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(300))
        .timeout(Duration::from_secs(600))
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("build ChatGPT HTTP client");
    let first_client_request_id = uuid::Uuid::new_v4().to_string();
    let first_response = client
        .post("https://api.openai.com/v1/responses")
        .bearer_auth(&token)
        .header("x-client-request-id", &first_client_request_id)
        .json(&chatgpt::request_body(&model_id, &first_request, false))
        .send()
        .await
        .expect("send first ChatGPT request");
    let first_status = first_response.status();
    let first_server_request_id = first_response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("unavailable");
    assert!(
        first_status.is_success(),
        "First ChatGPT request failed: HTTP {first_status}; server request id {first_server_request_id}; client request id {first_client_request_id}."
    );
    let mut cancel = Box::pin(std::future::pending::<()>());
    let mut on_event = |_| Ok(());
    let first_turn = super::read_stream(
        first_response,
        Adapter::Chatgpt,
        &first_request,
        &mut cancel,
        &mut on_event,
    )
    .await
    .map_err(smoke_test_error)
    .expect("decode first ChatGPT response");
    assert!(first_turn.tool_calls.is_empty());
    assert!(
        !first_turn.text.trim().is_empty(),
        "First ChatGPT response did not contain assistant text."
    );
    eprintln!("First user turn passed: HTTP {first_status}.");

    let mut second_input = first_request.input.clone();
    second_input.push(super::text_message("assistant", &first_turn.text));
    second_input.push(super::text_message(
        "user",
        "这是同一对话中的第二条用户消息。请简短回应，证明你读到了前文。",
    ));
    let second_request = Request::new(
        route,
        first_request.instructions.clone(),
        second_input,
        tools,
        ToolChoice::Auto,
        ReasoningEffort::Auto,
        first_turn.context,
    );
    let second_client_request_id = uuid::Uuid::new_v4().to_string();
    let second_response = client
        .post("https://api.openai.com/v1/responses")
        .bearer_auth(&token)
        .header("x-client-request-id", &second_client_request_id)
        .json(&chatgpt::request_body(&model_id, &second_request, false))
        .send()
        .await
        .expect("send second ChatGPT request");
    let second_status = second_response.status();
    let second_server_request_id = second_response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("unavailable");
    assert!(
        second_status.is_success(),
        "Second ChatGPT request failed: HTTP {second_status}; server request id {second_server_request_id}; client request id {second_client_request_id}."
    );
    let second_turn = super::read_stream(
        second_response,
        Adapter::Chatgpt,
        &second_request,
        &mut cancel,
        &mut on_event,
    )
    .await
    .map_err(smoke_test_error)
    .expect("decode second ChatGPT response");
    eprintln!(
        "Second user turn passed: HTTP {second_status}, completed response ({} text characters, {} tool calls).",
        second_turn.text.chars().count(),
        second_turn.tool_calls.len()
    );
}

fn smoke_test_error(error: super::Error) -> String {
    match error {
        super::Error::Cancelled => "request was cancelled".into(),
        super::Error::Failed(message) | super::Error::Request { message, .. } => message,
    }
}
