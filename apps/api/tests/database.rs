//! Tests against a real PostgreSQL. They need `TEST_DATABASE_URL`, so a plain
//! `cargo test` skips them; CI runs them with `-- --include-ignored`.
//! Use a throwaway database: the tests write to it.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use sw_analytics_rs::config::Config;
use sw_analytics_rs::handler::{AppState, router};
use sw_analytics_rs::metrics::Metrics;
use sw_analytics_rs::store::AnalyticsStore;
use sw_analytics_rs::worker::Leader;
use tower::ServiceExt;

fn dsn() -> String {
    std::env::var("TEST_DATABASE_URL").expect("set TEST_DATABASE_URL to a throwaway database")
}

async fn app(admin_key: &str) -> (axum::Router, Arc<AnalyticsStore>) {
    let mut cfg = Config::from_env().unwrap();
    cfg.database.dsn = dsn();
    cfg.database.migration_dsn = None;
    cfg.database.max_idle_conns = 1;
    cfg.auth.api_key = "write".into();
    cfg.auth.admin_key = admin_key.into();
    let cfg = Arc::new(cfg);
    let store = Arc::new(AnalyticsStore::connect(&cfg.database).await.unwrap());
    let (player_tx, _) = tokio::sync::mpsc::channel(8);
    let state =
        AppState { store: store.clone(), cfg: cfg.clone(), metrics: Metrics::new(), player_tx };
    (router(cfg).with_state(state), store)
}

async fn call(app: &axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn post(body: Value, key: &str) -> Request<Body> {
    Request::post("/api/v1/events")
        .header("x-game-key", key)
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get(path: &str, auth: &str) -> Request<Body> {
    Request::get(path).header("authorization", auth).body(Body::empty()).unwrap()
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn events_go_in_with_the_game_key_and_out_with_the_admin_key() {
    let (app, _) = app("read").await;
    let batch = json!({"game_id": "t-flow", "session_id": "s1", "player_id": "p1", "events": [
        {"event_type": "level_start", "params": {"level": 1}}, {"event_type": "level_end"}]});

    assert_eq!(call(&app, post(batch.clone(), "wrong")).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, post(batch, "write")).await.0, StatusCode::OK);

    for path in ["/api/v1/games", "/api/v1/stats?game_id=t-flow", "/api/v1/games/t-flow/events"] {
        for auth in ["", "Bearer ", "Bearer write", "read"] {
            assert_eq!(call(&app, get(path, auth)).await.0, StatusCode::UNAUTHORIZED, "{path} {auth:?}");
        }
        assert_eq!(call(&app, get(path, "Bearer read")).await.0, StatusCode::OK, "{path}");
    }
    let (_, stats) = call(&app, get("/api/v1/stats?game_id=t-flow", "Bearer read")).await;
    assert_eq!(stats["data"]["active_today"], 1);
    assert!(stats["data"]["total_events"].as_i64().unwrap() >= 2);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn reads_stay_closed_without_an_admin_key() {
    let (app, _) = app("").await;
    let (status, _) = call(&app, get("/api/v1/games", "Bearer ")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn events_the_database_cannot_store_are_refused_as_a_client_error() {
    let (app, _) = app("read").await;
    for event in [
        json!({"event_type": ""}),
        json!({"event_type": "x".repeat(65)}),
        json!({"event_type": "a", "params": {"name": "nul \u{0}"}}),
        json!({"event_type": "a", "country": "too long to fit"}),
    ] {
        let body = json!({"game_id": "t-limits", "events": [event]});
        assert_eq!(call(&app, post(body.clone(), "write")).await.0, StatusCode::BAD_REQUEST, "{body}");
    }
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn only_one_instance_leads_and_the_next_takes_over() {
    let (mut first, mut second) = (Leader::new(dsn()), Leader::new(dsn()));
    assert!(first.leads().await);
    assert!(!second.leads().await, "the lock must stay held");
    assert!(first.leads().await, "asking again keeps the lead");
    drop(first);
    let mut took_over = false;
    for _ in 0..50 {
        took_over = second.leads().await;
        if took_over {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(took_over);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_month_with_rows_in_the_default_partition_still_gets_its_own() {
    let (app, store) = app("read").await;
    let body = json!({"game_id": "t-months", "events": [
        {"event_type": "late", "timestamp": "2031-05-31T23:59:59Z"},
        {"event_type": "next_month", "timestamp": "2031-06-01T00:00:00Z"}]});
    assert_eq!(call(&app, post(body, "write")).await.0, StatusCode::OK);

    let mut db = PgConnection::connect(&dsn()).await.unwrap();
    for _ in 0..2 {
        sqlx::query("SELECT analytics.create_event_partition('2031-05-10')").execute(&mut db).await.unwrap();
    }
    let moved: i64 = sqlx::query_scalar("SELECT count(*) FROM analytics.events_2031_05")
        .fetch_one(&mut db).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM analytics.events_default WHERE game_id = 't-months'")
        .fetch_one(&mut db).await.unwrap();
    assert_eq!((moved, left), (1, 1));

    store.ensure_partitions().await.unwrap();
}
