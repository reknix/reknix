//! Games and their keys.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::AppState;
use crate::error::{ApiError, INVALID_GAME_ID, UNKNOWN_KEY};
use crate::model::{Game, Response as Envelope};

/// The `data` of a new key, for the API spec.
#[derive(utoipa::ToSchema)]
pub struct NewKey {
    pub key: String,
}

/// Lists all registered games.
#[utoipa::path(
    get,
    path = "/api/v1/games",
    tag = "games",
    responses(
        (status = 200, description = "List of registered games", body = Vec<Game>),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Took too long, no body")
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
    path = "/api/v1/games/{game_id}/keys",
    tag = "games",
    params(("game_id" = String, Path, description = "Letters, digits, '-', '_' or '.', at most 64")),
    responses(
        (status = 201, description = "The new key", body = NewKey),
        (status = 400, description = "Invalid game_id", body = Envelope),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Took too long, no body")
    ),
    security(("admin_key" = []))
)]
pub async fn create_key(State(state): State<AppState>, Path(game_id): Path<String>) -> Response {
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if !(1..=64).contains(&game_id.len()) || !game_id.chars().all(valid) {
        return INVALID_GAME_ID.into_response();
    }
    match state.store.create_key(&game_id).await {
        Ok(key) => (
            StatusCode::CREATED,
            Json(Envelope::ok(json!({ "key": key }))),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(%err, %game_id, "failed to create a key");
            ApiError::internal().into_response()
        }
    }
}

/// Deletes a key. Copies of the game that use it can no longer send events.
#[utoipa::path(
    delete,
    path = "/api/v1/games/{game_id}/keys/{key}",
    tag = "games",
    params(
        ("game_id" = String, Path, description = "Game identifier"),
        ("key" = String, Path, description = "The key to delete")
    ),
    responses(
        (status = 200, description = "Key deleted", body = Object),
        (status = 401, description = "Admin key missing or wrong", body = Envelope),
        (status = 404, description = "The game has no such key", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Took too long, no body")
    ),
    security(("admin_key" = []))
)]
pub async fn delete_key(
    State(state): State<AppState>,
    Path((game_id, key)): Path<(String, String)>,
) -> Response {
    match state.store.delete_key(&game_id, &key).await {
        Ok(true) => (StatusCode::OK, Json(Envelope::ok(json!({})))).into_response(),
        Ok(false) => UNKNOWN_KEY.into_response(),
        Err(err) => {
            tracing::error!(%err, %game_id, "failed to delete a key");
            ApiError::internal().into_response()
        }
    }
}
