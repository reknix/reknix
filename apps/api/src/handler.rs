//! HTTP handlers, middlewares and router wiring for the analytics API.
//! Mirrors the Go implementation (internal/server/*.go), including the route
//! table, middleware ordering, response envelope and the background
//! player-profile drain.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{MatchedPath, Path, Query, Request, State};
use axum::http::{header, HeaderName, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Json;
use serde_json::json;
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tower_http::compression::predicate::{Predicate, SizeAbove};
use tower_http::compression::{CompressionLayer, CompressionLevel, DefaultPredicate};
use tower_http::request_id::{MakeRequestUuid, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;

use crate::config::Config;
use crate::error::{
    ApiError, ADMIN_REQUIRED, EMPTY_EVENTS, INVALID_BODY, INVALID_FIELD, MISSING_GAME_ID, MISSING_STATS_GAME_ID,
    TOO_MANY_EVENTS, UNAUTHORIZED,
};
use crate::metrics::Metrics;
use crate::model::{Event, EventBatch, Response as Envelope};
use crate::store::AnalyticsStore;
use crate::web;

/// A single player whose profile should be refreshed in the background after an
/// event batch was accepted. Mirrors the Go `playerCh` consumer payload.
#[derive(Debug, Clone)]
pub struct PlayerUpdate {
    pub game_id: String,
    pub player_id: String,
    pub platform: String,
    pub app_version: String,
}

/// Shared application state threaded through every handler.
#[derive(Debug, Clone)]
pub struct AppState {
    pub store: Arc<AnalyticsStore>,
    pub cfg: Arc<Config>,
    pub metrics: Metrics,
    /// Outbound queue for the background `upsert_player` drain.
    pub player_tx: tokio::sync::mpsc::Sender<PlayerUpdate>,
}

// Middleware ---------------------------------------------------------------

/// Gate for the read endpoints: `Authorization: Bearer <ADMIN_KEY>`, compared
/// in constant time. Without a configured key every read is refused.
async fn require_admin(State(cfg): State<Arc<Config>>, req: Request, next: Next) -> Response {
    let expected = cfg.auth.admin_key.as_bytes();
    let provided = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "))
        .unwrap_or_default();
    if !expected.is_empty() && bool::from(provided.ct_eq(expected)) {
        next.run(req).await
    } else {
        ADMIN_REQUIRED.into_response()
    }
}

/// Per-request Prometheus instrumentation: method, matched route template and
/// response status.
async fn metrics_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let method = req.method().as_str().to_owned();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| req.uri().path().to_owned());
    let response = next.run(req).await;
    state.metrics.note_request(&method, &route, response.status().as_u16());
    response
}

// Handlers -----------------------------------------------------------------

/// Liveness check against the database pool.
#[utoipa::path(
    get,
    path = "/health",
    tag = "health",
    responses(
        (status = 200, description = "Service healthy", body = Envelope),
        (status = 503, description = "Service degraded", body = Envelope)
    )
)]
pub async fn health(State(state): State<AppState>) -> Response {
    if state.store.is_healthy().await {
        (StatusCode::OK, Json(Envelope::ok(json!({ "status": "ok" })))).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Envelope {
                success: false,
                message: String::new(),
                data: Some(json!({ "status": "degraded" })),
                error: "service degraded".to_owned(),
            }),
        )
            .into_response()
    }
}

/// Prometheus scrape endpoint.
async fn metrics_endpoint(State(state): State<AppState>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        state.metrics.render(),
    )
        .into_response()
}

/// Lists all registered games.
#[utoipa::path(
    get,
    path = "/games",
    tag = "games",
    responses(
        (status = 200, description = "List of registered games", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn list_games(State(state): State<AppState>) -> Response {
    match state.store.list_games().await {
        Ok(games) => (StatusCode::OK, Json(Envelope::ok(json!(games)))).into_response(),
        Err(err) => {
            tracing::error!(%err, "failed to list games");
            ApiError::unprocessable("failed to list games").into_response()
        }
    }
}

/// Aggregated stats for one game over a configurable lookback window.
#[utoipa::path(
    get,
    path = "/stats",
    tag = "stats",
    params(
        ("game_id" = String, Query, description = "Game identifier"),
        ("days" = Option<i64>, Query, description = "Lookback window in days (1-365, default 30)")
    ),
    responses(
        (status = 200, description = "Aggregated game statistics", body = Envelope),
        (status = 422, description = "Missing game_id", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 504, description = "Query timed out", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn get_stats(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(game_id) = params.get("game_id").filter(|id| !id.is_empty()).cloned() else {
        return MISSING_STATS_GAME_ID.into_response();
    };
    let days = parse_days(params.get("days").map(String::as_str));

    match tokio::time::timeout(Duration::from_secs(12), state.store.get_stats(&game_id, days)).await {
        Ok(Ok(stats)) => (StatusCode::OK, Json(Envelope::ok(json!(stats)))).into_response(),
        Ok(Err(err)) => {
            tracing::error!(%err, game_id = %game_id, "failed to load stats");
            ApiError::unprocessable("failed to load stats").into_response()
        }
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(Envelope::err("stats query timed out")),
        )
            .into_response(),
    }
}

/// Most recent events for one game.
#[utoipa::path(
    get,
    path = "/games/{game_id}/events",
    tag = "events",
    params(
        ("game_id" = String, Path, description = "Game identifier"),
        ("limit" = Option<i64>, Query, description = "Max events to return (1-500, default 50)")
    ),
    responses(
        (status = 200, description = "Recent events for the game", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 504, description = "Query timed out", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn latest_events(
    State(state): State<AppState>,
    Path(game_id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let limit = parse_limit(params.get("limit").map(String::as_str));

    match tokio::time::timeout(
        Duration::from_secs(5),
        state.store.get_latest_events(&game_id, limit),
    )
    .await
    {
        Ok(Ok(events)) => (StatusCode::OK, Json(Envelope::ok(json!(events)))).into_response(),
        Ok(Err(err)) => {
            tracing::error!(%err, game_id = %game_id, "failed to load events");
            ApiError::unprocessable("failed to load events").into_response()
        }
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(Envelope::err("events query timed out")),
        )
            .into_response(),
    }
}

/// Ingests one event batch. Enforces the configured body budget (in lieu of a
/// statically-known `DefaultBodyLimit`), parses and validates the payload,
/// rolls batch defaults down onto each event, then queues a player-refresh job
/// when the batch names a player.
#[utoipa::path(
    post,
    path = "/events",
    tag = "events",
    request_body = EventBatch,
    responses(
        (status = 200, description = "Events accepted", body = Envelope),
        (status = 401, description = "Unauthorized", body = Envelope),
        (status = 413, description = "Payload too large", body = Envelope),
        (status = 422, description = "Invalid body or missing fields", body = Envelope)
    ),
    security(
        ("x_game_key" = [])
    )
)]
pub async fn ingest_events(
    State(state): State<AppState>,
    req: axum::extract::Request,
) -> Response {
    // Check API key first (before consuming the body)
    if !state.cfg.auth.api_key.is_empty() {
        let provided: &[u8] = match req.headers().get("x-game-key") {
            Some(value) => value.as_bytes(),
            None => &[],
        };
        let expected = state.cfg.auth.api_key.as_bytes();
        if !bool::from(provided.ct_eq(expected)) {
            return UNAUTHORIZED.into_response();
        }
    }

    // Extract body after auth check
    let Ok(body) = axum::body::to_bytes(req.into_body(), state.cfg.server.max_body_bytes).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(Envelope::err("request body too large")),
        )
            .into_response();
    };

    if body.len() > state.cfg.server.max_body_bytes {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(Envelope::err("request body too large")),
        )
            .into_response();
    }
    let Ok(mut batch) = serde_json::from_slice::<EventBatch>(&body) else {
        return INVALID_BODY.into_response();
    };
    if batch.game_id.is_empty() {
        return MISSING_GAME_ID.into_response();
    }
    if batch.events.is_empty() {
        return EMPTY_EVENTS.into_response();
    }
    if batch.events.len() > 100 {
        return TOO_MANY_EVENTS.into_response();
    }

    roll_down(&mut batch, OffsetDateTime::now_utc());
    if !batch.events.iter().all(Event::fits) {
        return INVALID_FIELD.into_response();
    }
    let accepted = batch.events.len();

    if let Err(err) = state.store.ensure_game(&batch.game_id).await {
        tracing::error!(%err, game_id = %batch.game_id, "failed to register game");
        return ApiError::unprocessable("failed to register game").into_response();
    }
    if let Err(err) = state.store.insert_events(&batch.events).await {
        tracing::error!(%err, game_id = %batch.game_id, "failed to store events");
        return ApiError::unprocessable("failed to store events").into_response();
    }
    if !batch.player_id.is_empty() {
        let update = PlayerUpdate {
            game_id: batch.game_id.clone(),
            player_id: batch.player_id.clone(),
            platform: batch.platform.clone().unwrap_or_default(),
            app_version: batch.app_version.clone().unwrap_or_default(),
        };
        if let Err(err) = state.player_tx.try_send(update) {
            tracing::debug!(%err, "player update queue full; dropping");
        }
    }

    state.metrics.note_events(accepted);

    (
        StatusCode::OK,
        Json(Envelope {
            success: true,
            message: "ok".to_owned(),
            data: Some(json!({ "accepted": accepted })),
            error: String::new(),
        }),
    )
        .into_response()
}

// Query-parsing helpers ----------------------------------------------------

/// `days` query parameter: default 30, only values within 1..=365.
fn parse_days(raw: Option<&str>) -> i64 {
    raw.and_then(|value| value.parse::<i64>().ok())
        .filter(|days| (1..=365).contains(days))
        .unwrap_or(30)
}

/// `limit` query parameter: default 50, only values within 1..=500.
fn parse_limit(raw: Option<&str>) -> i64 {
    raw.and_then(|value| value.parse::<i64>().ok())
        .filter(|limit| (1..=500).contains(limit))
        .unwrap_or(50)
}

/// Rolls batch-level defaults down onto each event: the batch `game_id` always
/// wins, empty string fields inherit the batch value, `None` optionals inherit
/// the batch optional, and a missing timestamp defaults to `now`.
fn roll_down(batch: &mut EventBatch, now: OffsetDateTime) {
    for event in &mut batch.events {
        event.game_id = batch.game_id.clone();
        if event.session_id.is_empty() {
            event.session_id = batch.session_id.clone();
        }
        if event.player_id.is_empty() {
            event.player_id = batch.player_id.clone();
        }
        if event.platform.is_none() {
            event.platform = batch.platform.clone();
        }
        if event.app_version.is_none() {
            event.app_version = batch.app_version.clone();
        }
        if event.os_version.is_none() {
            event.os_version = batch.os_version.clone();
        }
        if event.country.is_none() {
            event.country = batch.country.clone();
        }
        event.normalize(now);
    }
}

// Router -------------------------------------------------------------------

/// Builds the full application router. The store state is attached by the
/// caller via `.with_state(AppState)`; the config is needed here for the gate
/// on the read endpoints.
pub fn router(cfg: Arc<Config>) -> axum::Router<AppState> {
    let reads = axum::Router::new()
        .route("/games", get(list_games))
        .route("/stats", get(get_stats))
        .route("/games/{game_id}/events", get(latest_events))
        .route_layer(from_fn_with_state(cfg, require_admin));
    let api = axum::Router::new()
        .route("/events", post(ingest_events))
        .merge(reads)
        .layer(TimeoutLayer::with_status_code(StatusCode::GATEWAY_TIMEOUT, Duration::from_secs(30)))
        .layer(SetRequestIdLayer::new(HeaderName::from_static("x-request-id"), MakeRequestUuid));

    axum::Router::new()
        .route("/health", get(health))
        .route("/metrics", get(metrics_endpoint))
        .route("/", get(web::index))
        .route("/{*path}", get(web::raw))
        .nest("/api/v1", api)
        .layer(
            CompressionLayer::new()
                .quality(CompressionLevel::Fastest)
                .compress_when(DefaultPredicate::new().and(SizeAbove::new(32))),
        )
}

// Background upkeep --------------------------------------------------------

/// Consumes the player-refresh queue, upserting profiles one at a time with a
/// per-upsert timeout. Exits when the channel closes.
pub fn spawn_player_drain(
    state: AppState,
    mut rx: tokio::sync::mpsc::Receiver<PlayerUpdate>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(update) = rx.recv().await {
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                state.store.upsert_player(
                    &update.game_id,
                    &update.player_id,
                    &update.platform,
                    &update.app_version,
                ),
            )
            .await;
            match result {
                Ok(Ok(())) => tracing::debug!(
                    game_id = %update.game_id,
                    player_id = %update.player_id,
                    "player profile upserted"
                ),
                Ok(Err(err)) => tracing::warn!(
                    game_id = %update.game_id,
                    player_id = %update.player_id,
                    %err,
                    "player profile upsert failed"
                ),
                Err(_) => tracing::warn!(
                    game_id = %update.game_id,
                    player_id = %update.player_id,
                    "player profile upsert timed out"
                ),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn roll_down_fills_empty_event_fields_from_batch() {
        let mut batch = EventBatch {
            game_id: "g1".to_owned(),
            session_id: "sess".to_owned(),
            player_id: "p1".to_owned(),
            platform: Some("ios".to_owned()),
            app_version: Some("1.2.3".to_owned()),
            os_version: Some("18".to_owned()),
            country: Some("us".to_owned()),
            events: vec![Event {
                game_id: String::new(),
                session_id: String::new(),
                player_id: String::new(),
                event_type: "level_up".to_owned(),
                params: None,
                platform: None,
                app_version: None,
                os_version: None,
                country: None,
                timestamp: None,
            }],
        };

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("valid timestamp");
        roll_down(&mut batch, now);

        let event = &batch.events[0];
        assert_eq!(event.game_id, "g1");
        assert_eq!(event.session_id, "sess");
        assert_eq!(event.player_id, "p1");
        assert_eq!(event.platform.as_deref(), Some("ios"));
        assert_eq!(event.app_version.as_deref(), Some("1.2.3"));
        assert_eq!(event.os_version.as_deref(), Some("18"));
        assert_eq!(event.country.as_deref(), Some("us"));
        assert_eq!(event.timestamp, Some(now));
    }

    #[test]
    fn roll_down_keeps_existing_event_fields_and_batch_game_id_wins() {
        let stamped = OffsetDateTime::from_unix_timestamp(1_600_000_000).expect("valid timestamp");
        let mut batch = EventBatch {
            game_id: "g1".to_owned(),
            session_id: "sess".to_owned(),
            player_id: "p1".to_owned(),
            platform: None,
            app_version: None,
            os_version: None,
            country: None,
            events: vec![Event {
                game_id: "ev-own".to_owned(),
                session_id: "ev-sess".to_owned(),
                player_id: "ev-player".to_owned(),
                event_type: "xp".to_owned(),
                params: None,
                platform: Some("android".to_owned()),
                app_version: Some("9.9".to_owned()),
                os_version: Some("14".to_owned()),
                country: Some("ca".to_owned()),
                timestamp: Some(stamped),
            }],
        };

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("valid timestamp");
        roll_down(&mut batch, now);

        let event = &batch.events[0];
        assert_eq!(event.game_id, "g1", "batch game_id always wins");
        assert_eq!(event.session_id, "ev-sess");
        assert_eq!(event.player_id, "ev-player");
        assert_eq!(event.platform.as_deref(), Some("android"));
        assert_eq!(event.app_version.as_deref(), Some("9.9"));
        assert_eq!(event.timestamp, Some(stamped), "existing timestamp preserved");
    }

    #[test]
    fn roll_down_defaults_missing_timestamps() {
        let mut batch = EventBatch {
            game_id: "g1".to_owned(),
            session_id: String::new(),
            player_id: String::new(),
            platform: None,
            app_version: None,
            os_version: None,
            country: None,
            events: vec![
                Event {
                    game_id: String::new(),
                    session_id: String::new(),
                    player_id: String::new(),
                    event_type: "a".to_owned(),
                    params: None,
                    platform: None,
                    app_version: None,
                    os_version: None,
                    country: None,
                    timestamp: None,
                },
                Event {
                    game_id: String::new(),
                    session_id: String::new(),
                    player_id: String::new(),
                    event_type: "b".to_owned(),
                    params: None,
                    platform: None,
                    app_version: None,
                    os_version: None,
                    country: None,
                    timestamp: None,
                },
            ],
        };

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("valid timestamp");
        roll_down(&mut batch, now);

        assert!(batch.events.iter().all(|event| event.timestamp == Some(now)));
    }

    #[test]
    fn parse_days_applies_default_and_bounds() {
        assert_eq!(parse_days(None), 30);
        assert_eq!(parse_days(Some("")), 30);
        assert_eq!(parse_days(Some("abc")), 30);
        assert_eq!(parse_days(Some("1")), 1);
        assert_eq!(parse_days(Some("30")), 30);
        assert_eq!(parse_days(Some("365")), 365);
        assert_eq!(parse_days(Some("0")), 30);
        assert_eq!(parse_days(Some("-5")), 30);
        assert_eq!(parse_days(Some("366")), 30);
    }

    #[test]
    fn parse_limit_applies_default_and_bounds() {
        assert_eq!(parse_limit(None), 50);
        assert_eq!(parse_limit(Some("")), 50);
        assert_eq!(parse_limit(Some("abc")), 50);
        assert_eq!(parse_limit(Some("1")), 1);
        assert_eq!(parse_limit(Some("50")), 50);
        assert_eq!(parse_limit(Some("500")), 500);
        assert_eq!(parse_limit(Some("0")), 50);
        assert_eq!(parse_limit(Some("-1")), 50);
        assert_eq!(parse_limit(Some("501")), 50);
    }
}