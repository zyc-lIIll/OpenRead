use super::{
    model::{decode_frame, frame_end, Adapter, Event},
    CatalogEntry, ModelRoute, RouteRegistry,
};

#[test]
fn decodes_fragmented_sse_and_waits_for_terminal_done_event() {
    let mut bytes = include_bytes!("fixtures/chatkit/chat_completions.sse").to_vec();
    let (end, width) = frame_end(&bytes).unwrap();
    let first = decode_frame(Adapter::Other, &bytes[..end]).unwrap();
    let consumed = end + width;
    bytes.drain(..consumed);
    let (end, width) = frame_end(&bytes).unwrap();
    let second = decode_frame(Adapter::Other, &bytes[..end]).unwrap();
    let consumed = end + width;
    bytes.drain(..consumed);
    let (end, width) = frame_end(&bytes).unwrap();
    let terminal = decode_frame(Adapter::Other, &bytes[..end]).unwrap();
    let consumed = end + width;
    bytes.drain(..consumed);
    assert!(bytes.is_empty());
    assert_eq!(first, vec![Event::Text("Hello".into())]);
    assert_eq!(second, vec![Event::Text(" there.".into())]);
    assert_eq!(terminal, vec![Event::Completed(None)]);
}

#[test]
fn chatgpt_response_completes_only_on_terminal_event() {
    let mut frames = include_bytes!("fixtures/chatkit/responses.sse").split(|byte| *byte == b'\n');
    let mut delta = Vec::new();
    for line in frames.by_ref().take_while(|line| !line.is_empty()) {
        delta.extend_from_slice(line);
        delta.push(b'\n');
    }
    let delta = delta.strip_suffix(b"\n").unwrap_or(&delta);
    assert!(
        matches!(decode_frame(Adapter::Chatgpt, delta).unwrap().as_slice(), [Event::Text(text)] if text == "Hello")
    );
    let mut completed = Vec::new();
    for line in frames.filter(|line| !line.is_empty()) {
        completed.extend_from_slice(line);
        completed.push(b'\n');
    }
    let completed = completed.strip_suffix(b"\n").unwrap_or(&completed);
    assert!(matches!(
        decode_frame(Adapter::Chatgpt, completed)
            .unwrap()
            .as_slice(),
        [Event::Completed(_)]
    ));
}

#[test]
fn stale_model_catalog_cannot_replace_the_newer_source_routes() {
    let mut registry = RouteRegistry::default();
    registry.load_chatgpt_cache(Some("registration-1".into()), Vec::new());
    let slow_request = registry.begin_chatgpt_refresh();
    let fast_request = registry.begin_chatgpt_refresh();
    let latest = vec![CatalogEntry {
        preference_key: "chatgpt:latest".into(),
        label: "Latest".into(),
        route: ModelRoute::Chatgpt {
            model_id: "account-model".to_string(),
            registration_id: "registration-1".to_string(),
        },
    }];
    let stale = vec![CatalogEntry {
        preference_key: "chatgpt:stale".into(),
        label: "Stale".into(),
        route: ModelRoute::Api {
            provider_id: "provider".to_string(),
            model_id: "api-model".to_string(),
        },
    }];

    assert!(registry.publish_chatgpt(fast_request, "registration-1", latest));
    assert!(!registry.publish_chatgpt(slow_request, "registration-1", stale));
    assert!(
        matches!(registry.chatgpt.routes.get(&registry.chatgpt.models[0].id), Some(ModelRoute::Chatgpt { model_id, registration_id }) if model_id == "account-model" && registration_id == "registration-1")
    );
    assert_eq!(registry.chatgpt.models[0].preference_key, "chatgpt:latest");
}

#[test]
fn publishing_a_chatgpt_catalog_invalidates_pending_cache_reads() {
    let mut registry = RouteRegistry::default();
    registry.load_chatgpt_cache(Some("registration-1".into()), Vec::new());
    let cache_read_generation = registry.chatgpt_generation;
    let refresh = registry.begin_chatgpt_refresh();

    assert!(registry.publish_chatgpt(
        refresh,
        "registration-1",
        vec![CatalogEntry {
            preference_key: "chatgpt:new".into(),
            label: "New model".into(),
            route: ModelRoute::Chatgpt {
                model_id: "new".into(),
                registration_id: "registration-1".into(),
            },
        }],
    ));

    assert!(!registry.is_chatgpt_refresh_current(cache_read_generation));
}

#[test]
fn refresh_snapshot_cannot_replace_a_different_registered_account() {
    let mut registry = RouteRegistry::default();
    registry.load_chatgpt_cache(Some("registration-a".into()), Vec::new());
    let snapshot = registry.chatgpt_generation;
    registry.load_chatgpt_cache(Some("registration-b".into()), Vec::new());

    assert!(!registry.accepts_chatgpt_snapshot(snapshot, Some("registration-a")));
    assert!(registry.accepts_chatgpt_snapshot(snapshot, Some("registration-b")));
}

#[test]
fn model_catalog_refresh_preserves_other_sources_until_accepted() {
    let mut registry = RouteRegistry::default();
    registry.replace_api(vec![CatalogEntry {
        preference_key: "api:provider:model".into(),
        label: "API model".into(),
        route: ModelRoute::Api {
            provider_id: "provider".into(),
            model_id: "model".into(),
        },
    }]);
    let api_route = registry.api.models[0].id.clone();
    registry.load_chatgpt_cache(
        Some("registration-1".into()),
        vec![CatalogEntry {
            preference_key: "chatgpt:existing".into(),
            label: "Existing".into(),
            route: ModelRoute::Chatgpt {
                model_id: "existing".into(),
                registration_id: "registration-1".into(),
            },
        }],
    );
    let chatgpt_route = registry.chatgpt.models[0].id.clone();

    let refresh = registry.begin_chatgpt_refresh();
    assert!(registry.api.routes.contains_key(&api_route));

    assert!(registry.publish_chatgpt(refresh, "registration-1", Vec::new()));
    assert!(registry.api.routes.contains_key(&api_route));
    assert!(!registry.chatgpt.routes.contains_key(&chatgpt_route));
}

#[test]
fn still_present_models_keep_their_opaque_route_id() {
    let mut registry = RouteRegistry::default();
    registry.replace_api(vec![CatalogEntry {
        preference_key: "api:provider:model".into(),
        label: "Old label".into(),
        route: ModelRoute::Api {
            provider_id: "provider".into(),
            model_id: "model".into(),
        },
    }]);
    let id = registry.api.models[0].id.clone();

    registry.replace_api(vec![CatalogEntry {
        preference_key: "api:provider:model".into(),
        label: "Updated label".into(),
        route: ModelRoute::Api {
            provider_id: "provider".into(),
            model_id: "model".into(),
        },
    }]);

    assert_eq!(registry.api.models[0].id, id);
}

#[test]
fn invalid_retry_after_values_skip_a_retry_and_absence_uses_default_delay() {
    use std::time::Duration;

    assert_eq!(super::retry_delay(None), Some(Duration::from_millis(500)));
    assert_eq!(super::retry_delay(Some("0")), Some(Duration::ZERO));
    assert_eq!(super::retry_delay(Some("2")), Some(Duration::from_secs(2)));
    assert_eq!(super::retry_delay(Some("3")), None);
    assert_eq!(super::retry_delay(Some("later")), None);
}

#[test]
fn chatgpt_catalog_parser_accepts_authoritative_empty_and_rejects_partial_visible_rows() {
    let empty = super::parse_chatgpt_catalog(br#"{"models":[]}"#).unwrap();
    assert!(empty.is_empty());
    assert!(super::parse_chatgpt_catalog(br#"{"models":[{"visibility":"list"}]}"#).is_err());
    let catalog = super::parse_chatgpt_catalog(
        br#"{"models":[{"visibility":"hidden","slug":"ignored"},{"visibility":"list","slug":"gpt-a","display_name":"Model A"}]}"#,
    )
    .unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].slug, "gpt-a");
    assert_eq!(catalog[0].display_name, "Model A");
}
