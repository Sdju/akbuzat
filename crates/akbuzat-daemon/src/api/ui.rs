//! Operator browser session cookies (`/api/v1/session`), CSRF checks, and static Web UI serving.

use crate::api::Api;
use akbuzat_core::crypto::ct_eq;
use axum::{
    extract::{Path as AxumPath, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

const COOKIE_NAME: &str = "akbuzat_session";

fn host_without_port(host: &str) -> &str {
    let trimmed = host.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &trimmed[..=end + 1];
        }
        return trimmed;
    }
    trimmed.split(':').next().unwrap_or(trimmed)
}

fn allowed_ui_host(host: &str, configured_hosts: &HashSet<String>) -> bool {
    let normalized = host_without_port(host).to_ascii_lowercase();
    matches!(normalized.as_str(), "127.0.0.1" | "localhost" | "[::1]")
        || configured_hosts.contains(&normalized)
}

pub(crate) fn is_same_origin(headers: &HeaderMap, configured_hosts: &HashSet<String>) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if !allowed_ui_host(host, configured_hosts) {
        return false;
    }
    if headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == "cross-site")
    {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let Ok(url) = url::Url::parse(origin) else {
            return false;
        };
        let origin_host = match (url.host_str(), url.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_owned(),
            _ => return false,
        };
        if !origin_host.eq_ignore_ascii_case(host.trim()) {
            return false;
        }
    }
    true
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(text) = raw.to_str() else { continue };
        for part in text.split(';') {
            let Some((k, v)) = part.trim().split_once('=') else {
                continue;
            };
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

pub(crate) fn session_cookie_token(api: &Api, headers: &HeaderMap) -> Option<String> {
    let hosts = api.allowed_ui_hosts.read().unwrap();
    if !is_same_origin(headers, &hosts) {
        return None;
    }
    drop(hosts);
    let candidate = cookie_value(headers, COOKIE_NAME)?;
    ct_eq(candidate.as_bytes(), api.admin.as_bytes()).then(|| api.admin.clone())
}

fn is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

fn ui_dist_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("AKBUZAT_UI_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("apps/web/dist"));
    dir.canonicalize().ok().filter(|p| p.is_dir())
}

pub(crate) fn router(api: Arc<Api>) -> Router {
    Router::new()
        .route(
            "/api/v1/session",
            get(session_status)
                .post(session_login)
                .delete(session_logout),
        )
        .route("/", get(serve_index))
        .route("/{*path}", get(serve_static))
        .with_state(api)
}

async fn session_status(State(api): State<Arc<Api>>, headers: HeaderMap) -> Response {
    let authenticated = session_cookie_token(&api, &headers).is_some()
        || headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| ct_eq(t.as_bytes(), api.admin.as_bytes()));
    let runtime_dir = api
        .grants
        .dir()
        .parent()
        .map(|p| p.to_string_lossy().into_owned());
    let mut res = Json(json!({
        "authenticated": authenticated,
        "runtimeDir": runtime_dir,
    }))
    .into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn session_login(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !is_same_origin(&headers, &api.allowed_ui_hosts.read().unwrap()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(token) = body.get("token").and_then(Value::as_str) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !ct_eq(token.as_bytes(), api.admin.as_bytes()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let secure = if is_https(&headers) { "; Secure" } else { "" };
    let cookie = format!(
        "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/{secure}",
        api.admin
    );
    let mut res = Json(json!({"authenticated": true})).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, val);
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn session_logout(State(api): State<Arc<Api>>, headers: HeaderMap) -> Response {
    if !is_same_origin(&headers, &api.allowed_ui_hosts.read().unwrap()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let secure = if is_https(&headers) { "; Secure" } else { "" };
    let cookie = format!("{COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0{secure}");
    let mut res = Json(json!({"authenticated": false})).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, val);
    }
    res
}

async fn serve_index() -> Response {
    serve_path("")
}

async fn serve_static(AxumPath(path): AxumPath<String>) -> Response {
    if path.starts_with("api/") || path == "api" {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve_path(&path)
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json; charset=utf-8",
        Some("webmanifest") => "application/manifest+json; charset=utf-8",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn serve_path(rel: &str) -> Response {
    let Some(root) = ui_dist_dir() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "UI assets not built. Run `vp run build` in apps/web/ or set AKBUZAT_UI_DIR.",
        )
            .into_response();
    };
    let clean = rel.trim_start_matches('/');
    let requested = if clean.is_empty() {
        "index.html"
    } else {
        clean
    };
    if requested == "sw.js" || requested == "proxy.html" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let candidate = root.join(requested).canonicalize().ok();
    let target = match candidate {
        Some(ref p) if p.starts_with(&root) && p.is_file() => p.clone(),
        _ if !requested.contains('.') => {
            let fallback = if requested == "remote" || requested.starts_with("remote/") {
                root.join("remote.html")
            } else {
                root.join("index.html")
            };
            if fallback.is_file() {
                fallback
            } else {
                return StatusCode::NOT_FOUND.into_response();
            }
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match std::fs::read(&target) {
        Ok(bytes) => {
            let mut res = bytes.into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type(&target)),
            );
            res
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_and_host_policy_blocks_csrf() {
        let allowed: HashSet<String> = [
            "ui.ak.localhost".into(),
            "api.ak.localhost".into(),
            "panel.local".into(),
        ]
        .into_iter()
        .collect();

        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:4188".parse().unwrap());
        h.insert(header::ORIGIN, "http://127.0.0.1:4188".parse().unwrap());
        h.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(is_same_origin(&h, &allowed));

        let mut evil_origin = h.clone();
        evil_origin.insert(
            header::ORIGIN,
            "https://myide.ak.localhost:8443".parse().unwrap(),
        );
        assert!(!is_same_origin(&evil_origin, &allowed));

        let mut cross_site = h.clone();
        cross_site.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(!is_same_origin(&cross_site, &allowed));

        let mut evil_host = HeaderMap::new();
        evil_host.insert(header::HOST, "evil.example".parse().unwrap());
        assert!(!is_same_origin(&evil_host, &allowed));

        let mut ui_host = HeaderMap::new();
        ui_host.insert(header::HOST, "ui.ak.localhost:8443".parse().unwrap());
        ui_host.insert(
            header::ORIGIN,
            "https://ui.ak.localhost:8443".parse().unwrap(),
        );
        assert!(is_same_origin(&ui_host, &allowed));

        let mut custom_ui = HeaderMap::new();
        custom_ui.insert(header::HOST, "panel.local:8443".parse().unwrap());
        custom_ui.insert(header::ORIGIN, "https://panel.local:8443".parse().unwrap());
        assert!(is_same_origin(&custom_ui, &allowed));
    }
}
