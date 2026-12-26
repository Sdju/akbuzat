//! Caddy `forward_auth` handler controlling cold-start navigation policy.

use crate::runtime::process::Registry;
use akbuzat_core::crypto::ct_eq;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Extension, Router,
};

pub fn router(registry: Registry, secret: String) -> Router {
    Router::new()
        .route("/check/{id}", get(check))
        .layer(Extension(secret))
        .with_state(registry)
}

pub fn is_direct_navigation(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-method")
        .is_some_and(|v| v == "GET")
        && headers
            .get("sec-fetch-mode")
            .is_some_and(|v| v == "navigate")
        && headers
            .get("sec-fetch-dest")
            .is_some_and(|v| v == "document")
        && headers
            .get("sec-fetch-site")
            .is_some_and(|v| v == "none" || v == "same-origin")
        && !headers.contains_key("sec-purpose")
        && !headers.contains_key("purpose")
}

async fn check(
    State(reg): State<Registry>,
    Path(id): Path<String>,
    Extension(secret): Extension<String>,
    headers: HeaderMap,
) -> StatusCode {
    if !secret.is_empty()
        && headers
            .get("x-akbuzat-auth")
            .is_none_or(|v| !ct_eq(v.as_bytes(), secret.as_bytes()))
    {
        return StatusCode::FORBIDDEN;
    }
    if !reg.read().unwrap().contains_key(&id) {
        return StatusCode::NOT_FOUND;
    }
    // A cancelled browser request must not interrupt a transition halfway.
    tokio::spawn(async move {
        match crate::runtime::process::ensure_with_deps(&reg, &id, is_direct_navigation(&headers))
            .await
        {
            Ok(true) => StatusCode::NO_CONTENT,
            Ok(false) => StatusCode::FORBIDDEN,
            Err(e) => {
                eprintln!("{id}: {e}");
                StatusCode::SERVICE_UNAVAILABLE
            }
        }
    })
    .await
    .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_document_get_can_start() {
        let mut h = HeaderMap::new();
        for (name, value) in [
            ("x-forwarded-method", "GET"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-site", "none"),
            ("sec-fetch-dest", "document"),
        ] {
            h.insert(name, value.parse().unwrap());
        }
        assert!(is_direct_navigation(&h));
        for (name, value) in [
            ("sec-purpose", "prefetch"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-dest", "iframe"),
            ("x-forwarded-method", "POST"),
        ] {
            let mut other = h.clone();
            other.insert(name, value.parse().unwrap());
            assert!(!is_direct_navigation(&other));
        }
    }
}
