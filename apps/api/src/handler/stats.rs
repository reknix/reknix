//! What the dashboard reads.

use std::collections::HashMap;
use std::fmt::Display;
use std::future::Future;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::json;

use super::AppState;
use crate::error::{ApiError, MISSING_STATS_GAME_ID};
use crate::model::{Event, EventDetail, EventTypeCount, GameStats, Response as Envelope};

type Params = Query<HashMap<String, String>>;

/// Runs one query with a time limit and wraps its result.
async fn answer<T: Serialize, E: Display>(query: impl Future<Output = Result<T, E>>) -> Response {
    match tokio::time::timeout(Duration::from_secs(12), query).await {
        Ok(Ok(data)) => Json(Envelope::ok(json!(data))).into_response(),
        Ok(Err(err)) => {
            tracing::error!(err = %format!("{err:#}"), "failed to read from the database");
            ApiError::internal().into_response()
        }
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(Envelope::err("the query timed out")),
        )
            .into_response(),
    }
}

/// The players of one game: active, new and returning, with play time.
#[utoipa::path(
    get,
    path = "/api/v1/stats",
    tag = "stats",
    params(
        ("game_id" = String, Query, description = "Game identifier"),
        ("days" = Option<i64>, Query, description = "Days up to today (1-365, default 30)")
    ),
    responses(
        (status = 200, description = "The players of the game", body = GameStats),
        (status = 400, description = "Missing game_id", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Query timed out", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn get_stats(State(state): State<AppState>, Query(params): Params) -> Response {
    let Some(game_id) = params.get("game_id").filter(|id| !id.is_empty()) else {
        return MISSING_STATS_GAME_ID.into_response();
    };
    answer(
        state
            .store
            .get_stats(game_id, parse_days(params.get("days").map(String::as_str))),
    )
    .await
}

/// Most recent events for one game.
#[utoipa::path(
    get,
    path = "/api/v1/games/{game_id}/events",
    tag = "events",
    params(
        ("game_id" = String, Path, description = "Game identifier"),
        ("limit" = Option<i64>, Query, description = "Max events to return (1-500, default 50)")
    ),
    responses(
        (status = 200, description = "Recent events for the game", body = Vec<Event>),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Query timed out", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn latest_events(
    State(state): State<AppState>,
    Path(game_id): Path<String>,
    Query(params): Params,
) -> Response {
    let limit = parse_limit(params.get("limit").map(String::as_str));
    answer(state.store.get_latest_events(&game_id, limit)).await
}

/// The event types of one game, most common first (at most 100).
#[utoipa::path(
    get,
    path = "/api/v1/games/{game_id}/event-types",
    tag = "events",
    params(
        ("game_id" = String, Path, description = "Game identifier"),
        ("days" = Option<i64>, Query, description = "Days up to today (1-365, default 30)")
    ),
    responses(
        (status = 200, description = "Event types with their counts", body = Vec<EventTypeCount>),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Query timed out", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn event_types(
    State(state): State<AppState>,
    Path(game_id): Path<String>,
    Query(params): Params,
) -> Response {
    let days = parse_days(params.get("days").map(String::as_str));
    answer(state.store.get_event_types(&game_id, days)).await
}

/// One event type: how often per day, and what its params contain.
#[utoipa::path(
    get,
    path = "/api/v1/games/{game_id}/event-types/{event_type}",
    tag = "events",
    params(
        ("game_id" = String, Path, description = "Game identifier"),
        ("event_type" = String, Path, description = "Event type"),
        ("days" = Option<i64>, Query, description = "Days up to today (1-365, default 30)")
    ),
    responses(
        (status = 200, description = "Days and params of the type", body = EventDetail),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Query timed out", body = Envelope)
    ),
    security(("admin_key" = []))
)]
pub async fn event_detail(
    State(state): State<AppState>,
    Path((game_id, event_type)): Path<(String, String)>,
    Query(params): Params,
) -> Response {
    let days = parse_days(params.get("days").map(String::as_str));
    answer(state.store.get_event_detail(&game_id, &event_type, days)).await
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
