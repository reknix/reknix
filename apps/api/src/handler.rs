//! HTTP handlers, middlewares and router wiring for the analytics API.
//! Mirrors the Go implementation (internal/server/*.go), including the route
//! table, middleware ordering, response envelope and the background
//! player-profile drain.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, MatchedPath, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Json;
use serde_json::json;
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tower_http::compression::predicate::{Predicate, SizeAbove};
use tower_http::compression::{CompressionLayer, CompressionLevel, DefaultPredicate};
use tower_http::request_id::{MakeRequestUuid, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;

use crate::config::{Config, LimitConfig};
use crate::error::{
    ApiError, ADMIN_REQUIRED, EMPTY_EVENTS, INVALID_BODY, INVALID_FIELD, INVALID_GAME_ID, MISSING_GAME_ID,
    MISSING_STATS_GAME_ID, TOO_MANY_EVENTS, TOO_MUCH_DATA, UNAUTHORIZED, UNKNOWN_KEY, WRONG_GAME,
};
use crate::limit::{network, Limiter};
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
    pub limits: Arc<Limits>,
    /// Outbound queue for the background `upsert_player` drain.
    pub player_tx: tokio::sync::mpsc::Sender<PlayerUpdate>,
}

/// How much each address and each game may still send, in KB.
#[derive(Debug)]
pub struct Limits {
    ip: Limiter<IpAddr>,
    game: Limiter<String>,
}

impl Limits {
    pub fn new(cfg: &LimitConfig) -> Self {
        Self { ip: Limiter::new(cfg.ip_kb), game: Limiter::new(cfg.game_kb) }
    }
}

/// The player's address. A proxy adds the address it saw at the end of
/// `X-Forwarded-For`; anything before that comes from the player.
fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>, trust_proxy: bool) -> Option<IpAddr> {
    let forwarded = headers.get_all("x-forwarded-for").iter().next_back();
    if trust_proxy {
        let last = forwarded.and_then(|value| value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
        return last.or(peer);
    }
    if forwarded.is_some() {
        static WARN: Once = Once::new();
        WARN.call_once(|| {
            tracing::warn!("requests come through a proxy: set TRUST_PROXY=true, or all players share one limit");
        });
    }
    peer
}

fn too_much_data(wait: u64) -> Response {
    ([(header::RETRY_AFTER, wait.to_string())], TOO_MUCH_DATA).into_response()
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
        .unwrap_or_else(|| "unmatched".to_owned());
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

/// Creates a key that lets one game write its events, and the game when it is
/// new. Existing keys keep working.
#[utoipa::path(
    post,
    path = "/games/{game_id}/keys",
    tag = "games",
    params(("game_id" = String, Path, description = "Letters, digits, '-', '_' or '.', at most 64")),
    responses(
        (status = 201, description = "The new key, in data.key", body = Envelope),
        (status = 400, description = "Invalid game_id", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn create_key(State(state): State<AppState>, Path(game_id): Path<String>) -> Response {
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if !(1..=64).contains(&game_id.len()) || !game_id.chars().all(valid) {
        return INVALID_GAME_ID.into_response();
    }
    match state.store.create_key(&game_id).await {
        Ok(key) => (StatusCode::CREATED, Json(Envelope::ok(json!({ "key": key })))).into_response(),
        Err(err) => {
            tracing::error!(%err, %game_id, "failed to create a key");
            ApiError::internal().into_response()
        }
    }
}

/// Deletes a key. Copies of the game that use it can no longer send events.
#[utoipa::path(
    delete,
    path = "/games/{game_id}/keys/{key}",
    tag = "games",
    params(
        ("game_id" = String, Path, description = "Game identifier"),
        ("key" = String, Path, description = "The key to delete")
    ),
    responses(
        (status = 200, description = "Key deleted", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 404, description = "The game has no such key", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn delete_key(State(state): State<AppState>, Path((game_id, key)): Path<(String, String)>) -> Response {
    match state.store.delete_key(&game_id, &key).await {
        Ok(true) => (StatusCode::OK, Json(Envelope::ok(json!({})))).into_response(),
        Ok(false) => UNKNOWN_KEY.into_response(),
        Err(err) => {
            tracing::error!(%err, %game_id, "failed to delete a key");
            ApiError::internal().into_response()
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
        (status = 401, description = "Game key missing or wrong", body = Envelope),
        (status = 403, description = "The key belongs to another game", body = Envelope),
        (status = 413, description = "Payload too large", body = Envelope),
        (status = 429, description = "Too much data, wait for Retry-After seconds", body = Envelope),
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
    // Check the key first (before consuming the body)
    let key = req.headers().get("x-game-key").and_then(|value| value.to_str().ok()).unwrap_or_default();
    let shared = state.cfg.auth.api_key.as_bytes();
    let key_game = if !shared.is_empty() && bool::from(key.as_bytes().ct_eq(shared)) {
        None
    } else {
        match state.store.game_of_key(key).await {
            Ok(Some(game_id)) => Some(game_id),
            Ok(None) => return UNAUTHORIZED.into_response(),
            Err(err) => {
                tracing::error!(%err, "failed to check a game key");
                return ApiError::internal().into_response();
            }
        }
    };
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
    let ip = client_ip(req.headers(), peer, state.cfg.limits.trust_proxy);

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
    // Small requests cost work too, so each counts as at least 1 KB.
    let kb = (body.len() as f64 / 1024.0).max(1.0);
    if let Some(ip) = ip
        && let Err(wait) = state.limits.ip.take(network(ip), kb, Instant::now())
    {
        return too_much_data(wait);
    }
    let Ok(mut batch) = serde_json::from_slice::<EventBatch>(&body) else {
        return INVALID_BODY.into_response();
    };
    if batch.game_id.is_empty() {
        return MISSING_GAME_ID.into_response();
    }
    if key_game.as_ref().is_some_and(|game_id| *game_id != batch.game_id) {
        return WRONG_GAME.into_response();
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
    if let Err(wait) = state.limits.game.take(batch.game_id.clone(), kb, Instant::now()) {
        tracing::warn!(game_id = %batch.game_id, "over LIMIT_GAME_KB_PER_MINUTE; events refused");
        return too_much_data(wait);
    }

    // A game with its own key exists already.
    if key_game.is_none()
        && let Err(err) = state.store.ensure_game(&batch.game_id).await
    {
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

/// Builds the full application router.
pub fn router(state: AppState) -> axum::Router {
    let admin = axum::Router::new()
        .route("/games", get(list_games))
        .route("/stats", get(get_stats))
        .route("/games/{game_id}/events", get(latest_events))
        .route("/games/{game_id}/keys", post(create_key))
        .route("/games/{game_id}/keys/{key}", delete(delete_key))
        .route_layer(from_fn_with_state(state.cfg.clone(), require_admin));
    let api = axum::Router::new()
        .route("/events", post(ingest_events))
        .merge(admin)
        .layer(TimeoutLayer::with_status_code(StatusCode::GATEWAY_TIMEOUT, Duration::from_secs(30)))
        .layer(SetRequestIdLayer::new(HeaderName::from_static("x-request-id"), MakeRequestUuid));

    axum::Router::new()
        .route("/health", get(health))
        .route("/metrics", get(metrics_endpoint))
        .route("/", get(web::index))
        .route("/{*path}", get(web::raw))
        .nest("/api/v1", api)
        .layer(from_fn_with_state(state.clone(), metrics_middleware))
        .layer(
            CompressionLayer::new()
                .quality(CompressionLevel::Fastest)
                .compress_when(DefaultPredicate::new().and(SizeAbove::new(32))),
        )
        .with_state(state)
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
    fn only_a_trusted_proxy_names_the_player_and_only_its_own_entry_counts() {
        let mut headers = HeaderMap::new();
        let peer: Option<IpAddr> = "10.0.0.2".parse().ok();
        assert_eq!(client_ip(&headers, peer, true), peer);
        headers.insert("x-forwarded-for", "1.1.1.1, 203.0.113.7".parse().unwrap());
        assert_eq!(client_ip(&headers, peer, false), peer);
        assert_eq!(client_ip(&headers, peer, true), "203.0.113.7".parse().ok());
        headers.append("x-forwarded-for", "not an address".parse().unwrap());
        assert_eq!(client_ip(&headers, peer, true), peer);
    }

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