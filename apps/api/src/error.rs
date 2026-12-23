//! API error type that renders the uniform JSON envelope. Mirrors the error
//! responses produced by the Go handler.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response as HttpResponse};
use serde_json::json;

use crate::model::Response;

/// A finalized API error: an HTTP status code plus the message placed in the
/// envelope's `error` field.
#[derive(Debug, Clone, Copy)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: &'static str,
}

pub const INVALID_BODY: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "invalid request body",
};
pub const MISSING_GAME_ID: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "game_id is required",
};
pub const EMPTY_EVENTS: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "events array must not be empty",
};
pub const TOO_MANY_EVENTS: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "max 100 events per request",
};
pub const MISSING_STATS_GAME_ID: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "game_id is required",
};
pub const UNAUTHORIZED: ApiError = ApiError {
    status: StatusCode::UNAUTHORIZED,
    message: "invalid or missing game key",
};
pub const WRONG_GAME: ApiError = ApiError {
    status: StatusCode::FORBIDDEN,
    message: "this key belongs to another game",
};
pub const INVALID_GAME_ID: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "game_id must be 1 to 64 letters, digits, '-', '_' or '.'",
};
pub const UNKNOWN_KEY: ApiError = ApiError {
    status: StatusCode::NOT_FOUND,
    message: "this game has no such key",
};
pub const TOO_MUCH_DATA: ApiError = ApiError {
    status: StatusCode::TOO_MANY_REQUESTS,
    message: "too much data in a short time, try again later",
};
pub const ADMIN_REQUIRED: ApiError = ApiError {
    status: StatusCode::UNAUTHORIZED,
    message: "admin key required: send 'Authorization: Bearer <ADMIN_KEY>'",
};
pub const INVALID_FIELD: ApiError = ApiError {
    status: StatusCode::BAD_REQUEST,
    message: "an event has an empty, too long or invalid field",
};
pub const UNKNOWN: ApiError = ApiError {
    status: StatusCode::INTERNAL_SERVER_ERROR,
    message: "internal server error",
};

impl ApiError {
    /// A 500 that carries no client-visible detail.
    pub fn internal() -> Self {
        UNKNOWN
    }

    /// 500 with a fixed, client-safe message.
    pub fn unprocessable(message: &'static str) -> Self {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> HttpResponse {
        let body = json!(Response::err(self.message));
        (self.status, axum::Json(body)).into_response()
    }
}

/// Convenience result alias used across handlers.
pub type ApiResult<T> = Result<T, ApiError>;
