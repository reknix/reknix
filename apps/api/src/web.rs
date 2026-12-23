//! Serves the dashboard from inside the binary. The build already holds
//! compressed copies, so a request costs no compression and no disk.

use std::borrow::Cow;

use axum::body::{Body, Bytes};
use axum::extract::Path;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::{EmbeddedFile, RustEmbed};

/// The built dashboard (`make build-web`). Missing in a plain `cargo build`.
#[derive(RustEmbed)]
#[folder = "../web/build"]
#[allow_missing = true]
struct Dashboard;

/// Placeholder page used until the dashboard is built.
#[derive(RustEmbed)]
#[folder = "web/static"]
struct Placeholder;

fn find(path: &str) -> Option<EmbeddedFile> {
    Dashboard::get(path).or_else(|| Placeholder::get(path))
}

pub async fn index(headers: HeaderMap) -> Response {
    serve("index.html", &headers)
}

/// A file, or a page of the dashboard: `/events` is `events.html`.
pub async fn raw(Path(path): Path<String>, headers: HeaderMap) -> Response {
    if find(&path).is_some() {
        serve(&path, &headers)
    } else {
        serve(&format!("{path}.html"), &headers)
    }
}

fn serve(path: &str, request: &HeaderMap) -> Response {
    let Some(plain) = find(path) else {
        return (StatusCode::NOT_FOUND, "404 page not found\n").into_response();
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(mime_for(path)),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));

    if path.starts_with("_app/immutable/") {
        // The name changes with the content, so a browser never has to ask again.
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    } else {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        let hash: String = plain.metadata.sha256_hash()[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        // Weak: the compressed copy is not byte for byte the same.
        let etag = format!("W/\"{hash}\"");
        let known = request
            .get(header::IF_NONE_MATCH)
            .is_some_and(|value| value.as_bytes() == etag.as_bytes());
        if let Ok(etag) = HeaderValue::from_str(&etag) {
            headers.insert(header::ETAG, etag);
        }
        if known {
            return (StatusCode::NOT_MODIFIED, headers).into_response();
        }
    }

    let accepted = request
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    for (encoding, ending) in [("br", "br"), ("gzip", "gz")] {
        let accepts = accepted
            .split(',')
            .any(|item| item.split(';').next().unwrap_or("").trim() == encoding);
        if accepts && let Some(file) = find(&format!("{path}.{ending}")) {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
            return (headers, body(file)).into_response();
        }
    }
    (headers, body(plain)).into_response()
}

/// Points at the bytes inside the binary instead of copying them.
fn body(file: EmbeddedFile) -> Body {
    match file.data {
        Cow::Borrowed(bytes) => Body::from(Bytes::from_static(bytes)),
        Cow::Owned(bytes) => Body::from(bytes),
    }
}

fn mime_for(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_checked_again_and_answers_304_when_unchanged() {
        let first = serve("index.html", &HeaderMap::new());
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(first.headers()[header::CACHE_CONTROL], "no-cache");
        let mut again = HeaderMap::new();
        again.insert(header::IF_NONE_MATCH, first.headers()[header::ETAG].clone());
        assert_eq!(
            serve("index.html", &again).status(),
            StatusCode::NOT_MODIFIED
        );
        assert_eq!(
            serve("missing.html", &again).status(),
            StatusCode::NOT_FOUND
        );
    }
}
