//! The HTTP API: router, access control and one file per topic.

pub mod games;
pub mod ingest;
pub mod stats;

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde_json::json;
use subtle::ConstantTimeEq;
use tower_http::compression::predicate::{Predicate, SizeAbove};
use tower_http::compression::{CompressionLayer, CompressionLevel, DefaultPredicate};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::config::Config;
use crate::error::ADMIN_REQUIRED;
use crate::metrics::Metrics;
use crate::model::Response as Envelope;
use crate::store::AnalyticsStore;
use crate::web;
pub use ingest::Limits;

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// Shared application state threaded through every handler.
#[derive(Debug, Clone)]
pub struct AppState {
    pub store: Arc<AnalyticsStore>,
    pub cfg: Arc<Config>,
    pub metrics: Metrics,
    pub limits: Arc<Limits>,
}

/// Gate for everything but ingest: `Authorization: Bearer <ADMIN_KEY>`, compared
/// in constant time. Without a configured key all requests are refused.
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
    state
        .metrics
        .note_request(&method, &route, response.status().as_u16());
    response
}

/// The `data` of the health check, for the API spec.
#[derive(utoipa::ToSchema)]
pub struct Health {
    pub status: String,
}

/// Liveness check against the database pool.
#[utoipa::path(
    get,
    path = "/health",
    tag = "health",
    responses(
        (status = 200, description = "Service healthy", body = Health),
        (status = 503, description = "Service degraded", body = Envelope)
    )
)]
pub async fn health(State(state): State<AppState>) -> Response {
    if state.store.is_healthy().await {
        (
            StatusCode::OK,
            Json(Envelope::ok(json!({ "status": "ok" }))),
        )
            .into_response()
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

/// One span per request, so every log line of a request carries its id. The
/// client can send the id, so its length is limited.
fn request_span<B>(req: &axum::http::Request<B>) -> tracing::Span {
    let id = req
        .headers()
        .get(&REQUEST_ID)
        .and_then(|id| id.to_str().ok())
        .and_then(|id| id.get(..id.len().min(64)))
        .unwrap_or_default();
    let route = req.extensions().get::<MatchedPath>();
    tracing::info_span!("request", id, route = route.map(MatchedPath::as_str))
}

/// Prometheus scrape endpoint. Needs the admin key: it shows how busy the
/// games are.
async fn metrics_endpoint(State(state): State<AppState>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        state.metrics.render(),
    )
        .into_response()
}

/// Lets games on other websites send events. A browser asks first, with an
/// `OPTIONS` request, whether the website and the headers are fine. This does
/// not keep anyone out: programs other than a browser never ask.
fn cors(origins: &[HeaderValue]) -> CorsLayer {
    let allowed = if origins.iter().any(|origin| origin == "*") {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(origins.iter().cloned())
    };
    CorsLayer::new()
        .allow_origin(allowed)
        .allow_methods([Method::POST])
        .allow_headers([header::CONTENT_TYPE, HeaderName::from_static("x-game-key")])
        .max_age(Duration::from_secs(24 * 60 * 60))
}

/// Builds the full application router.
pub fn router(state: AppState) -> axum::Router {
    let admin = axum::Router::new()
        .route("/games", get(games::list_games))
        .route("/stats", get(stats::get_stats))
        .route("/games/{game_id}/events", get(stats::latest_events))
        .route("/games/{game_id}/event-types", get(stats::event_types))
        .route(
            "/games/{game_id}/event-types/{event_type}",
            get(stats::event_detail),
        )
        .route("/games/{game_id}/keys", post(games::create_key))
        .route("/games/{game_id}/keys/{key}", delete(games::delete_key))
        .route_layer(from_fn_with_state(state.cfg.clone(), require_admin));
    let api = axum::Router::new()
        // Only here: other websites must never read, not even with the admin key.
        .route(
            "/events",
            post(ingest::ingest_events).layer(cors(&state.cfg.server.allowed_origins)),
        )
        .merge(admin)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::GATEWAY_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(TraceLayer::new_for_http().make_span_with(request_span))
        .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid));

    axum::Router::new()
        .route("/health", get(health))
        .route(
            "/metrics",
            get(metrics_endpoint).route_layer(from_fn_with_state(state.cfg.clone(), require_admin)),
        )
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
