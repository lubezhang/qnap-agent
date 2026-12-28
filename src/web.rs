//! Static Web/PWA asset hosting via `rust-embed` (zero runtime Node dependency on NAS).

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "web/dist/"]
struct WebAssets;

pub async fn serve_static(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    let path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if let Some(file) = WebAssets::get(path) {
        return asset_response(path, file.data.into_owned());
    }

    // Never SPA-fallback unknown `/api/*` paths
    if path.starts_with("api/") {
        return (StatusCode::NOT_FOUND, "API route not found").into_response();
    }

    // SPA fallback to index.html
    match WebAssets::get("index.html") {
        Some(index) => asset_response("index.html", index.data.into_owned()),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Frontend assets not built. Run `pnpm --dir web build`.",
        )
            .into_response(),
    }
}

fn asset_response(path: &str, bytes: Vec<u8>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        bytes,
    )
        .into_response()
}
