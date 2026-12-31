//! End-to-end encrypted HTTP, static-site, and WebSocket upstream proxy for remote Hub clients.

use crate::{
    api::Api,
    config::{AppRuntime, Transport},
    runtime::process::ensure_with_deps,
    state::session::SharedSession,
};
use akbuzat_core::{
    id::valid_id,
    mux::{
        FrameKind, HttpRequestHead, HttpResponseHead, MuxFrame, WsClosePayload, WsOpenRequest,
        WsOpenResponse, DEFAULT_CHUNK_SIZE, FLAG_FIN,
    },
    peer::Grant,
    permissions::app_proxy_scope,
};
use akbuzat_tunnel::channel::{connect_local_ws, ws_close_message, WsMessage};
use futures_util::{SinkExt, StreamExt};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
#[cfg(unix)]
use tokio::io::AsyncWriteExt;
use tokio::{io::AsyncReadExt, sync::mpsc, time::timeout};

const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_REQUEST_HEADERS: usize = 128;
const MAX_REQUEST_PATH_LEN: usize = 8192;
const REMOTE_ACTIVITY_TTL_SECS: u64 = 120;
#[cfg_attr(not(unix), allow(dead_code))]
const UPSTREAM_READ_TIMEOUT: Duration = Duration::from_secs(120);

struct ProxyCallGuard {
    session: SharedSession,
    token: Option<String>,
}

impl ProxyCallGuard {
    fn acquire(session: SharedSession) -> Self {
        let token = {
            let mut s = session.lock().unwrap();
            s.calls = s.calls.saturating_add(1);
            s.touch_remote(REMOTE_ACTIVITY_TTL_SECS);
            s.token.clone()
        };
        Self { session, token }
    }

    fn touch(&self) {
        let mut s = self.session.lock().unwrap();
        if s.token == self.token {
            s.touch_remote(REMOTE_ACTIVITY_TTL_SECS);
        }
    }
}

impl Drop for ProxyCallGuard {
    fn drop(&mut self) {
        let mut s = self.session.lock().unwrap();
        if s.token == self.token {
            s.calls = s.calls.saturating_sub(1);
            s.touch_remote(REMOTE_ACTIVITY_TTL_SECS);
        }
    }
}

async fn send_frame(tx: &mpsc::Sender<Vec<u8>>, frame: MuxFrame) -> bool {
    let Ok(raw) = frame.encode() else {
        return false;
    };
    tx.send(raw).await.is_ok()
}

pub(crate) async fn send_error_response(
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    status: u16,
    message: &str,
) {
    let body = message.as_bytes().to_vec();
    let head = HttpResponseHead {
        status,
        headers: vec![
            (
                "content-type".to_owned(),
                "text/plain; charset=utf-8".to_owned(),
            ),
            ("content-length".to_owned(), body.len().to_string()),
            ("cache-control".to_owned(), "no-store".to_owned()),
        ],
    };
    if let Ok(frame) = MuxFrame::json(FrameKind::HttpResHead, stream_id, &head) {
        let _ = send_frame(tx, frame).await;
    }
    if !body.is_empty() {
        let _ = send_frame(tx, MuxFrame::new(FrameKind::HttpResBody, stream_id, body)).await;
    }
    let _ = send_frame(tx, MuxFrame::new(FrameKind::HttpResEnd, stream_id, vec![])).await;
}

fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn validate_http_method(raw: &str) -> Result<reqwest::Method, &'static str> {
    if raw.is_empty() || raw.len() > 16 {
        return Err("invalid HTTP method");
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'_')
    {
        return Err("invalid HTTP method");
    }
    reqwest::Method::from_bytes(raw.as_bytes()).map_err(|_| "invalid HTTP method")
}

fn validate_request_path(raw: &str) -> Result<String, &'static str> {
    if raw.len() > MAX_REQUEST_PATH_LEN {
        return Err("request path too long");
    }
    if raw.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err("invalid characters in request path");
    }
    if raw.starts_with('/') {
        Ok(raw.to_owned())
    } else {
        Ok(format!("/{raw}"))
    }
}

fn validate_request_headers(
    headers: &[(String, String)],
) -> Result<Vec<(String, String)>, &'static str> {
    if headers.len() > MAX_REQUEST_HEADERS {
        return Err("too many request headers");
    }
    let mut validated = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if is_hop_by_hop_header(&lower)
            || lower == "host"
            || lower == "accept-encoding"
            || lower == "content-length"
        {
            continue;
        }
        if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err()
            || reqwest::header::HeaderValue::from_str(value).is_err()
        {
            return Err("invalid request header");
        }
        validated.push((name.clone(), value.clone()));
    }
    Ok(validated)
}

/// Strips any `Domain=` attribute from `Set-Cookie` headers so cookies stay host-only
/// on the isolated app subdomain and cannot be tossed onto the parent Hub domain.
fn sanitize_set_cookie(raw: &str) -> String {
    raw.split(';')
        .filter(|part| {
            let trimmed = part.trim();
            !trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("domain"))
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Rewrites absolute redirects pointing at the local upstream (`127.0.0.1:<port>`,
/// `localhost:<port>`, or `<host_header>`) into root-relative paths so they stay
/// inside the app's E2E proxy subdomain.
fn rewrite_local_location(value: &str, port: Option<u16>, host_header: &str) -> String {
    let Ok(parsed) = url::Url::parse(value) else {
        return value.to_owned();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return value.to_owned();
    }
    let host_only = host_header.split(':').next().unwrap_or(host_header);
    let matches_host_header = parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case(host_only));
    let matches_loopback = port.is_some_and(|p| {
        parsed.port_or_known_default() == Some(p)
            && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
    });
    if !(matches_host_header || matches_loopback) {
        return value.to_owned();
    }
    let mut rel = parsed.path().to_owned();
    if let Some(q) = parsed.query() {
        rel.push('?');
        rel.push_str(q);
    }
    if let Some(frag) = parsed.fragment() {
        rel.push('#');
        rel.push_str(frag);
    }
    rel
}

fn sanitize_response_header(
    key: &str,
    value: &str,
    port: Option<u16>,
    host_header: &str,
) -> Option<(String, String)> {
    if is_hop_by_hop_header(key) {
        return None;
    }
    let lower = key.to_ascii_lowercase();
    let final_val = if lower == "set-cookie" {
        sanitize_set_cookie(value)
    } else if lower == "location" {
        rewrite_local_location(value, port, host_header)
    } else {
        value.to_owned()
    };
    Some((lower, final_val))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn mime_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("pdf") => "application/pdf",
        Some("webmanifest") => "application/manifest+json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

enum ResolvedTarget {
    Static {
        root: PathBuf,
        spa: bool,
        index: String,
    },
    Tcp {
        port: u16,
        host_header: String,
        guard: ProxyCallGuard,
    },
    #[cfg(unix)]
    Unix {
        socket: PathBuf,
        host_header: String,
        guard: ProxyCallGuard,
    },
}

async fn resolve_target(api: &Arc<Api>, app_id: &str) -> Result<ResolvedTarget, (u16, String)> {
    let instance = api
        .reg
        .read()
        .unwrap()
        .get(app_id)
        .cloned()
        .ok_or_else(|| (404, format!("unknown application '{app_id}'")))?;

    let (runtime, transport, static_info) = {
        let guard = instance.lock().await;
        let base_dir = api
            .control
            .as_ref()
            .and_then(|c| c.config_path.canonicalize().ok())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let static_info = guard.app.resolved_static_config().and_then(|cfg| {
            guard
                .app
                .resolved_static_root_from(&base_dir)
                .map(|root| (root, cfg.spa, cfg.index))
        });
        (
            guard.app.runtime,
            guard.app.resolved_transport(),
            static_info,
        )
    };

    if runtime == AppRuntime::Static {
        let Some((root, spa, index)) = static_info else {
            return Err((500, "static root not configured".into()));
        };
        return Ok(ResolvedTarget::Static { root, spa, index });
    }

    if transport == Transport::None {
        return Err((502, "application has no HTTP endpoint".into()));
    }

    let needs_start = {
        let mut guard = instance.lock().await;
        let running = guard.running();
        if !running {
            guard.reset_restart_state();
        }
        !running
    };
    if needs_start {
        ensure_with_deps(&api.reg, app_id, true)
            .await
            .map_err(|e| (502, format!("failed to start application '{app_id}': {e}")))?;
        let mut guard = instance.lock().await;
        guard.background();
    }

    let guard = instance.lock().await;
    let call_guard = ProxyCallGuard::acquire(guard.session.clone());
    let host_header = guard
        .domains
        .as_ref()
        .map(|d| d.healthcheck_host_header())
        .unwrap_or_else(|| "localhost".to_owned());

    if let Some(port) = guard.tcp_port() {
        return Ok(ResolvedTarget::Tcp {
            port,
            host_header,
            guard: call_guard,
        });
    }
    #[cfg(unix)]
    if let Some(socket) = guard.unix_socket_path() {
        return Ok(ResolvedTarget::Unix {
            socket,
            host_header,
            guard: call_guard,
        });
    }
    Err((502, "application endpoint unavailable".into()))
}

pub(crate) enum HttpBodyChunk {
    Data(Vec<u8>),
    End,
    Abort,
}

// Each jar belongs to one ephemeral app grant, including all its reconnects.
struct SessionCookies {
    jar: Arc<reqwest::cookie::Jar>,
    url: reqwest::Url,
}

impl SessionCookies {
    fn new(jar: Option<Arc<reqwest::cookie::Jar>>, path: &str) -> Option<Self> {
        Some(Self {
            jar: jar?,
            url: reqwest::Url::parse(&format!("https://app.invalid{path}")).ok()?,
        })
    }

    fn attach(&self, headers: &mut Vec<(String, String)>) {
        use reqwest::cookie::CookieStore;
        headers.retain(|(k, _)| !k.eq_ignore_ascii_case("cookie"));
        if let Some(value) = self.jar.cookies(&self.url) {
            if let Ok(value) = value.to_str() {
                headers.push(("cookie".into(), value.to_owned()));
            }
        }
    }

    fn store(&self, headers: &mut Vec<(String, String)>) {
        headers.retain(|(key, value)| {
            if key != "set-cookie" {
                return true;
            }
            self.jar.add_cookie_str(value, &self.url);
            false
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_http_stream(
    jar: Option<Arc<reqwest::cookie::Jar>>,
    api: Arc<Api>,
    grant: Grant,
    client_id: String,
    stream_id: u32,
    head: HttpRequestHead,
    mut body_rx: Option<mpsc::Receiver<HttpBodyChunk>>,
    tx: mpsc::Sender<Vec<u8>>,
) {
    if !valid_id(&head.app) || !grant.permissions.contains(&app_proxy_scope(&head.app)) {
        eprintln!(
            "remote client={client_id} proxy_http app={} status=denied",
            head.app
        );
        send_error_response(
            &tx,
            stream_id,
            403,
            "permission denied (apps.proxy required)",
        )
        .await;
        return;
    }

    let method = match validate_http_method(&head.method) {
        Ok(m) => m,
        Err(msg) => {
            send_error_response(&tx, stream_id, 400, msg).await;
            return;
        }
    };
    let clean_path = match validate_request_path(&head.path) {
        Ok(p) => p,
        Err(msg) => {
            send_error_response(&tx, stream_id, 400, msg).await;
            return;
        }
    };
    let mut clean_headers = match validate_request_headers(&head.headers) {
        Ok(h) => h,
        Err(msg) => {
            send_error_response(&tx, stream_id, 400, msg).await;
            return;
        }
    };

    clean_headers.push(("accept-encoding".into(), "identity".into()));
    let cookies = SessionCookies::new(jar.filter(|_| head.use_cookies), &clean_path);

    // Collect request body (up to MAX_REQUEST_BODY_BYTES) if present.
    let mut req_body = Vec::new();
    if head.has_body {
        if let Some(rx) = body_rx.as_mut() {
            while let Some(chunk) = rx.recv().await {
                match chunk {
                    HttpBodyChunk::Data(bytes) => {
                        if req_body.len() + bytes.len() > MAX_REQUEST_BODY_BYTES {
                            send_error_response(&tx, stream_id, 413, "request body too large")
                                .await;
                            return;
                        }
                        req_body.extend_from_slice(&bytes);
                    }
                    HttpBodyChunk::End => break,
                    HttpBodyChunk::Abort => return,
                }
            }
        }
    }

    let target = match resolve_target(&api, &head.app).await {
        Ok(t) => t,
        Err((status, msg)) => {
            send_error_response(&tx, stream_id, status, &msg).await;
            return;
        }
    };

    if let Some(store) = &cookies {
        store.attach(&mut clean_headers);
    }
    match target {
        ResolvedTarget::Static { root, spa, index } => {
            serve_static_file(&tx, stream_id, &method, &clean_path, &root, spa, &index).await;
        }
        ResolvedTarget::Tcp {
            port,
            host_header,
            guard,
        } => {
            proxy_tcp_http(
                &api,
                &tx,
                stream_id,
                method,
                &clean_path,
                &clean_headers,
                cookies,
                req_body,
                port,
                &host_header,
                guard,
            )
            .await;
        }
        #[cfg(unix)]
        ResolvedTarget::Unix {
            socket,
            host_header,
            guard,
        } => {
            proxy_unix_http(
                &tx,
                stream_id,
                &method,
                &clean_path,
                &clean_headers,
                cookies,
                req_body,
                &socket,
                &host_header,
                guard,
            )
            .await;
        }
    }
}

async fn serve_static_file(
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    method: &reqwest::Method,
    clean_path: &str,
    root: &Path,
    spa: bool,
    index: &str,
) {
    if *method != reqwest::Method::GET && *method != reqwest::Method::HEAD {
        send_error_response(tx, stream_id, 405, "method not allowed").await;
        return;
    }
    let Ok(canonical_root) = root.canonicalize() else {
        send_error_response(tx, stream_id, 500, "static directory missing").await;
        return;
    };
    let raw_path = clean_path.split('?').next().unwrap_or("/");
    let decoded = percent_decode(raw_path);
    let trimmed = decoded.trim_start_matches('/');
    let rel = if trimmed.is_empty() { index } else { trimmed };

    let mut candidate = canonical_root.join(rel);
    if candidate.is_dir() {
        candidate = candidate.join(index);
    }
    let resolved = match candidate.canonicalize() {
        Ok(p) if p.starts_with(&canonical_root) && p.is_file() => Some(p),
        _ if spa => canonical_root
            .join(index)
            .canonicalize()
            .ok()
            .filter(|p| p.starts_with(&canonical_root) && p.is_file()),
        _ => None,
    };

    let Some(file_path) = resolved else {
        send_error_response(tx, stream_id, 404, "not found").await;
        return;
    };

    let Ok(mut file) = tokio::fs::File::open(&file_path).await else {
        send_error_response(tx, stream_id, 500, "failed to open file").await;
        return;
    };
    let len = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let res_head = HttpResponseHead {
        status: 200,
        headers: vec![
            (
                "content-type".to_owned(),
                mime_type_for_path(&file_path).to_owned(),
            ),
            ("content-length".to_owned(), len.to_string()),
        ],
    };
    let Ok(head_frame) = MuxFrame::json(FrameKind::HttpResHead, stream_id, &res_head) else {
        return;
    };
    if !send_frame(tx, head_frame).await {
        return;
    }
    if *method != reqwest::Method::HEAD {
        let mut buf = vec![0u8; DEFAULT_CHUNK_SIZE];
        loop {
            match file.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if !send_frame(
                        tx,
                        MuxFrame::new(FrameKind::HttpResBody, stream_id, buf[..n].to_vec()),
                    )
                    .await
                    {
                        return;
                    }
                }
                Err(e) => {
                    let _ = send_frame(
                        tx,
                        MuxFrame::new(FrameKind::HttpAbort, stream_id, e.to_string().into_bytes()),
                    )
                    .await;
                    return;
                }
            }
        }
    }
    let _ = send_frame(tx, MuxFrame::new(FrameKind::HttpResEnd, stream_id, vec![])).await;
}

#[allow(clippy::too_many_arguments)]
async fn proxy_tcp_http(
    api: &Arc<Api>,
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    method: reqwest::Method,
    clean_path: &str,
    clean_headers: &[(String, String)],
    cookies: Option<SessionCookies>,
    req_body: Vec<u8>,
    port: u16,
    host_header: &str,
    guard: ProxyCallGuard,
) {
    let url = format!("http://127.0.0.1:{port}{clean_path}");
    let mut builder = api.client.request(method.clone(), &url);
    for (name, value) in clean_headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    builder = builder
        .header("host", host_header)
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-for", "127.0.0.1");
    if !req_body.is_empty() {
        builder = builder.body(req_body);
    }

    let mut response = match timeout(Duration::from_secs(60), builder.send()).await {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => {
            send_error_response(tx, stream_id, 502, &format!("upstream error: {e}")).await;
            return;
        }
        Err(_) => {
            send_error_response(tx, stream_id, 504, "upstream timeout").await;
            return;
        }
    };

    let status = response.status().as_u16();
    let mut headers = Vec::new();
    for (name, value) in response.headers() {
        if let Ok(val) = value.to_str() {
            if let Some(pair) =
                sanitize_response_header(name.as_str(), val, Some(port), host_header)
            {
                headers.push(pair);
            }
        }
    }
    if let Some(store) = cookies {
        store.store(&mut headers);
    }
    let res_head = HttpResponseHead { status, headers };
    let Ok(head_frame) = MuxFrame::json(FrameKind::HttpResHead, stream_id, &res_head) else {
        return;
    };
    if !send_frame(tx, head_frame).await {
        return;
    }

    let no_body = method == reqwest::Method::HEAD || matches!(status, 204 | 205 | 304);
    if !no_body {
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    guard.touch();
                    for slice in chunk.chunks(DEFAULT_CHUNK_SIZE) {
                        if !send_frame(
                            tx,
                            MuxFrame::new(FrameKind::HttpResBody, stream_id, slice.to_vec()),
                        )
                        .await
                        {
                            return;
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = send_frame(
                        tx,
                        MuxFrame::new(FrameKind::HttpAbort, stream_id, e.to_string().into_bytes()),
                    )
                    .await;
                    return;
                }
            }
        }
    }
    let _ = send_frame(tx, MuxFrame::new(FrameKind::HttpResEnd, stream_id, vec![])).await;
}

#[cfg(unix)]
struct BufferedStream<R> {
    reader: R,
    buf: Vec<u8>,
}

#[cfg(unix)]
impl<R: tokio::io::AsyncRead + Unpin> BufferedStream<R> {
    fn new(reader: R, initial: Vec<u8>) -> Self {
        Self {
            reader,
            buf: initial,
        }
    }

    async fn read_line_crlf(&mut self, max_len: usize) -> std::io::Result<Option<String>> {
        let mut tmp = [0u8; 4096];
        loop {
            if let Some(pos) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.buf[..pos]).into_owned();
                self.buf.drain(..pos + 2);
                return Ok(Some(line));
            }
            if self.buf.len() > max_len {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "chunk header line too long",
                ));
            }
            let n = match timeout(UPSTREAM_READ_TIMEOUT, self.reader.read(&mut tmp)).await {
                Ok(res) => res?,
                Err(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "upstream read timeout",
                    ))
                }
            };
            if n == 0 {
                return Ok(None);
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
    }

    async fn read_exact_chunks<F, Fut>(
        &mut self,
        mut remaining: usize,
        mut on_chunk: F,
    ) -> std::io::Result<bool>
    where
        F: FnMut(Vec<u8>) -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        while remaining > 0 {
            if !self.buf.is_empty() {
                let take = remaining.min(self.buf.len()).min(DEFAULT_CHUNK_SIZE);
                let chunk: Vec<u8> = self.buf.drain(..take).collect();
                remaining -= take;
                if !on_chunk(chunk).await {
                    return Ok(false);
                }
                continue;
            }
            let to_read = remaining.min(DEFAULT_CHUNK_SIZE);
            let mut tmp = vec![0u8; to_read];
            let n = match timeout(UPSTREAM_READ_TIMEOUT, self.reader.read(&mut tmp)).await {
                Ok(res) => res?,
                Err(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "upstream read timeout",
                    ))
                }
            };
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated chunked body",
                ));
            }
            tmp.truncate(n);
            remaining -= n;
            if !on_chunk(tmp).await {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn consume_crlf(&mut self) -> std::io::Result<()> {
        let mut tmp = [0u8; 2];
        while self.buf.len() < 2 {
            let n = match timeout(UPSTREAM_READ_TIMEOUT, self.reader.read(&mut tmp)).await {
                Ok(res) => res?,
                Err(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "upstream read timeout",
                    ))
                }
            };
            if n == 0 {
                return Ok(());
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
        if self.buf.starts_with(b"\r\n") {
            self.buf.drain(..2);
        }
        Ok(())
    }
}

#[cfg(unix)]
async fn stream_chunked_body<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    leftover: Vec<u8>,
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    on_activity: impl Fn(),
) -> std::io::Result<bool> {
    let mut buffered = BufferedStream::new(reader, leftover);
    loop {
        let Some(size_line) = buffered.read_line_crlf(1024).await? else {
            break;
        };
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let len = usize::from_str_radix(size_hex, 16).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size")
        })?;
        if len == 0 {
            break;
        }
        let ok = buffered
            .read_exact_chunks(len, |chunk| {
                on_activity();
                async move {
                    send_frame(tx, MuxFrame::new(FrameKind::HttpResBody, stream_id, chunk)).await
                }
            })
            .await?;
        if !ok {
            return Ok(false);
        }
        buffered.consume_crlf().await?;
    }
    Ok(true)
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
async fn proxy_unix_http(
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    method: &reqwest::Method,
    clean_path: &str,
    clean_headers: &[(String, String)],
    cookies: Option<SessionCookies>,
    req_body: Vec<u8>,
    socket: &Path,
    host_header: &str,
    guard: ProxyCallGuard,
) {
    let mut stream = match timeout(
        Duration::from_secs(10),
        tokio::net::UnixStream::connect(socket),
    )
    .await
    {
        Ok(Ok(s)) => s,
        _ => {
            send_error_response(tx, stream_id, 502, "failed to connect to unix upstream").await;
            return;
        }
    };

    let mut raw_req = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nX-Forwarded-Proto: https\r\n",
        method.as_str(),
        clean_path,
        host_header
    );
    for (name, value) in clean_headers {
        raw_req.push_str(&format!("{name}: {value}\r\n"));
    }
    if !req_body.is_empty() {
        raw_req.push_str(&format!("Content-Length: {}\r\n", req_body.len()));
    }
    raw_req.push_str("\r\n");

    if stream.write_all(raw_req.as_bytes()).await.is_err()
        || (!req_body.is_empty() && stream.write_all(&req_body).await.is_err())
    {
        send_error_response(
            tx,
            stream_id,
            502,
            "failed writing request to unix upstream",
        )
        .await;
        return;
    }

    // Read headers up to \r\n\r\n (max 64 KiB).
    let mut header_buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match timeout(Duration::from_secs(60), stream.read(&mut tmp)).await {
            Ok(Ok(0)) => {
                send_error_response(tx, stream_id, 502, "unix upstream closed before headers")
                    .await;
                return;
            }
            Ok(Ok(n)) => {
                header_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = header_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                if header_buf.len() > 65_536 {
                    send_error_response(tx, stream_id, 502, "upstream headers too large").await;
                    return;
                }
            }
            _ => {
                send_error_response(tx, stream_id, 504, "unix upstream header timeout").await;
                return;
            }
        }
    };

    let head_str = String::from_utf8_lossy(&header_buf[..header_end]);
    let mut lines = head_str.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(502);
    let mut headers = Vec::new();
    let mut is_chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
            if let Some(pair) = sanitize_response_header(key, val, None, host_header) {
                headers.push(pair);
            }
        }
    }

    if let Some(store) = cookies {
        store.store(&mut headers);
    }
    let res_head = HttpResponseHead { status, headers };
    let Ok(head_frame) = MuxFrame::json(FrameKind::HttpResHead, stream_id, &res_head) else {
        return;
    };
    if !send_frame(tx, head_frame).await {
        return;
    }

    let no_body = *method == reqwest::Method::HEAD || matches!(status, 204 | 205 | 304);
    if !no_body {
        let leftover = header_buf[header_end + 4..].to_vec();
        if is_chunked {
            match stream_chunked_body(stream, leftover, tx, stream_id, || guard.touch()).await {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    let _ = send_frame(
                        tx,
                        MuxFrame::new(FrameKind::HttpAbort, stream_id, e.to_string().into_bytes()),
                    )
                    .await;
                    return;
                }
            }
        } else {
            for slice in leftover.chunks(DEFAULT_CHUNK_SIZE) {
                if !send_frame(
                    tx,
                    MuxFrame::new(FrameKind::HttpResBody, stream_id, slice.to_vec()),
                )
                .await
                {
                    return;
                }
            }
            let mut buf = vec![0u8; DEFAULT_CHUNK_SIZE];
            loop {
                match timeout(UPSTREAM_READ_TIMEOUT, stream.read(&mut buf)).await {
                    Ok(Ok(0)) => break,
                    Ok(Ok(n)) => {
                        guard.touch();
                        if !send_frame(
                            tx,
                            MuxFrame::new(FrameKind::HttpResBody, stream_id, buf[..n].to_vec()),
                        )
                        .await
                        {
                            return;
                        }
                    }
                    Ok(Err(e)) => {
                        let _ = send_frame(
                            tx,
                            MuxFrame::new(
                                FrameKind::HttpAbort,
                                stream_id,
                                e.to_string().into_bytes(),
                            ),
                        )
                        .await;
                        return;
                    }
                    Err(_) => {
                        let _ = send_frame(
                            tx,
                            MuxFrame::new(
                                FrameKind::HttpAbort,
                                stream_id,
                                b"upstream read timeout".to_vec(),
                            ),
                        )
                        .await;
                        return;
                    }
                }
            }
        }
    }
    let _ = send_frame(tx, MuxFrame::new(FrameKind::HttpResEnd, stream_id, vec![])).await;
}

pub(crate) enum WsClientFrame {
    Text { data: Vec<u8>, fin: bool },
    Binary { data: Vec<u8>, fin: bool },
    Close { code: u16, reason: String },
}

pub(crate) async fn send_ws_close(
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    code: u16,
    reason: &str,
) {
    let payload = WsClosePayload {
        code,
        reason: reason.to_owned(),
    };
    if let Ok(frame) = MuxFrame::json(FrameKind::WsClose, stream_id, &payload) {
        let _ = send_frame(tx, frame).await;
    }
}

async fn send_ws_fragmented(
    tx: &mpsc::Sender<Vec<u8>>,
    stream_id: u32,
    kind: FrameKind,
    data: &[u8],
) -> bool {
    if data.is_empty() {
        return send_frame(tx, MuxFrame::with_flags(kind, stream_id, FLAG_FIN, vec![])).await;
    }
    let total = data.len();
    let mut offset = 0;
    while offset < total {
        let end = (offset + DEFAULT_CHUNK_SIZE).min(total);
        let flags = if end == total { FLAG_FIN } else { 0 };
        if !send_frame(
            tx,
            MuxFrame::with_flags(kind, stream_id, flags, data[offset..end].to_vec()),
        )
        .await
        {
            return false;
        }
        offset = end;
    }
    true
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_ws_stream(
    jar: Option<Arc<reqwest::cookie::Jar>>,
    api: Arc<Api>,
    grant: Grant,
    client_id: String,
    stream_id: u32,
    mut open: WsOpenRequest,
    mut client_rx: mpsc::Receiver<WsClientFrame>,
    tx: mpsc::Sender<Vec<u8>>,
) {
    if !valid_id(&open.app) || !grant.permissions.contains(&app_proxy_scope(&open.app)) {
        eprintln!(
            "remote client={client_id} proxy_ws app={} status=denied",
            open.app
        );
        send_ws_close(&tx, stream_id, 1008, "permission denied").await;
        return;
    }

    let clean_path = match validate_request_path(&open.path) {
        Ok(p) => p,
        Err(msg) => {
            send_ws_close(&tx, stream_id, 1002, msg).await;
            return;
        }
    };

    let target = match resolve_target(&api, &open.app).await {
        Ok(t) => t,
        Err((_, msg)) => {
            send_ws_close(&tx, stream_id, 1011, &msg).await;
            return;
        }
    };

    let (port, host_header, guard) = match target {
        ResolvedTarget::Tcp {
            port,
            host_header,
            guard,
        } => (port, host_header, guard),
        _ => {
            send_ws_close(
                &tx,
                stream_id,
                1003,
                "WebSocket proxy requires TCP application",
            )
            .await;
            return;
        }
    };

    if let Some(store) = SessionCookies::new(jar, &clean_path) {
        store.attach(&mut open.headers);
    }
    let ws_url = format!("ws://127.0.0.1:{port}{clean_path}");
    let (mut upstream, negotiated) =
        match connect_local_ws(&ws_url, &open.headers, &open.protocols, Some(&host_header)).await {
            Ok(pair) => pair,
            Err(e) => {
                send_ws_close(&tx, stream_id, 1011, &format!("upstream ws error: {e}")).await;
                return;
            }
        };

    let ok_payload = WsOpenResponse {
        protocol: negotiated,
    };
    let Ok(ok_frame) = MuxFrame::json(FrameKind::WsOpenOk, stream_id, &ok_payload) else {
        return;
    };
    if !send_frame(&tx, ok_frame).await {
        return;
    }

    let mut reasm_text: Vec<u8> = Vec::new();
    let mut reasm_bin: Vec<u8> = Vec::new();

    loop {
        tokio::select! {
            incoming = client_rx.recv() => {
                match incoming {
                    Some(WsClientFrame::Text { data, fin }) => {
                        guard.touch();
                        if reasm_text.len() + data.len() > MAX_WS_MESSAGE_BYTES {
                            let _ = upstream.send(ws_close_message(1009, "message too big".into())).await;
                            send_ws_close(&tx, stream_id, 1009, "message too big").await;
                            break;
                        }
                        reasm_text.extend_from_slice(&data);
                        if fin {
                            let bytes = std::mem::take(&mut reasm_text);
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            if upstream.send(WsMessage::Text(text.into())).await.is_err() {
                                send_ws_close(&tx, stream_id, 1011, "upstream send failed").await;
                                break;
                            }
                        }
                    }
                    Some(WsClientFrame::Binary { data, fin }) => {
                        guard.touch();
                        if reasm_bin.len() + data.len() > MAX_WS_MESSAGE_BYTES {
                            let _ = upstream.send(ws_close_message(1009, "message too big".into())).await;
                            send_ws_close(&tx, stream_id, 1009, "message too big").await;
                            break;
                        }
                        reasm_bin.extend_from_slice(&data);
                        if fin {
                            let bytes = std::mem::take(&mut reasm_bin);
                            if upstream.send(WsMessage::Binary(bytes.into())).await.is_err() {
                                send_ws_close(&tx, stream_id, 1011, "upstream send failed").await;
                                break;
                            }
                        }
                    }
                    Some(WsClientFrame::Close { code, reason }) => {
                        let _ = upstream.send(ws_close_message(code, reason)).await;
                        break;
                    }
                    None => {
                        let _ = upstream.close(None).await;
                        break;
                    }
                }
            }
            upstream_msg = upstream.next() => {
                match upstream_msg {
                    Some(Ok(WsMessage::Text(text))) => {
                        guard.touch();
                        if !send_ws_fragmented(&tx, stream_id, FrameKind::WsText, text.as_bytes()).await {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        guard.touch();
                        if !send_ws_fragmented(&tx, stream_id, FrameKind::WsBinary, &bytes).await {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => continue,
                    Some(Ok(WsMessage::Close(frame))) => {
                        let (code, reason) = frame
                            .map(|f| (u16::from(f.code), f.reason.to_string()))
                            .unwrap_or((1000, String::new()));
                        send_ws_close(&tx, stream_id, code, &reason).await;
                        break;
                    }
                    _ => {
                        send_ws_close(&tx, stream_id, 1006, "upstream closed").await;
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_respect_session_path_and_logout() {
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let login = SessionCookies::new(Some(jar.clone()), "/login").unwrap();
        let app = SessionCookies::new(Some(jar.clone()), "/app/ws").unwrap();
        let other = SessionCookies::new(Some(Arc::default()), "/app/ws").unwrap();
        let mut headers = vec![(
            "set-cookie".into(),
            "sid=1; Path=/app; Secure; HttpOnly".into(),
        )];
        login.store(&mut headers);
        assert!(headers.is_empty());
        app.attach(&mut headers);
        assert_eq!(headers[0].1, "sid=1");
        other.attach(&mut headers);
        assert!(headers.is_empty());
        login.attach(&mut headers);
        assert!(headers.is_empty());
        login.store(&mut vec![(
            "set-cookie".into(),
            "sid=; Path=/app; Max-Age=0".into(),
        )]);
        app.attach(&mut headers);
        assert!(headers.is_empty());
    }

    #[test]
    fn validates_method_path_and_headers_against_crlf_injection() {
        assert!(validate_http_method("GET").is_ok());
        assert!(validate_http_method("GET\r\nEvil: 1").is_err());
        assert!(validate_request_path("/api/items?a=1").is_ok());
        assert!(validate_request_path("/ok\r\nX-Injected: 1").is_err());
        assert!(validate_request_path("/bad path").is_err());
        assert!(validate_request_headers(&[("X-Ok".into(), "val".into())]).is_ok());
        assert!(validate_request_headers(&[("X-Bad\r\n".into(), "val".into())]).is_err());
        assert!(validate_request_headers(&[("X-Ok".into(), "val\r\nEvil: 1".into())]).is_err());
    }

    #[test]
    fn sanitizes_set_cookie_domain_and_rewrites_local_location() {
        assert_eq!(
            sanitize_set_cookie("sid=abc; Path=/; Domain=.hub.example.com; HttpOnly"),
            "sid=abc; Path=/; HttpOnly"
        );
        assert_eq!(
            rewrite_local_location(
                "http://127.0.0.1:4180/login?next=/",
                Some(4180),
                "myide.ak.localhost"
            ),
            "/login?next=/"
        );
        assert_eq!(
            rewrite_local_location(
                "https://myide.ak.localhost:8443/dash#top",
                Some(4180),
                "myide.ak.localhost:8443"
            ),
            "/dash#top"
        );
        assert_eq!(
            rewrite_local_location(
                "https://oauth.example.com/auth",
                Some(4180),
                "myide.ak.localhost"
            ),
            "https://oauth.example.com/auth"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streams_chunked_unix_body_incrementally() {
        let (tx, mut rx) = mpsc::channel(16);
        let wire = b"5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\n".to_vec();
        let ok = stream_chunked_body(&[][..], wire, &tx, 7, || {})
            .await
            .unwrap();
        assert!(ok);
        drop(tx);
        let mut out = Vec::new();
        while let Some(raw) = rx.recv().await {
            let frame = MuxFrame::decode(&raw).unwrap();
            assert_eq!(frame.kind, FrameKind::HttpResBody);
            assert_eq!(frame.stream_id, 7);
            out.extend_from_slice(&frame.payload);
        }
        assert_eq!(out, b"hello world");
    }
}
