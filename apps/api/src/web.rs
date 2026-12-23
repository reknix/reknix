//! Embedded single-file web dashboard, mirroring the Go embed setup
//! (web/ui.go). Completely static, served by `rust-embed`.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

/// The built dashboard (`make build-web`). Missing in a plain `cargo build`.
#[derive(RustEmbed)]
#[folder = "../web/build"]
#[allow_missing = true]
struct Dashboard;

/// Placeholder page used until the dashboard is built.
#[derive(RustEmbed)]
#[folder = "web/static"]
struct Placeholder;

struct Assets;

impl Assets {
    fn get(path: &str) -> Option<rust_embed::EmbeddedFile> {
        Dashboard::get(path).or_else(|| Placeholder::get(path))
    }
}

/// Serves the embedded dashboard. `/` maps to `index.html`; any other path is
/// served verbatim from the embedded tree (falling back to `index.html` like
/// the Go `http.FileServer` does for directory roots) or 404.
pub async fn index() -> Response {
    let path = "index.html";
    match Assets::get(path) {
        Some(file) => content_type_response(path, file.data.as_ref()).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "404 page not found\n",
        )
            .into_response(),
    }
}

/// Serves an embedded file at the requested path.
pub async fn raw(path: axum::extract::Path<String>) -> Response {
    let file = Assets::get(&path);
    if let Some(file) = file.filter(|f| !f.data.is_empty()) {
        return content_type_response(&path, file.data.as_ref()).into_response();
    }
    (
        StatusCode::NOT_FOUND,
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "404 page not found\n",
    )
        .into_response()
}

fn content_type_response(path: &str, data: &[u8]) -> Response {
    let content_type = mime_for(path);
    (
        [(axum::http::header::CONTENT_TYPE, content_type)],
        data.to_vec(),
    )
        .into_response()
}

fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "html" => "text/html; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}