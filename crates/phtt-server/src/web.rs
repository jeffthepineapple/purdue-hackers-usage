use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
    X_FRAME_OPTIONS,
};
use axum::http::{HeaderValue, Method, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::error::ApiError;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: https://id.purduehackers.com https://*.public.blob.vercel-storage.com; \
    connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
    frame-ancestors 'none'";

const PLACEHOLDER: &[u8] = b"<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<title>Purdue Hackers Usage</title></head><body><h1>Purdue Hackers Usage</h1>\
<p>This build does not bundle the dashboard. The API is running.</p></body></html>\n";

pub async fn healthz() -> Json<Value> {
    Json(json!({ "ok": true }))
}

fn asset(path: &str) -> Option<&'static [u8]> {
    embedded::ASSETS
        .iter()
        .find(|(name, _)| *name == path)
        .map(|(_, bytes)| *bytes)
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt" | "sh" | "ps1") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Serves the embedded dashboard. Extensionless paths get `index.html` so client-side routes work.
pub async fn fallback(method: Method, uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let api = ["api/", "auth/", "oauth/"]
        .iter()
        .any(|p| path.starts_with(p));
    if api || !matches!(method, Method::GET | Method::HEAD) {
        return ApiError::not_found().into_response();
    }
    let page_route = path.is_empty() || !path.rsplit('/').next().unwrap_or("").contains('.');
    // `/u/ada` is one page for every member. It reads the handle from its own address.
    let page = match path.strip_prefix("u/") {
        Some(_) => "user.html".to_owned(),
        None => format!("{path}.html"),
    };
    let file = asset(path)
        .filter(|_| !path.is_empty())
        .map(|bytes| (path, bytes));
    // `/me` serves `me.html`, so each page gets a real URL. Other page routes fall back to the home page.
    let sibling = || asset(&page).map(|bytes| (page.as_str(), bytes));
    let home = || ("index.html", asset("index.html").unwrap_or(PLACEHOLDER));
    let Some((name, bytes)) = file
        .or_else(|| sibling().filter(|_| page_route && !path.is_empty()))
        .or_else(|| page_route.then(home))
    else {
        return ApiError::not_found().into_response();
    };
    (
        [
            (CONTENT_TYPE, content_type(name)),
            (CACHE_CONTROL, "no-cache"),
        ],
        bytes,
    )
        .into_response()
}

/// Applied to every response. CORS is never enabled, so browsers keep the API same-origin.
pub async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_cover_dashboard_files() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(
            content_type("assets/app.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
