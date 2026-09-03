//! Pure-contract smoke tests for the analytics crate.
//!
//! These tests exercise only code that has no database or network dependency:
//! serialization contracts, strict JSON parsing, metric rendering and config
//! construction. HTTP-level tests using the `tower` dev-dependency
//! (`ServiceExt::oneshot`) are reserved until the store/handler modules land,
//! since the router cannot be built without a database.

use serde_json::json;
use sw_analytics_rs::metrics::Metrics;
use sw_analytics_rs::model::{EventBatch, Response};

/// `Response::ok` must serialize to the exact Go-shaped envelope with the
/// empty `message`/`error` keys omitted.
#[test]
fn response_ok_round_trips_and_skips_empty_keys() {
    let response = Response::ok(json!({"a": 1}));
    let encoded = serde_json::to_string(&response).unwrap();
    assert_eq!(encoded, r#"{"success":true,"data":{"a":1}}"#);
}

/// `Response::err` carries the error message in the top-level `error` field.
#[test]
fn response_err_serializes_envelope() {
    let response = Response::err("boom");
    let encoded = serde_json::to_string(&response).unwrap();
    assert_eq!(encoded, r#"{"success":false,"error":"boom"}"#);
}

/// The event batch schema is strict: an unknown field must be rejected rather
/// than silently ignored, so typo'd client payloads do not disappear.
#[test]
fn event_batch_rejects_unknown_fields() {
    let bad = r#"{"game_id":"g1","events":[],"bogus":true}"#;
    assert!(serde_json::from_str::<EventBatch>(bad).is_err());
}

/// Every optional batch-level field falls back to its zero value.
#[test]
fn event_batch_parses_with_zero_value_defaults() {
    let raw = r#"{"game_id":"g1","events":[]}"#;
    let batch: EventBatch = serde_json::from_str(raw).unwrap();
    assert_eq!(batch.game_id, "g1");
    assert!(batch.session_id.is_empty());
    assert!(batch.player_id.is_empty());
    assert!(batch.platform.is_none());
    assert!(batch.app_version.is_none());
    assert!(batch.os_version.is_none());
    assert!(batch.country.is_none());
    assert!(batch.events.is_empty());
}

/// Individual events also tolerate every optional field being absent; the
/// roll-down onto batch fields happens in the handler, not at parse time.
#[test]
fn event_batch_parses_minimal_events() {
    let raw = r#"{"game_id":"g1","events":[{"event_type":"level_up"}]}"#;
    let batch: EventBatch = serde_json::from_str(raw).unwrap();
    assert_eq!(batch.events.len(), 1);
    assert_eq!(batch.events[0].event_type, "level_up");
    assert!(batch.events[0].params.is_none());
    assert!(batch.events[0].timestamp.is_none());
}

/// The Prometheus registry exposes the same ingested-events counter as Go.
#[test]
fn metrics_render_contains_ingested_total() {
    let metrics = Metrics::new();
    metrics.note_events(3);
    let text = metrics.render();
    assert!(text.contains("analytics_events_ingested_total"));
}

// NOTE (config env test deliberately omitted): the parallel Go port's contract
// wants us to verify `Config::from_env` by setting `PORT`/`DATABASE_URL`,
// reading them back, then restoring the previous values. In edition 2024
// `std::env::set_var`/`remove_var` are `unsafe` (RFC 3548) and this crate
// forbids `unsafe_code` (a `forbid` lint applies to integration tests too), so
// that test cannot live in this tree without weakening the lint. `from_env`
// thus gets no env-dependent coverage here; its `env_*` fallback parsing is
// the naturally side-effect-free path and is the least flaky to cover later.