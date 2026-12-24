use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::error::ApiError;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

macro_rules! csp {
    ($more:literal) => {
        concat!(
            "default-src 'self'; script-src 'self'; style-src 'self'; ",
            "img-src 'self' data: https://id.purduehackers.com https://*.public.blob.vercel-storage.com; ",
            "connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'",
            $more
        )
    };
}
const CSP: &str = csp!("; frame-ancestors 'none'");
/// Without `frame-ancestors`, any page may frame it, a local file included.
const EMBED_CSP: &str = csp!("");

/// The page behind `/embed/...`. It reads public data without the session and has nothing to press
/// but links, so framing it cannot trick a signed-in member into anything.
const EMBED_PAGE: &str = "frame.html";

/// Marks a response that other sites may frame.
#[derive(Clone)]
struct Framable;

const PLACEHOLDER: &[u8] = b"<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<title>Purdue Hackers Usage</title></head><body><h1>Purdue Hackers Usage</h1>\
<p>This build does not bundle the dashboard. The API is running.</p></body></html>\n";

pub async fn healthz() -> Json<Value> {
    Json(json!({ "ok": true }))
}

/// An embedded file and its entity tag.
type Asset = (&'static [u8], &'static str);

fn asset(path: &str) -> Option<Asset> {
    embedded::ASSETS
        .iter()
        .find(|(name, _, _)| *name == path)
        .map(|(_, bytes, tag)| (*bytes, *tag))
}

/// Fonts and pictures are reused for 30 days without asking. Pages, scripts and styles are kept
/// too, but checked on each use so a deploy shows up at once.
fn cache_control(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("woff2" | "svg" | "jpg" | "jpeg" | "png" | "webp" | "ico") => {
            "public, max-age=2592000"
        }
        _ => "no-cache",
    }
}

fn has_current_copy(headers: &HeaderMap, tag: &str) -> bool {
    // A weak comparison: a proxy may add or drop the `W/`.
    let opaque = |t: &str| t.trim().trim_start_matches("W/").to_owned();
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|seen| seen.trim() == "*" || opaque(seen) == opaque(tag))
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
pub async fn fallback(method: Method, uri: Uri, headers: HeaderMap) -> Response {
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
        None if path.starts_with("embed/") => EMBED_PAGE.to_owned(),
        None => format!("{path}.html"),
    };
    let file = asset(path)
        .filter(|_| !path.is_empty())
        .map(|found| (path, found));
    // `/me` serves `me.html`, so each page gets a real URL. Other page routes fall back to the home page.
    let sibling = || asset(&page).map(|found| (page.as_str(), found));
    let home = || {
        (
            "index.html",
            asset("index.html").unwrap_or((PLACEHOLDER, "W/\"placeholder\"")),
        )
    };
    let Some((name, (bytes, tag))) = file
        .or_else(|| sibling().filter(|_| page_route && !path.is_empty()))
        .or_else(|| page_route.then(home))
    else {
        return ApiError::not_found().into_response();
    };
    let caching = [(CACHE_CONTROL, cache_control(name)), (ETAG, tag)];
    let mut res = if has_current_copy(&headers, tag) {
        (StatusCode::NOT_MODIFIED, caching).into_response()
    } else {
        (caching, [(CONTENT_TYPE, content_type(name))], bytes).into_response()
    };
    if name == EMBED_PAGE {
        res.extensions_mut().insert(Framable);
    }
    res
}

/// Applied to every response. Only the embed page may be framed. CORS is never enabled, so browsers keep the API same-origin.
pub async fn security_headers(mut res: Response) -> Response {
    let framable = res.extensions().get::<Framable>().is_some();
    let h = res.headers_mut();
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if !framable {
        h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    let csp = if framable { EMBED_CSP } else { CSP };
    h.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(csp));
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

    #[test]
    fn only_fonts_and_pictures_skip_revalidation() {
        assert_eq!(cache_control("fonts/a.woff2"), "public, max-age=2592000");
        assert_eq!(cache_control("home.js"), "no-cache");
        assert_eq!(cache_control("index.html"), "no-cache");
    }

    #[test]
    fn a_matching_tag_counts_with_or_without_the_weak_mark() {
        let mut headers = HeaderMap::new();
        assert!(!has_current_copy(&headers, "W/\"a\""));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("\"b\", \"a\""));
        assert!(has_current_copy(&headers, "W/\"a\""));
        assert!(!has_current_copy(&headers, "W/\"c\""));
    }
}
