//! Helpers for implementing Akbuzat HTTP and STDIO service providers.

use crate::error::{rpc_code, SdkError, SdkResult};
use akbuzat_core::crypto::ct_eq;
use serde_json::{json, Value};
use std::{collections::HashMap, future::Future, pin::Pin, sync::Arc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type HandlerFn = Arc<dyn Fn(Value) -> BoxFuture<'static, SdkResult<Value>> + Send + Sync>;

/// Constant-time verification of `Authorization: Bearer <AKBUZAT_SERVICE_TOKEN>`.
pub fn verify_service_token(
    authorization_header: Option<&str>,
    expected_token: Option<&str>,
) -> bool {
    let Some(expected) = expected_token.filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(raw) = authorization_header else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    ct_eq(provided.as_bytes(), expected.as_bytes())
}

/// Verifies `Authorization` header against the current process's `AKBUZAT_SERVICE_TOKEN`.
pub fn verify_env_service_token(authorization_header: Option<&str>) -> bool {
    let expected = std::env::var("AKBUZAT_SERVICE_TOKEN").ok();
    verify_service_token(authorization_header, expected.as_deref())
}

/// Framework-agnostic HTTP response produced by [`ServiceRouter::handle_http`].
#[derive(Debug, Clone)]
pub struct ServiceHttpResponse {
    pub status: u16,
    pub body: Option<String>,
}

/// JSON-RPC 2.0 router for Akbuzat HTTP and STDIO service providers.
#[derive(Clone, Default)]
pub struct ServiceRouter {
    methods: HashMap<String, HandlerFn>,
    service_token: Option<String>,
    max_body_bytes: usize,
    allow_unauthenticated: bool,
}

impl ServiceRouter {
    pub fn new() -> Self {
        Self {
            methods: HashMap::new(),
            service_token: std::env::var("AKBUZAT_SERVICE_TOKEN").ok(),
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            allow_unauthenticated: false,
        }
    }

    /// Overrides the expected `AKBUZAT_SERVICE_TOKEN`.
    pub fn with_service_token(mut self, token: impl Into<String>) -> Self {
        self.service_token = Some(token.into());
        self
    }

    /// Sets the maximum accepted request body size in bytes (default: 1 MiB).
    pub fn with_max_body_bytes(mut self, limit: usize) -> Self {
        self.max_body_bytes = limit;
        self
    }

    /// Disables Bearer token verification (for local unit tests only).
    pub fn allow_unauthenticated(mut self) -> Self {
        self.allow_unauthenticated = true;
        self
    }

    /// Registers an asynchronous JSON-RPC method handler.
    pub fn method<F, Fut>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = SdkResult<Value>> + Send + 'static,
    {
        self.methods.insert(
            name.into(),
            Arc::new(move |params| Box::pin(handler(params))),
        );
        self
    }

    /// Checks Bearer authentication against the configured service token.
    pub fn check_auth(&self, authorization_header: Option<&str>) -> bool {
        if self.allow_unauthenticated {
            return true;
        }
        verify_service_token(authorization_header, self.service_token.as_deref())
    }

    /// Dispatches a raw JSON-RPC 2.0 payload string into `(http_status, response_json)`.
    pub async fn dispatch_json(&self, raw: &str) -> (u16, Value) {
        let Ok(payload) = serde_json::from_str::<Value>(raw) else {
            return (
                400,
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": rpc_code::PARSE_ERROR, "message": "parse error" }
                }),
            );
        };
        let Some(obj) = payload.as_object() else {
            return (
                400,
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": rpc_code::INVALID_REQUEST, "message": "invalid request" }
                }),
            );
        };

        let id = obj.get("id").cloned().unwrap_or(Value::Null);
        let valid_id = id.is_null() || id.is_number() || id.is_string();
        let method = obj.get("method").and_then(Value::as_str);
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || !valid_id
            || method.is_none()
        {
            return (
                400,
                json!({
                    "jsonrpc": "2.0",
                    "id": if valid_id { id } else { Value::Null },
                    "error": { "code": rpc_code::INVALID_REQUEST, "message": "invalid request" }
                }),
            );
        }
        let method = method.unwrap();

        let Some(handler) = self.methods.get(method) else {
            return (
                200,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": rpc_code::METHOD_NOT_FOUND, "message": "method not found" }
                }),
            );
        };

        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
        if !params.is_object() {
            return (
                200,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": rpc_code::INVALID_PARAMS, "message": "invalid params" }
                }),
            );
        }

        match handler(params).await {
            Ok(result) => (200, json!({ "jsonrpc": "2.0", "id": id, "result": result })),
            Err(SdkError::Rpc { code, message, .. }) => (
                200,
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
            ),
            Err(err) => (
                200,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": rpc_code::SERVICE_FAILED, "message": err.to_string() }
                }),
            ),
        }
    }

    /// Handles an incoming HTTP service request (for Axum, Actix, Warp, Hyper, etc.).
    pub async fn handle_http(
        &self,
        http_method: &str,
        authorization_header: Option<&str>,
        body: &[u8],
    ) -> ServiceHttpResponse {
        if !http_method.eq_ignore_ascii_case("POST") {
            return ServiceHttpResponse {
                status: 405,
                body: None,
            };
        }
        if !self.check_auth(authorization_header) {
            return ServiceHttpResponse {
                status: 403,
                body: None,
            };
        }
        if body.len() > self.max_body_bytes {
            return ServiceHttpResponse {
                status: 413,
                body: None,
            };
        }
        let Ok(raw) = std::str::from_utf8(body) else {
            return ServiceHttpResponse {
                status: 400,
                body: Some(
                    json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": rpc_code::PARSE_ERROR, "message": "parse error" }
                    })
                    .to_string(),
                ),
            };
        };
        let (status, resp) = self.dispatch_json(raw).await;
        ServiceHttpResponse {
            status,
            body: Some(resp.to_string()),
        }
    }

    /// Executes a single-invocation STDIO service against custom async reader/writer streams.
    pub async fn run_stdio_with<R, W>(&self, reader: R, mut writer: W) -> SdkResult<Value>
    where
        R: tokio::io::AsyncRead + Unpin,
        W: tokio::io::AsyncWrite + Unpin,
    {
        let mut buf = Vec::new();
        reader
            .take((self.max_body_bytes + 1) as u64)
            .read_to_end(&mut buf)
            .await?;
        let response = if buf.len() > self.max_body_bytes {
            json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": rpc_code::INVALID_REQUEST, "message": "request too large" }
            })
        } else {
            let raw = String::from_utf8_lossy(&buf);
            self.dispatch_json(raw.trim()).await.1
        };
        writer.write_all(format!("{response}\n").as_bytes()).await?;
        writer.flush().await?;
        Ok(response)
    }

    /// Executes a single-invocation STDIO service reading from process `stdin` and writing to `stdout`.
    pub async fn run_stdio(&self) -> SdkResult<Value> {
        self.run_stdio_with(tokio::io::stdin(), tokio::io::stdout())
            .await
    }
}
