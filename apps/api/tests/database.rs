//! Tests against a real PostgreSQL. They need `TEST_DATABASE_URL`, so a plain
//! `cargo test` skips them; CI runs them with `-- --include-ignored`.
//! Use a throwaway database: the tests write to it.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use reknix::archive::{Archive, NullArchive};
use reknix::config::Config;
use reknix::handler::{AppState, Limits, router};
use reknix::metrics::Metrics;
use reknix::store::AnalyticsStore;
use reknix::worker::{Leader, Worker};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

fn dsn() -> String {
    std::env::var("TEST_DATABASE_URL").expect("set TEST_DATABASE_URL to a throwaway database")
}

async fn app(admin_key: &str) -> (axum::Router, Arc<AnalyticsStore>) {
    app_with(admin_key, |_| {}).await
}

async fn app_with(
    admin_key: &str,
    change: impl FnOnce(&mut Config),
) -> (axum::Router, Arc<AnalyticsStore>) {
    let mut cfg = Config::from_env().unwrap();
    cfg.database.dsn = dsn();
    cfg.database.migration_dsn = None;
    cfg.database.max_idle_conns = 1;
    cfg.auth.api_key = "write".into();
    cfg.auth.admin_key = admin_key.into();
    change(&mut cfg);
    let cfg = Arc::new(cfg);
    let store = Arc::new(AnalyticsStore::connect(&cfg.database).await.unwrap());
    let limits = Arc::new(Limits::new(&cfg.limits));
    let state = AppState {
        store: store.clone(),
        cfg,
        metrics: Metrics::new(),
        limits,
    };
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
    Request::get(path)
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap()
}

/// The website that the server allows, for a browser that is on `origin`.
async fn allowed(app: &axum::Router, method: &str, path: &str, origin: &str) -> Option<String> {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("origin", origin)
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", "content-type,x-game-key")
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let value = res.headers().get("access-control-allow-origin")?;
    if method == "OPTIONS" {
        assert_eq!(res.status(), StatusCode::OK);
        let headers = res.headers()["access-control-allow-headers"].to_str();
        assert_eq!(headers.unwrap(), "content-type,x-game-key");
        assert_eq!(res.headers()["access-control-allow-methods"], "POST");
    }
    Some(value.to_str().unwrap().to_owned())
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn only_games_on_allowed_websites_may_send_and_none_may_read() {
    const GAME: &str = "https://play.example.com";
    const OTHER: &str = "https://other.example.com";
    const EVENTS: &str = "/api/v1/events";
    let with = |origins: &[&'static str]| {
        let origins = origins.iter().map(|o| o.parse().unwrap()).collect();
        app_with("read", |cfg| cfg.server.allowed_origins = origins)
    };

    let (app, _) = with(&[]).await;
    assert_eq!(allowed(&app, "OPTIONS", EVENTS, GAME).await, None);

    let (app, _) = with(&["http://localhost:8000", GAME]).await;
    // The game must see a refusal too, or it would send the batch for ever.
    for method in ["OPTIONS", "POST"] {
        let answer = allowed(&app, method, EVENTS, GAME).await;
        assert_eq!(answer.as_deref(), Some(GAME), "{method}");
        assert_eq!(allowed(&app, method, EVENTS, OTHER).await, None, "{method}");
    }
    let (app, _) = with(&["*"]).await;
    let answer = allowed(&app, "OPTIONS", EVENTS, OTHER).await;
    assert_eq!(answer.as_deref(), Some("*"));
    for path in ["/api/v1/games", "/api/v1/stats", "/metrics", "/"] {
        for method in ["OPTIONS", "GET"] {
            let answer = allowed(&app, method, path, GAME).await;
            assert_eq!(answer, None, "{method} {path}");
        }
    }
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn events_go_in_with_the_game_key_and_out_with_the_admin_key() {
    let (app, _) = app("read").await;
    let batch = json!({"game_id": "t-flow", "session_id": "s1", "player_id": "p1", "events": [
        {"event_type": "level_start", "params": {"text": "tab\t \\ \n \"é\""}}, {"event_type": "level_end"}]});

    assert_eq!(
        call(&app, post(batch.clone(), "wrong")).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(call(&app, post(batch, "write")).await.0, StatusCode::OK);

    for path in [
        "/api/v1/games",
        "/api/v1/stats?game_id=t-flow",
        "/api/v1/games/t-flow/events",
    ] {
        for auth in ["", "Bearer ", "Bearer write", "read"] {
            assert_eq!(
                call(&app, get(path, auth)).await.0,
                StatusCode::UNAUTHORIZED,
                "{path} {auth:?}"
            );
        }
        assert_eq!(
            call(&app, get(path, "Bearer read")).await.0,
            StatusCode::OK,
            "{path}"
        );
    }
    let (_, stats) = call(&app, get("/api/v1/stats?game_id=t-flow", "Bearer read")).await;
    assert_eq!(stats["data"]["active_today"], 1);
    assert!(
        last(&stats["data"]["daily_stats"])["events"]
            .as_i64()
            .unwrap()
            >= 2
    );
    let (_, latest) = call(
        &app,
        get("/api/v1/games/t-flow/events?limit=2", "Bearer read"),
    )
    .await;
    let latest = latest["data"].as_array().unwrap();
    assert!(
        latest
            .iter()
            .any(|e| e["params"] == json!({"text": "tab\t \\ \n \"é\""})),
        "{latest:?}"
    );
    assert!(
        latest
            .iter()
            .any(|e| e["params"] == json!({}) && e["session_id"] == "s1" && e["player_id"] == "p1")
    );
}

fn last(list: &Value) -> &Value {
    list.as_array().unwrap().last().unwrap()
}

/// Empties one game, so a test can run again on the same database.
async fn fresh(game_id: &str) -> PgConnection {
    let mut db = PgConnection::connect(&dsn()).await.unwrap();
    let sql = "DELETE FROM games.game_registry WHERE game_id = $1";
    sqlx::query(sql)
        .bind(game_id)
        .execute(&mut db)
        .await
        .unwrap();
    db
}

/// A session of ten minutes, `days_ago` days before now.
fn session(game_id: &str, player: &str, days_ago: i64) -> Value {
    let start = OffsetDateTime::now_utc() - Duration::days(days_ago) - Duration::minutes(10);
    let at = |time: OffsetDateTime| time.format(&Rfc3339).unwrap();
    json!({"game_id": game_id, "player_id": player, "session_id": format!("{player}-{days_ago}"),
        "platform": "android", "app_version": "1.0", "events": [
        {"event_type": "start", "timestamp": at(start)},
        {"event_type": "end", "timestamp": at(start + Duration::minutes(10)), "params": {"level": days_ago, "picks": {"blade": 2}}}]})
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn stats_count_active_new_and_returning_players() {
    let (app, _) = app("read").await;
    let game = "t-stats";
    fresh(game).await;
    // a: day 3 and day 2 (back after 1 day). b: day 3 only. c: today.
    for (player, days_ago) in [("a", 3), ("a", 2), ("b", 3), ("c", 0)] {
        assert_eq!(
            call(&app, post(session(game, player, days_ago), "write"))
                .await
                .0,
            StatusCode::OK
        );
    }
    // Ten more versions, each with an own player: only the most common are listed.
    for i in 0..10 {
        let mut batch = session("t-shares", &format!("p{i}"), 0);
        batch["app_version"] = json!(format!("0.{i}"));
        assert_eq!(call(&app, post(batch, "write")).await.0, StatusCode::OK);
    }
    let (_, body) = call(&app, get("/api/v1/stats?game_id=t-shares", "Bearer read")).await;
    assert_eq!(body["data"]["app_versions"].as_array().unwrap().len(), 8);

    // The start of d's session came before the player was known.
    let start = json!({"game_id": game, "session_id": "d-0", "events": [{"event_type": "extra"}]});
    let known = json!({"game_id": game, "session_id": "d-0", "player_id": "d", "platform": "android", "events": [{"event_type": "extra"}]});
    for batch in [start, known] {
        assert_eq!(call(&app, post(batch, "write")).await.0, StatusCode::OK);
    }
    // The rest of a session arrives later, and out of order.
    let more = json!({"game_id": game, "player_id": "c", "session_id": "c-0", "events": [{"event_type": "extra"}]});
    assert_eq!(call(&app, post(more, "write")).await.0, StatusCode::OK);

    let (_, body) = call(
        &app,
        get("/api/v1/stats?game_id=t-stats&days=7", "Bearer read"),
    )
    .await;
    let stats = &body["data"];
    assert_eq!(stats["active_7days"], 4);
    assert_eq!(stats["retention_days"], 90);
    assert_eq!(
        stats["platforms"],
        json!([{"name": "android", "players": 4}])
    );
    let days = stats["daily_stats"].as_array().unwrap();
    assert_eq!(days.len(), 7, "days without players are there too");
    let sum = |field: &str| {
        days.iter()
            .map(|day| day[field].as_i64().unwrap())
            .sum::<i64>()
    };
    assert_eq!(
        (sum("new_players"), sum("sessions"), sum("events")),
        (4, 5, 11)
    );
    assert!((2400..2460).contains(&sum("seconds")), "{}", sum("seconds"));
    let first = &stats["retention"][0];
    assert_eq!(
        (first["day"].as_i64(), first["players"].as_i64()),
        (Some(1), Some(2)),
        "c and d started today: too early"
    );
    assert_eq!(first["returned"], 1);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn event_pages_show_types_days_and_params() {
    let (app, _) = app("read").await;
    let game = "t-events";
    fresh(game).await;
    for days_ago in 0..3 {
        assert_eq!(
            call(&app, post(session(game, "a", days_ago), "write"))
                .await
                .0,
            StatusCode::OK
        );
    }
    let future = json!({"game_id": game, "events": [{"event_type": "end", "timestamp": "2099-01-01T00:00:00Z"}]});
    assert_eq!(call(&app, post(future, "write")).await.0, StatusCode::OK);
    let (_, types) = call(
        &app,
        get("/api/v1/games/t-events/event-types?days=7", "Bearer read"),
    )
    .await;
    assert_eq!(
        types["data"],
        json!([{"event_type": "end", "count": 4}, {"event_type": "start", "count": 3}]),
        "a time far ahead counts as now"
    );
    let (_, latest) = call(
        &app,
        get("/api/v1/games/t-events/events?limit=1", "Bearer read"),
    )
    .await;
    assert!(
        !latest["data"][0]["timestamp"]
            .as_str()
            .unwrap()
            .starts_with("2099")
    );

    let (_, body) = call(
        &app,
        get(
            "/api/v1/games/t-events/event-types/end?days=7",
            "Bearer read",
        ),
    )
    .await;
    let detail = &body["data"];
    assert_eq!(detail["sampled"], 4);
    assert_eq!(detail["retention_days"], 90);
    assert_eq!(
        detail["daily"]
            .as_array()
            .unwrap()
            .iter()
            .map(|day| day["count"].as_i64().unwrap())
            .sum::<i64>(),
        4
    );
    assert_eq!(detail["params"][0]["numbers"]["max"], 2.0);
    assert_eq!(detail["params"][0]["numbers"]["whole"], true);
    assert_eq!(
        detail["params"][1]["totals"],
        json!([{"name": "blade", "count": 6.0}])
    );
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn old_sessions_are_deleted_but_their_totals_stay() {
    let (app, store) = app("read").await;
    let game = "t-expire";
    let mut db = fresh(game).await;
    for (player, days_ago) in [("a", 80), ("b", 80), ("a", 0)] {
        assert_eq!(
            call(&app, post(session(game, player, days_ago), "write"))
                .await
                .0,
            StatusCode::OK
        );
    }
    let stats = || async {
        let (_, body) = call(
            &app,
            get("/api/v1/stats?game_id=t-expire&days=100", "Bearer read"),
        )
        .await;
        body["data"]["daily_stats"].clone()
    };
    let before = stats().await;
    let cutoff = (OffsetDateTime::now_utc() - Duration::days(70)).date();
    for _ in 0..2 {
        store.expire_sessions(cutoff).await.unwrap();
        assert_eq!(stats().await, before, "the history does not change");
    }
    let count = "SELECT (SELECT count(*) FROM analytics.sessions WHERE game_id = $1), (SELECT count(*) FROM analytics.players WHERE game_id = $1)";
    let left: (i64, i64) = sqlx::query_as(count)
        .bind(game)
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(
        left,
        (1, 1),
        "b was not seen again, so nothing about b is left"
    );
}

fn admin(method: &str, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", "Bearer read")
        .body(Body::empty())
        .unwrap()
}

fn one_event(game_id: &str) -> Value {
    json!({"game_id": game_id, "events": [{"event_type": "a"}]})
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_game_key_writes_to_its_own_game_until_it_is_deleted() {
    // Without API_KEY only game keys work, and an empty key is not one.
    let (app, _) = app_with("read", |cfg| cfg.auth.api_key.clear()).await;
    assert_eq!(
        call(&app, post(one_event("t-keys"), "")).await.0,
        StatusCode::UNAUTHORIZED
    );

    let mut keys = Vec::new();
    for _ in 0..2 {
        let (status, body) = call(&app, admin("POST", "/api/v1/games/t-keys/keys")).await;
        assert_eq!(status, StatusCode::CREATED);
        keys.push(body["data"]["key"].as_str().unwrap().to_owned());
    }
    for key in &keys {
        assert_eq!(
            call(&app, post(one_event("t-keys"), key)).await.0,
            StatusCode::OK
        );
        assert_eq!(
            call(&app, post(one_event("t-other"), key)).await.0,
            StatusCode::FORBIDDEN
        );
        let read = get("/api/v1/games", &format!("Bearer {key}"));
        assert_eq!(call(&app, read).await.0, StatusCode::UNAUTHORIZED);
    }
    let (_, games) = call(&app, admin("GET", "/api/v1/games")).await;
    let game = games["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|game| game["game_id"] == "t-keys")
        .unwrap();
    assert!(
        keys.iter()
            .all(|key| game["keys"].as_array().unwrap().contains(&json!(key)))
    );

    let path = format!("/api/v1/games/t-keys/keys/{}", keys[0]);
    let wrong_game = format!("/api/v1/games/t-flow/keys/{}", keys[0]);
    assert_eq!(
        call(&app, admin("DELETE", &wrong_game)).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(call(&app, admin("DELETE", &path)).await.0, StatusCode::OK);
    assert_eq!(
        call(&app, admin("DELETE", &path)).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, post(one_event("t-keys"), &keys[0])).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, post(one_event("t-keys"), &keys[1])).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_new_key_works_on_the_other_instances_too() {
    let (first, _) = app("read").await;
    let (second, _) = app("read").await;
    assert_eq!(
        call(&second, post(one_event("t-two"), "game_unknown"))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (_, body) = call(&first, admin("POST", "/api/v1/games/t-two/keys")).await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let key = body["data"]["key"].as_str().unwrap();
    assert_eq!(
        call(&second, post(one_event("t-two"), key)).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn keys_need_the_admin_key_and_a_plain_game_id() {
    let (app, _) = app("read").await;
    for auth in ["", "Bearer write"] {
        let req = Request::post("/api/v1/games/t-keys/keys")
            .header("authorization", auth)
            .body(Body::empty())
            .unwrap();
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
        req.headers_mut()
            .insert("x-forwarded-for", ip.parse().unwrap());
        req
    };
    let (app, _) = app_with("read", |cfg| {
        cfg.limits.ip_kb = 2;
        cfg.limits.game_kb = 3;
        cfg.limits.trust_proxy = true;
    })
    .await;
    for _ in 0..2 {
        assert_eq!(
            call(&app, from("203.0.113.1", "t-limit-a")).await.0,
            StatusCode::OK
        );
    }
    let res = app
        .clone()
        .oneshot(from("203.0.113.1", "t-limit-b"))
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "this address is over its limit"
    );
    assert!(
        res.headers()["retry-after"]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= 1
    );

    assert_eq!(
        call(&app, from("203.0.113.2", "t-limit-a")).await.0,
        StatusCode::OK
    );
    let (status, _) = call(&app, from("203.0.113.3", "t-limit-a")).await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "this game is over its limit"
    );
    assert_eq!(
        call(&app, from("203.0.113.3", "t-limit-b")).await.0,
        StatusCode::OK
    );

    let (status, _) = call(&app, get("/metrics", "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let res = app
        .clone()
        .oneshot(get("/metrics", "Bearer read"))
        .await
        .unwrap();
    let text =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(
        text.contains(r#"method="POST",route="/api/v1/events",status="429"} 2"#),
        "{text}"
    );
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn short_events_and_new_games_have_a_price() {
    let batch = |game: &str, count: usize| {
        let events = vec![json!({"event_type": "a"}); count];
        post(json!({"game_id": game, "events": events}), "write")
    };
    let (app, store) = app_with("read", |cfg| cfg.limits.game_mb_per_day = 1).await;
    store.ensure_game("t-day").await.unwrap();
    // 100 events count as 50 KB, however short they are.
    for _ in 0..20 {
        assert_eq!(call(&app, batch("t-day", 100)).await.0, StatusCode::OK);
    }
    assert_eq!(
        call(&app, batch("t-day", 100)).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );

    // API_KEY adds a few games, not thousands. Games that exist are not affected.
    let run = uuid::Uuid::new_v4().simple().to_string();
    for i in 0..20 {
        let game = format!("t-new-{run}-{i}");
        assert_eq!(call(&app, batch(&game, 1)).await.0, StatusCode::OK);
    }
    let one_more = format!("t-new-{run}-20");
    assert_eq!(
        call(&app, batch(&one_more, 1)).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    let old = format!("t-new-{run}-0");
    assert_eq!(call(&app, batch(&old, 1)).await.0, StatusCode::OK);
    let (restarted, _) = self::app("read").await;
    assert_eq!(call(&restarted, batch(&old, 1)).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn an_answer_carries_its_request_id() {
    let (app, _) = app("read").await;
    let res = app.oneshot(post(one_event("t-id"), "write")).await.unwrap();
    assert!(res.headers().contains_key("x-request-id"));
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
        json!({"event_type": ".."}),
        json!({"event_type": "a", "params": {"text": "x".repeat(9000)}}),
        json!({"event_type": "a", "timestamp": "0000-01-01T00:00:00Z"}),
    ] {
        let body = json!({"game_id": "t-limits", "events": [event]});
        assert_eq!(
            call(&app, post(body.clone(), "write")).await.0,
            StatusCode::BAD_REQUEST,
            "{body}"
        );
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
    let (_, store) = app("read").await;
    let mut db = fresh("t-months").await;
    // Older versions stored such events. Now the server's time replaces theirs.
    store.ensure_game("t-months").await.unwrap();
    sqlx::query("INSERT INTO analytics.events (game_id, event_type, created_at) VALUES ('t-months', 'late', '2031-05-31T23:59:59Z'), ('t-months', 'next_month', '2031-06-01T00:00:00Z')")
        .execute(&mut db)
        .await
        .unwrap();
    for _ in 0..2 {
        sqlx::query("SELECT analytics.create_event_partition('2031-05-10')")
            .execute(&mut db)
            .await
            .unwrap();
    }
    let moved: i64 = sqlx::query_scalar("SELECT count(*) FROM analytics.events_2031_05")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM analytics.events_default WHERE game_id = 't-months'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!((moved, left), (1, 1));

    store.ensure_partitions().await.unwrap();
}

/// Keeps the files in memory. It can fail, and a late event can arrive while
/// the first file is on its way.
#[derive(Default)]
struct Files {
    fail: AtomicBool,
    late: AtomicBool,
    files: Mutex<Vec<(String, String)>>,
}

impl Archive for Files {
    fn archive<'a>(
        &'a self,
        key: &'a str,
        jsonl: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            anyhow::ensure!(!self.fail.load(Ordering::SeqCst), "no storage");
            if self.late.swap(false, Ordering::SeqCst) {
                old_events(1, "1900-01-05T00:00:00Z", 1).await;
            }
            let text = String::from_utf8(jsonl)?;
            self.files.lock().unwrap().push((key.to_owned(), text));
            Ok(())
        })
    }
}

/// Far older than anything the other tests write, so only these expire.
async fn old_events(count: i32, at: &str, params: i32) {
    let mut db = PgConnection::connect(&dsn()).await.unwrap();
    sqlx::query("INSERT INTO analytics.events (game_id, event_type, params, created_at) SELECT 't-archive', 'old', jsonb_build_object('text', repeat('x', $3)), $2::text::timestamptz FROM generate_series(1, $1)")
        .bind(count)
        .bind(at)
        .bind(params)
        .execute(&mut db)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn old_events_are_archived_once_and_only_then_deleted() {
    let mut cfg = Config::from_env().unwrap().database;
    cfg.dsn = dsn();
    cfg.migration_dsn = None;
    let store = Arc::new(AnalyticsStore::connect(&cfg).await.unwrap());
    let mut db = fresh("t-archive").await;
    store.ensure_game("t-archive").await.unwrap();
    let left = "SELECT count(*), count(DISTINCT to_regclass('analytics.events_1900_01')) FROM analytics.events WHERE game_id = 't-archive'";
    let month = "SELECT analytics.create_event_partition($1::text::date)";
    let hundred_years = std::time::Duration::from_secs(36_500 * 24 * 60 * 60);
    let worker = |archive: Arc<dyn Archive>| {
        Worker::new(store.clone(), archive, hundred_years, hundred_years, &cfg).with_batch(10, 1500)
    };

    // More events with one time than fit in a batch, then some large ones.
    sqlx::query(month)
        .bind("1900-01-01")
        .execute(&mut db)
        .await
        .unwrap();
    old_events(25, "1900-01-05T00:00:00Z", 1).await;
    old_events(3, "1900-01-06T00:00:00Z", 1000).await;

    let files = Arc::new(Files::default());
    files.fail.store(true, Ordering::SeqCst);
    worker(files.clone()).prune().await;
    let found: (i64, i64) = sqlx::query_as(left).fetch_one(&mut db).await.unwrap();
    assert_eq!(found, (28, 1), "a failed upload deletes nothing");

    files.fail.store(false, Ordering::SeqCst);
    files.late.store(true, Ordering::SeqCst);
    worker(files.clone()).prune().await;
    let found: (i64, i64) = sqlx::query_as(left).fetch_one(&mut db).await.unwrap();
    assert_eq!(found, (0, 0));
    let gone: bool = sqlx::query_scalar("SELECT to_regclass('analytics.events_1900_01') IS NULL")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert!(gone, "the empty month is dropped");

    let files = std::mem::take(&mut *files.files.lock().unwrap());
    let mut names: Vec<_> = files.iter().map(|(name, _)| name).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), files.len(), "no file replaces another");
    assert!(
        files.len() >= 5,
        "large events get smaller files: {names:?}"
    );
    let mut ids: Vec<i64> = files
        .iter()
        .flat_map(|(_, text)| text.lines())
        .map(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            assert_eq!(event["game_id"], "t-archive");
            event["id"].as_i64().unwrap()
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let lines: usize = files.iter().map(|(_, text)| text.lines().count()).sum();
    assert_eq!((ids.len(), lines), (29, 29), "each event is there once");

    // Without an archive: a whole month, and events outside of any month.
    sqlx::query(month)
        .bind("1901-02-01")
        .execute(&mut db)
        .await
        .unwrap();
    old_events(5, "1901-02-03T00:00:00Z", 1).await;
    old_events(5, "1901-05-03T00:00:00Z", 1).await;
    worker(Arc::new(NullArchive)).prune().await;
    let (count, _): (i64, i64) = sqlx::query_as(left).fetch_one(&mut db).await.unwrap();
    assert_eq!(count, 0);
    let gone: bool = sqlx::query_scalar("SELECT to_regclass('analytics.events_1901_02') IS NULL")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert!(gone);
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn events_sent_again_count_once() {
    let (app, _) = app("read").await;
    let game = "t-again";
    let mut db = fresh(game).await;
    let batch = |session: &str, numbers: std::ops::RangeInclusive<i32>| {
        let events: Vec<Value> = numbers
            .map(|n| json!({"event_type": format!("e{n}"), "session_id": session, "seq": n}))
            .collect();
        json!({"game_id": game, "player_id": "p", "events": events})
    };
    let send = async |body: Value| call(&app, post(body, "write")).await;

    // Several copies at once: the first may still run when the game tries again.
    let copy = || send(batch("s", 1..=3));
    let answers = tokio::join!(copy(), copy(), copy(), copy(), copy());
    for (status, body) in [answers.0, answers.1, answers.2, answers.3, answers.4] {
        assert_eq!(
            (status, &body["data"]["accepted"]),
            (StatusCode::OK, &json!(3))
        );
    }
    // After a restart the same events come with later ones, in another batch.
    send(batch("s", 2..=5)).await;
    // A batch that was held up on its way, after newer ones.
    send(batch("s", 1..=2)).await;
    // The end of one session and the start of the next, twice.
    let mut both = batch("s", 6..=6);
    let next = batch("s2", 1..=2)["events"].as_array().unwrap().clone();
    both["events"].as_array_mut().unwrap().extend(next);
    send(both.clone()).await;
    send(both).await;
    // A gap is fine: the game drops its oldest events when too many wait.
    send(batch("s", 50..=50)).await;

    let count = "SELECT session_id, count(*), count(DISTINCT event_type), (SELECT events::bigint FROM analytics.sessions s WHERE s.game_id = e.game_id AND s.session_id = e.session_id) FROM analytics.events e WHERE game_id = $1 GROUP BY game_id, session_id ORDER BY 1";
    let found: Vec<(String, i64, i64, i64)> = sqlx::query_as(count)
        .bind(game)
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(
        found,
        [("s".to_owned(), 7, 7, 7), ("s2".to_owned(), 2, 2, 2)]
    );

    // Without numbers, or without a session to compare with, every event counts.
    let plain = json!({"game_id": game, "player_id": "p", "events": [
        {"event_type": "plain", "session_id": "s"}, {"event_type": "plain", "seq": 1}]});
    send(plain.clone()).await;
    send(plain).await;
    let sql = "SELECT count(*), (SELECT sum(events)::bigint FROM analytics.sessions WHERE game_id = $1) FROM analytics.events WHERE game_id = $1";
    let all: (i64, i64) = sqlx::query_as(sql)
        .bind(game)
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(all, (13, 13));

    let (status, _) = send(batch("s", 0..=0)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "numbers start at 1");
}

/// The other tests start with an empty database, so they cannot see a migration
/// that loses or refuses the data of an older version.
#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn an_older_database_keeps_its_data() {
    let mut server = PgConnection::connect(&dsn()).await.unwrap();
    let name = format!("reknix_upgrade_{}", uuid::Uuid::new_v4().simple());
    let run = |sql: String| sqlx::raw_sql(sqlx::AssertSqlSafe(sql));
    run(format!("CREATE DATABASE {name}"))
        .execute(&mut server)
        .await
        .unwrap();
    let mut cfg = Config::from_env().unwrap().database;
    cfg.dsn = format!("{}/{name}", dsn().rsplit_once('/').unwrap().0);
    cfg.migration_dsn = None;

    let mut db = PgConnection::connect(&cfg.dsn).await.unwrap();
    sqlx::migrate!("./migrations/unified")
        .run_to(7, &mut db)
        .await
        .unwrap();
    sqlx::raw_sql("
        INSERT INTO games.game_registry (game_id) VALUES ('g');
        INSERT INTO games.write_keys (key, game_id) VALUES ('game_old', 'g');
        INSERT INTO analytics.players (game_id, player_id, first_seen, last_seen) VALUES ('g', 'p', now() - interval '40 days', now());
        INSERT INTO analytics.events (game_id, session_id, player_id, event_type, platform, created_at) VALUES
            ('g', 's', 'p', 'a', 'ios', now() - interval '10 minutes'), ('g', 's', '', 'b', '', now()),
            ('g', '', 'q', 'a', '', now()), ('g', '', '', 'a', '', now()), ('g', 'x', 'p', 'a', '', '2099-01-01Z')")
        .execute(&mut db)
        .await
        .unwrap();

    let store = AnalyticsStore::connect(&cfg).await.unwrap();
    store.ensure_partitions().await.unwrap();
    assert_eq!(
        store.game_of_key("game_old").await.unwrap().as_deref(),
        Some("g")
    );
    let counts: (i64, i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM analytics.events), (SELECT count(*) FROM analytics.sessions), (SELECT events::bigint FROM analytics.sessions WHERE session_id = 's' AND player_id = 'p' AND platform = 'ios'), (SELECT (last_day - first_day)::bigint FROM analytics.players WHERE player_id = 'p')")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(counts, (5, 2, 2, 40));

    drop(store);
    drop(db);
    run(format!("DROP DATABASE {name} WITH (FORCE)"))
        .execute(&mut server)
        .await
        .unwrap();
}
