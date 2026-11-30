use axum::http::{header, HeaderMap, HeaderValue};
use chrono::{Duration, Utc};
use serde_json::{json, Value};

use super::{
    allowed_origin, assistant_item, assistant_status_effect, authorized,
    commit_explanation_overview, content_part_added_event, content_part_delta_event,
    content_part_done_event, has_prior_user_message, model_history, output_text_part,
    partial_assistant_item, pending_action_valid, preflight_response, thread_title, user_message,
    user_text, PendingAction, ThreadRecord,
};
use crate::agent::explanation::{ExplanationOverview, WorkType, WorkTypeState};
use crate::agent::AssistantStatus;
use std::sync::{Arc, Mutex};

const MODEL_ID: &str = "f3d27c59-1f17-4124-860a-0e1f706294a8";

#[test]
fn accepts_chatkit_create_and_follow_up_fixtures_with_selected_model() {
    let create: Value =
        serde_json::from_str(include_str!("fixtures/chatkit/threads.create.json")).unwrap();
    let follow_up: Value = serde_json::from_str(include_str!(
        "fixtures/chatkit/threads.add_user_message.json"
    ))
    .unwrap();

    assert_eq!(create["type"], "threads.create");
    assert_eq!(follow_up["type"], "threads.add_user_message");
    for request in [&create, &follow_up] {
        let input = &request["params"]["input"];
        assert_eq!(input["inference_options"]["model"], MODEL_ID);
        assert_eq!(
            user_text(input).as_deref(),
            Some(if request["type"] == "threads.create" {
                "Summarize this topic."
            } else {
                "Continue."
            })
        );
    }
    let stored = user_message("thread_test", "Continue.", MODEL_ID);
    assert_eq!(stored["inference_options"]["model"], MODEL_ID);
}

#[test]
fn requires_allowed_origin_and_per_launch_bearer_token() {
    assert!(allowed_origin("http://tauri.localhost"));
    assert!(allowed_origin("tauri://localhost"));
    assert!(!allowed_origin("http://evil.localhost"));

    let mut headers = HeaderMap::new();
    assert!(!authorized(&headers, "launch-secret"));
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer wrong"),
    );
    assert!(!authorized(&headers, "launch-secret"));
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer launch-secret"),
    );
    assert!(authorized(&headers, "launch-secret"));
}

#[test]
fn preflight_allows_the_headers_requested_by_chatkit() {
    let requested = include_str!("fixtures/chatkit/preflight.headers");
    let response = preflight_response("http://tauri.localhost");
    let allowed = response
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .unwrap()
        .to_str()
        .unwrap()
        .split(',')
        .map(|name| name.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();

    for requested in requested.trim().split(',') {
        assert!(allowed.contains(&requested.trim().to_ascii_lowercase()));
    }
}

#[test]
fn assistant_stream_adds_content_before_delta_and_finishes_in_order() {
    let actual = [
        content_part_added_event("message_fixture", 0),
        content_part_delta_event("message_fixture", 0, "Hello"),
        content_part_done_event("message_fixture", 0, "Hello", &[]),
        serde_json::json!({
            "type": "thread.item.done",
            "item": assistant_item(
                "message_fixture",
                "thread_fixture",
                "2026-01-01T00:00:00Z",
                "Hello",
                &[]
            )
        }),
    ];
    let fixture = include_str!("fixtures/chatkit/assistant_stream.sse");
    let expected: Vec<Value> = fixture
        .split("\n\n")
        .filter_map(|frame| frame.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();

    assert_eq!(actual.as_slice(), expected);
    assert_eq!(
        actual
            .iter()
            .map(|event| {
                event
                    .pointer("/update/type")
                    .and_then(Value::as_str)
                    .or_else(|| event.get("type").and_then(Value::as_str))
                    .unwrap()
            })
            .collect::<Vec<_>>(),
        [
            "assistant_message.content_part.added",
            "assistant_message.content_part.text_delta",
            "assistant_message.content_part.done",
            "thread.item.done",
        ]
    );
}

#[test]
fn unfinished_assistant_content_keeps_completed_citations_only() {
    let completed = output_text_part(
        "A completed section.",
        &[serde_json::json!({"type":"annotation","index":2})],
    );
    let item = partial_assistant_item(
        "message_partial",
        "thread_partial",
        "2026-01-01T00:00:00Z",
        &[completed],
        "Unfinished text",
        true,
    )
    .unwrap();
    assert_eq!(item["content"].as_array().unwrap().len(), 2);
    assert_eq!(
        item["content"][0]["annotations"].as_array().unwrap().len(),
        1
    );
    assert_eq!(item["content"][1]["text"], "Unfinished text");
    assert!(item["content"][1]["annotations"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn new_explanation_offer_is_bound_to_the_latest_message_and_expires() {
    let now = Utc::now();
    let pending = PendingAction {
        id: "offer-1".into(),
        user_message_id: "message-1".into(),
        issued_at: now - Duration::minutes(9),
        text: "Explain this".into(),
        model_id: MODEL_ID.into(),
        decision: tokio::sync::oneshot::channel().0,
        handoff: tokio::sync::oneshot::channel().1,
    };
    assert!(pending_action_valid(
        &pending,
        "offer-1",
        Some("message-1"),
        now,
    ));
    assert!(!pending_action_valid(
        &pending,
        "offer-2",
        Some("message-1"),
        now,
    ));
    assert!(!pending_action_valid(
        &pending,
        "offer-1",
        Some("message-2"),
        now,
    ));
    assert!(!pending_action_valid(
        &pending,
        "offer-1",
        Some("message-1"),
        now + Duration::minutes(2),
    ));
}

#[test]
fn only_threads_with_an_earlier_user_message_run_the_new_explanation_gate() {
    assert!(!has_prior_user_message(&[]));
    assert!(!has_prior_user_message(&[
        json!({"type":"assistant_message"})
    ]));
    assert!(has_prior_user_message(&[user_message(
        "thread-a",
        "Earlier question",
        MODEL_ID
    )]));
}

#[test]
fn new_thread_title_comes_from_the_first_user_message() {
    assert_eq!(
        thread_title("  Explain\n this topic  "),
        "Explain this topic"
    );
    assert_eq!(thread_title(""), "新对话");
}

#[test]
fn work_type_state_is_shared_within_a_thread_and_isolated_between_threads() {
    let shared_work_type = Arc::new(Mutex::new(WorkTypeState::for_message("user-a".into())));
    let next_turn_work_type = shared_work_type.clone();
    let separate_work_type = Arc::new(Mutex::new(WorkTypeState::for_message("user-b".into())));
    let thread = ThreadRecord {
        id: "thread-a".into(),
        created_at: String::new(),
        title: None,
        items: Vec::new(),
        latest_user_message_id: None,
        latest_user_text: None,
        pending_action: None,
        work_type: shared_work_type,
        explanation_overview: Arc::new(Mutex::new(ExplanationOverview::default())),
        request_lock: Arc::new(tokio::sync::Mutex::new(())),
    };

    thread
        .work_type
        .lock()
        .unwrap()
        .select_for_message("user-a", WorkType::Review);

    assert_eq!(
        next_turn_work_type.lock().unwrap().selected(),
        Some(WorkType::Review)
    );
    assert_eq!(separate_work_type.lock().unwrap().selected(), None);

    let mut state = thread.work_type.lock().unwrap();
    state.begin_message("user-b".into());
    assert!(!state.select_for_message("user-a", WorkType::Other));
    assert_eq!(state.selected(), Some(WorkType::Review));
    assert!(state.select_for_message("user-b", WorkType::KnowledgeQuestion));
    assert_eq!(state.selected(), Some(WorkType::KnowledgeQuestion));
}

#[tokio::test]
async fn same_thread_requests_wait_for_the_active_reply() {
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let first = lock.clone().lock_owned().await;
    let second_lock = lock.clone();
    let second = tokio::spawn(async move { second_lock.lock_owned().await });

    tokio::task::yield_now().await;
    assert!(!second.is_finished());

    drop(first);
    drop(second.await.unwrap());
}

#[test]
fn summary_is_committed_only_for_a_saved_matching_assistant_reply() {
    let state = Arc::new(Mutex::new(ExplanationOverview {
        markdown: Some("prior summary".into()),
        through_reply_id: Some("prior-reply".into()),
    }));
    let candidate = || ExplanationOverview {
        markdown: Some("new summary".into()),
        through_reply_id: Some("new-reply".into()),
    };

    commit_explanation_overview(&state, Some(candidate()), "new-reply", false);
    assert_eq!(
        state.lock().unwrap().markdown.as_deref(),
        Some("prior summary")
    );
    commit_explanation_overview(&state, Some(candidate()), "other-reply", true);
    assert_eq!(
        state.lock().unwrap().markdown.as_deref(),
        Some("prior summary")
    );

    commit_explanation_overview(&state, Some(candidate()), "new-reply", true);
    assert_eq!(
        state.lock().unwrap().markdown.as_deref(),
        Some("new summary")
    );
}

#[test]
fn model_history_uses_the_thread_summary_and_keeps_the_unsummarized_tail() {
    let items = vec![
        json!({"type":"user_message","id":"user-1","content":[{"text":"old question"}]}),
        json!({"type":"assistant_message","id":"reply-1","content":[{"text":"old answer"}]}),
        json!({"type":"user_message","id":"user-2","content":[{"text":"new question"}]}),
    ];
    let overview = ExplanationOverview {
        markdown: Some("## Prior explanation".into()),
        through_reply_id: Some("reply-1".into()),
    };

    let history = model_history(&items, &overview);
    assert_eq!(history.len(), 2);
    assert!(history[0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("## Prior explanation"));
    assert_eq!(history[1]["role"], "user");
    assert!(history[1]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("new question"));
}

#[test]
fn model_history_falls_back_to_full_thread_when_summary_boundary_is_missing() {
    let items = vec![
        json!({"type":"user_message","id":"user-1","content":[{"text":"old question"}]}),
        json!({"type":"assistant_message","id":"reply-1","content":[{"text":"old answer"}]}),
    ];
    let overview = ExplanationOverview {
        markdown: Some("## Summary".into()),
        through_reply_id: Some("missing-reply".into()),
    };

    let history = model_history(&items, &overview);
    assert_eq!(history.len(), 2);
    assert!(history[0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("old question"));
}

#[test]
fn assistant_status_client_effect_is_typed_and_reply_scoped() {
    let reconnecting =
        assistant_status_effect("message_new", AssistantStatus::Reconnecting { attempt: 4 });
    let clear = assistant_status_effect("message_old", AssistantStatus::Clear);
    assert_eq!(reconnecting["name"], "openread.agent.status");
    assert_eq!(reconnecting["data"]["reply_id"], "message_new");
    assert_eq!(reconnecting["data"]["status"], "reconnecting");
    assert_eq!(reconnecting["data"]["attempt"], 4);
    assert_eq!(clear["data"]["reply_id"], "message_old");
    assert_eq!(clear["data"]["status"], "clear");
}
