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
use sw_analytics_rs::handler::{AppState, Limits, router};
use sw_analytics_rs::metrics::Metrics;
use sw_analytics_rs::store::AnalyticsStore;
use sw_analytics_rs::worker::Leader;
use tower::ServiceExt;

fn dsn() -> String {
    std::env::var("TEST_DATABASE_URL").expect("set TEST_DATABASE_URL to a throwaway database")
}

async fn app(admin_key: &str) -> (axum::Router, Arc<AnalyticsStore>) {
    app_with(admin_key, |_| {}).await
}

async fn app_with(admin_key: &str, change: impl FnOnce(&mut Config)) -> (axum::Router, Arc<AnalyticsStore>) {
    let mut cfg = Config::from_env().unwrap();
    cfg.database.dsn = dsn();
    cfg.database.migration_dsn = None;
    cfg.database.max_idle_conns = 1;
    cfg.auth.api_key = "write".into();
    cfg.auth.admin_key = admin_key.into();
    change(&mut cfg);
    let cfg = Arc::new(cfg);
    let store = Arc::new(AnalyticsStore::connect(&cfg.database).await.unwrap());
    let (player_tx, _) = tokio::sync::mpsc::channel(8);
    let limits = Arc::new(Limits::new(&cfg.limits));
    let state = AppState { store: store.clone(), cfg, metrics: Metrics::new(), limits, player_tx };
    (router(state), store)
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

fn admin(method: &str, path: &str) -> Request<Body> {
    Request::builder().method(method).uri(path).header("authorization", "Bearer read").body(Body::empty()).unwrap()
}

fn one_event(game_id: &str) -> Value {
    json!({"game_id": game_id, "events": [{"event_type": "a"}]})
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_game_key_writes_to_its_own_game_until_it_is_deleted() {
    // Without API_KEY only game keys work, and an empty key is not one.
    let (app, _) = app_with("read", |cfg| cfg.auth.api_key.clear()).await;
    assert_eq!(call(&app, post(one_event("t-keys"), "")).await.0, StatusCode::UNAUTHORIZED);

    let mut keys = Vec::new();
    for _ in 0..2 {
        let (status, body) = call(&app, admin("POST", "/api/v1/games/t-keys/keys")).await;
        assert_eq!(status, StatusCode::CREATED);
        keys.push(body["data"]["key"].as_str().unwrap().to_owned());
    }
    for key in &keys {
        assert_eq!(call(&app, post(one_event("t-keys"), key)).await.0, StatusCode::OK);
        assert_eq!(call(&app, post(one_event("t-other"), key)).await.0, StatusCode::FORBIDDEN);
        let read = get("/api/v1/games", &format!("Bearer {key}"));
        assert_eq!(call(&app, read).await.0, StatusCode::UNAUTHORIZED);
    }
    let (_, games) = call(&app, admin("GET", "/api/v1/games")).await;
    let game = games["data"].as_array().unwrap().iter().find(|game| game["game_id"] == "t-keys").unwrap();
    assert!(keys.iter().all(|key| game["keys"].as_array().unwrap().contains(&json!(key))));

    let path = format!("/api/v1/games/t-keys/keys/{}", keys[0]);
    let wrong_game = format!("/api/v1/games/t-flow/keys/{}", keys[0]);
    assert_eq!(call(&app, admin("DELETE", &wrong_game)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, admin("DELETE", &path)).await.0, StatusCode::OK);
    assert_eq!(call(&app, admin("DELETE", &path)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, post(one_event("t-keys"), &keys[0])).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, post(one_event("t-keys"), &keys[1])).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_new_key_works_on_the_other_instances_too() {
    let (first, _) = app("read").await;
    let (second, _) = app("read").await;
    assert_eq!(call(&second, post(one_event("t-two"), "game_unknown")).await.0, StatusCode::UNAUTHORIZED);
    let (_, body) = call(&first, admin("POST", "/api/v1/games/t-two/keys")).await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let key = body["data"]["key"].as_str().unwrap();
    assert_eq!(call(&second, post(one_event("t-two"), key)).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn keys_need_the_admin_key_and_a_plain_game_id() {
    let (app, _) = app("read").await;
    for auth in ["", "Bearer write"] {
        let req = Request::post("/api/v1/games/t-keys/keys").header("authorization", auth).body(Body::empty()).unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED);
    }
    for id in ["has%20space", "a%2Fb", "%00", &"x".repeat(65)] {
        let req = admin("POST", &format!("/api/v1/games/{id}/keys"));
        assert_eq!(call(&app, req).await.0, StatusCode::BAD_REQUEST, "{id}");
    }
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn too_much_data_gets_a_429_with_the_time_to_wait() {
    let from = |ip: &str, game: &str| {
        let mut req = post(one_event(game), "write");
        req.headers_mut().insert("x-forwarded-for", ip.parse().unwrap());
        req
    };
    let (app, _) = app_with("read", |cfg| {
        cfg.limits.ip_kb = 2;
        cfg.limits.game_kb = 3;
        cfg.limits.trust_proxy = true;
    })
    .await;
    for _ in 0..2 {
        assert_eq!(call(&app, from("203.0.113.1", "t-limit-a")).await.0, StatusCode::OK);
    }
    let res = app.clone().oneshot(from("203.0.113.1", "t-limit-b")).await.unwrap();
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS, "this address is over its limit");
    assert!(res.headers()["retry-after"].to_str().unwrap().parse::<u64>().unwrap() >= 1);

    assert_eq!(call(&app, from("203.0.113.2", "t-limit-a")).await.0, StatusCode::OK);
    let (status, _) = call(&app, from("203.0.113.3", "t-limit-a")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "this game is over its limit");
    assert_eq!(call(&app, from("203.0.113.3", "t-limit-b")).await.0, StatusCode::OK);

    let res = app.clone().oneshot(get("/metrics", "")).await.unwrap();
    let text = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(text.contains(r#"method="POST",route="/api/v1/events",status="429"} 2"#), "{text}");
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
