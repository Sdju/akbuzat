//! Grant directory watcher, Hub connection status tracking, ephemeral per-app proxy grants,
//! and v1/v2 Noise KK session server.

use crate::{
    api::{
        remote_proxy::{
            handle_http_stream, handle_ws_stream, send_error_response, send_ws_close,
            HttpBodyChunk, WsClientFrame,
        },
        Api, Caller, Principal,
    },
    config::Transport,
};
use akbuzat_core::{
    crypto::{decode_hex_key, generate_keypair, token},
    id::valid_id,
    mux::{
        FrameKind, HttpRequestHead, MuxFrame, WsClosePayload, WsOpenRequest, FLAG_FIN, MUX_VERSION,
    },
    peer::{Grant, Peer},
    permissions::{app_proxy_scope, remote_event_subscribe_scope, OPERATOR_SOURCE},
    rpc::{
        event_notification, find_method, required_string, response_envelope,
        validate_method_params, Reply, INTERNAL_ERROR, INVALID_PARAMS, PERMISSION_DENIED,
        UNKNOWN_APP,
    },
    Result,
};
use akbuzat_tunnel::{Channel, GrantStore};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, watch},
    task::{AbortHandle, JoinHandle, JoinSet},
    time::{sleep, timeout},
};

const MAX_CONCURRENT_SESSIONS: usize = 8;
const MAX_EPHEMERAL_CONCURRENT_SESSIONS: usize = 4;
const MAX_EPHEMERAL_PER_CLIENT: usize = 16;
const EPHEMERAL_SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
const MAX_CONCURRENT_HTTP_STREAMS: usize = 64;
const MAX_CONCURRENT_WS_STREAMS: usize = 32;
const MUX_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClientStatus {
    pub state: String,
    pub active_sessions: usize,
    pub last_connected_at_ms: Option<u64>,
    pub last_error: Option<String>,
}

impl Default for RemoteClientStatus {
    fn default() -> Self {
        Self {
            state: "connecting".into(),
            active_sessions: 0,
            last_connected_at_ms: None,
            last_error: None,
        }
    }
}

pub(crate) struct EphemeralProxyHandle {
    cancel: watch::Sender<bool>,
    task: JoinHandle<()>,
    expires_at: Instant,
}

impl EphemeralProxyHandle {
    fn terminate(&self) {
        let _ = self.cancel.send(true);
        self.task.abort();
    }

    fn is_live(&self) -> bool {
        !self.task.is_finished() && Instant::now() < self.expires_at
    }
}

impl Drop for EphemeralProxyHandle {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn update_status(api: &Api, client_id: &str, f: impl FnOnce(&mut RemoteClientStatus)) {
    let mut map = api.remote_status.write().unwrap();
    let entry = map.entry(client_id.to_owned()).or_default();
    f(entry);
}

fn remove_status(api: &Api, client_id: &str) {
    api.remote_status.write().unwrap().remove(client_id);
}

fn revoke_ephemeral_for_client(api: &Api, client_id: &str) {
    if let Some(handles) = api.ephemeral_proxies.write().unwrap().remove(client_id) {
        for handle in handles {
            handle.terminate();
        }
    }
}

// Changes fail closed, including unreadable or malformed grants. Dropping a
// connector's cancel channel & JoinSet also terminates all active sessions and
// ephemeral per-app proxy grants spawned by that client.
pub(crate) async fn watch(store: GrantStore, api: Arc<Api>) {
    let mut running: HashMap<PathBuf, (String, Grant, watch::Sender<bool>, JoinHandle<()>)> =
        HashMap::new();
    loop {
        running.retain(|path, (id, grant, cancel, task)| {
            if task.is_finished() || GrantStore::read_path(path).as_ref() != Some(grant) {
                let _ = cancel.send(true);
                task.abort();
                revoke_ephemeral_for_client(&api, id);
                remove_status(&api, id);
                false
            } else {
                true
            }
        });
        if let Ok(entries) = fs::read_dir(store.dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if running.contains_key(&path) {
                    continue;
                }
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !valid_id(&id) {
                    continue;
                }
                if let Some(grant) = GrantStore::read_path(&path) {
                    update_status(&api, &id, |st| {
                        st.state = "connecting".into();
                        st.last_error = None;
                    });
                    let (cancel_tx, cancel_rx) = watch::channel(false);
                    let task =
                        tokio::spawn(connect(api.clone(), id.clone(), grant.clone(), cancel_rx));
                    running.insert(path, (id, grant, cancel_tx, task));
                }
            }
        }
        sleep(Duration::from_millis(250)).await;
    }
}

async fn connect(
    api: Arc<Api>,
    client_id: String,
    grant: Grant,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut sessions = JoinSet::new();
    let active_counter = Arc::new(AtomicUsize::new(0));
    let mut last_logged_error: Option<String> = None;

    loop {
        if *cancel_rx.borrow() {
            break;
        }
        while sessions.try_join_next().is_some() {}
        let active_count = active_counter.load(Ordering::SeqCst);
        update_status(&api, &client_id, |st| {
            st.active_sessions = active_count;
            if active_count > 0 {
                st.state = "connected".into();
            }
        });
        if active_count >= MAX_CONCURRENT_SESSIONS {
            tokio::select! {
                _ = sessions.join_next() => {}
                _ = cancel_rx.changed() => break,
            }
            continue;
        }
        let hub_token = api.hub_config.read().unwrap().resolved_token();
        let ws = tokio::select! {
            res = Channel::connect_listener(&grant, hub_token.as_deref()) => match res {
                Ok(ws) => {
                    if last_logged_error.take().is_some() {
                        eprintln!(
                            "remote client={client_id} hub={} status=listening",
                            grant.peer.hub
                        );
                    }
                    update_status(&api, &client_id, |st| {
                        st.last_error = None;
                        st.active_sessions = active_counter.load(Ordering::SeqCst);
                        if st.active_sessions == 0 {
                            st.state = "listening".into();
                        }
                    });
                    ws
                }
                Err(err) => {
                    let msg = err.to_string();
                    if last_logged_error.as_deref() != Some(msg.as_str()) {
                        eprintln!(
                            "remote client={client_id} hub={} error={msg}",
                            grant.peer.hub
                        );
                        last_logged_error = Some(msg.clone());
                    }
                    update_status(&api, &client_id, |st| {
                        st.last_error = Some(msg);
                        if active_counter.load(Ordering::SeqCst) == 0 {
                            st.state = "error".into();
                        }
                    });
                    tokio::select! {
                        _ = sleep(Duration::from_millis(1000)) => continue,
                        _ = cancel_rx.changed() => break,
                    }
                }
            },
            _ = cancel_rx.changed() => break,
        };

        let accepted = tokio::select! {
            res = Channel::accept_listener(ws, &grant) => res,
            _ = cancel_rx.changed() => break,
        };
        match accepted {
            Ok(channel) => {
                let api_c = api.clone();
                let cid = client_id.clone();
                let grant_c = grant.clone();
                let cancel_c = cancel_rx.clone();
                let counter_c = active_counter.clone();
                let now_active = counter_c.fetch_add(1, Ordering::SeqCst) + 1;
                update_status(&api, &client_id, |st| {
                    st.state = "connected".into();
                    st.active_sessions = now_active;
                    st.last_connected_at_ms = Some(now_ms());
                    st.last_error = None;
                });
                sessions.spawn(async move {
                    let _ = serve(
                        api_c.clone(),
                        cid.clone(),
                        grant_c,
                        channel,
                        SessionKind::Operator,
                        cancel_c,
                    )
                    .await;
                    let remaining = counter_c.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
                    update_status(&api_c, &cid, |st| {
                        st.active_sessions = remaining;
                        if remaining == 0 && st.last_error.is_none() {
                            st.state = "listening".into();
                        }
                    });
                });
            }
            Err(_) => {
                // Hub keepalive closed or peer failed handshake; re-listen shortly.
                tokio::select! {
                    _ = sleep(Duration::from_millis(200)) => {}
                    _ = cancel_rx.changed() => break,
                }
            }
        }
    }
    sessions.abort_all();
}

fn connect_ephemeral(
    api: Arc<Api>,
    parent_client_id: String,
    app_id: String,
    grant: Grant,
    expires_at: Instant,
    mut cancel_rx: watch::Receiver<bool>,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let mut sessions = JoinSet::new();
        let cookies = Arc::new(reqwest::cookie::Jar::default());
        let label = format!("{parent_client_id}:proxy:{app_id}");
        loop {
            if *cancel_rx.borrow() || Instant::now() >= expires_at {
                break;
            }
            while sessions.try_join_next().is_some() {}
            if sessions.len() >= MAX_EPHEMERAL_CONCURRENT_SESSIONS {
                tokio::select! {
                    _ = sessions.join_next() => {}
                    _ = cancel_rx.changed() => break,
                    _ = tokio::time::sleep_until(expires_at.into()) => break,
                }
                continue;
            }
            let hub_token = api.hub_config.read().unwrap().resolved_token();
            let ws = tokio::select! {
                res = Channel::connect_listener(&grant, hub_token.as_deref()) => match res {
                    Ok(ws) => ws,
                    Err(_) => {
                        tokio::select! {
                            _ = sleep(Duration::from_millis(1000)) => continue,
                            _ = cancel_rx.changed() => break,
                            _ = tokio::time::sleep_until(expires_at.into()) => break,
                        }
                    }
                },
                _ = cancel_rx.changed() => break,
                _ = tokio::time::sleep_until(expires_at.into()) => break,
            };
            let accepted = tokio::select! {
                res = Channel::accept_listener(ws, &grant) => res,
                _ = cancel_rx.changed() => break,
                _ = tokio::time::sleep_until(expires_at.into()) => break,
            };
            match accepted {
                Ok(channel) => {
                    let api_c = api.clone();
                    let label_c = label.clone();
                    let jar = cookies.clone();
                    let grant_c = grant.clone();
                    let cancel_c = cancel_rx.clone();
                    sessions.spawn(async move {
                        let _ = serve(
                            api_c,
                            label_c,
                            grant_c,
                            channel,
                            SessionKind::Proxy(jar),
                            cancel_c,
                        )
                        .await;
                    });
                }
                Err(_) => {
                    tokio::select! {
                        _ = sleep(Duration::from_millis(200)) => {}
                        _ = cancel_rx.changed() => break,
                        _ = tokio::time::sleep_until(expires_at.into()) => break,
                    }
                }
            }
        }
        sessions.abort_all();
    })
}

/// Mints a short-lived, single-app Noise KK proxy grant scoped exclusively to `apps.proxy.<app>`.
async fn create_ephemeral_proxy_session(
    api: &Arc<Api>,
    parent_client_id: &str,
    parent_grant: &Grant,
    params: &Value,
) -> Reply {
    validate_method_params("proxy.session.create", params)?;
    let app_id = required_string(params, "app")?;
    let pub_hex = required_string(params, "publicKey")?;
    if !valid_id(app_id) {
        return Err(INVALID_PARAMS);
    }
    if !parent_grant.permissions.contains(&app_proxy_scope(app_id)) {
        return Err(PERMISSION_DENIED);
    }
    let client_pub = decode_hex_key(pub_hex).map_err(|_| INVALID_PARAMS)?;

    let instance = api
        .reg
        .read()
        .unwrap()
        .get(app_id)
        .cloned()
        .ok_or(UNKNOWN_APP)?;
    {
        let guard = instance.lock().await;
        if guard.app.resolved_transport() == Transport::None {
            return Err(INVALID_PARAMS);
        }
    }

    let route = token().map_err(|_| INTERNAL_ERROR)?;
    let (server_priv, _) = generate_keypair().map_err(|_| INTERNAL_ERROR)?;
    let ephemeral_grant = Grant {
        peer: Peer {
            hub: parent_grant.peer.hub.clone(),
            route,
            public: client_pub,
        },
        private: server_priv,
        permissions: vec![app_proxy_scope(app_id)],
    };
    let invitation = ephemeral_grant.invitation();
    let expires_at = Instant::now() + EPHEMERAL_SESSION_TTL;
    let expires_at_ms = now_ms().saturating_add(EPHEMERAL_SESSION_TTL.as_millis() as u64);

    let (cancel_tx, cancel_rx) = watch::channel(false);
    let task = tokio::spawn(connect_ephemeral(
        api.clone(),
        parent_client_id.to_owned(),
        app_id.to_owned(),
        ephemeral_grant,
        expires_at,
        cancel_rx,
    ));

    {
        let mut map = api.ephemeral_proxies.write().unwrap();
        let list = map.entry(parent_client_id.to_owned()).or_default();
        list.retain(|entry| entry.is_live());
        while list.len() >= MAX_EPHEMERAL_PER_CLIENT {
            let evicted = list.remove(0);
            evicted.terminate();
        }
        list.push(EphemeralProxyHandle {
            cancel: cancel_tx,
            task,
            expires_at,
        });
    }

    Ok(json!({
        "app": app_id,
        "invitation": invitation,
        "expiresAtMs": expires_at_ms,
    }))
}

enum SessionKind {
    Operator,
    Proxy(Arc<reqwest::cookie::Jar>),
}

async fn serve(
    api: Arc<Api>,
    client_id: String,
    grant: Grant,
    mut channel: Channel,
    kind: SessionKind,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<()> {
    let first = tokio::select! {
        res = timeout(Duration::from_secs(10), channel.recv_raw()) => res??,
        _ = cancel_rx.changed() => return Err("revoked".into()),
    };
    if *cancel_rx.borrow() {
        return Err("revoked".into());
    }
    if first.first() == Some(&MUX_VERSION) {
        return serve_mux(api, client_id, grant, channel, first, kind, cancel_rx).await;
    }
    if matches!(kind, SessionKind::Proxy(_)) {
        return Err("ephemeral proxy session requires mux v2".into());
    }
    serve_v1(api, client_id, grant, channel, first, cancel_rx).await
}

/// Legacy v1 single-command JSON-RPC session (used by CLI `akbuzat remote ...`).
async fn serve_v1(
    api: Arc<Api>,
    client: String,
    grant: Grant,
    mut channel: Channel,
    first_raw: Vec<u8>,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<()> {
    let request: Value = serde_json::from_slice(&first_raw)?;
    let method = request["method"].as_str().ok_or("expected method")?;
    if request["jsonrpc"] != "2.0" || request["id"] != 1 {
        return Err("invalid request".into());
    }
    let params = &request["params"];
    let audit = |status: &str| {
        let method_name = find_method(method).map_or("unknown", |m| m.0);
        eprintln!("remote client={client} method={method_name} status={status}");
    };
    let ephemeral_token = token()?;
    let response = |reply| response_envelope(&request["id"], reply);
    if method == "events.subscribe" {
        let topic = params["topic"].as_str().ok_or("expected topic")?;
        let source = params["source"].as_str().unwrap_or(OPERATOR_SOURCE);
        if !(source == OPERATOR_SOURCE || valid_id(source))
            || !grant
                .permissions
                .contains(&remote_event_subscribe_scope(source, topic))
        {
            audit("denied");
            return channel.send(&response(Err(PERMISSION_DENIED))).await;
        }
        audit("subscribed");
        let mut events = api.events.subscribe();
        channel.send(&response(Ok(json!(true)))).await?;
        loop {
            let event = tokio::select! {
                _ = channel.recv_raw() => return Ok(()),
                _ = cancel_rx.changed() => return Err("revoked".into()),
                event = events.recv() => event?,
            };
            if event["topic"] == topic
                && event["source"].as_str().unwrap_or(OPERATOR_SOURCE) == source
            {
                if *cancel_rx.borrow() {
                    return Err("revoked".into());
                }
                channel.send(&event_notification(&event)).await?;
            }
        }
    }
    if method == "proxy.session.create" {
        let result = create_ephemeral_proxy_session(&api, &client, &grant, params).await;
        audit(if result.is_ok() { "ok" } else { "denied" });
        if !*cancel_rx.borrow() {
            channel.send(&response(result)).await?;
        }
        return Ok(());
    }
    // Allow accepted process transitions to finish even on disconnect.
    let method = method.to_owned();
    let params = params.clone();
    let permissions = grant.permissions.clone();
    let result = tokio::spawn(async move {
        let caller = Caller {
            principal: Principal::Remote,
            token: &ephemeral_token,
            permissions,
        };
        api.dispatch(&caller, &method, &params).await
    })
    .await?;
    audit(match &result {
        Ok(_) => "ok",
        Err(e) if *e == PERMISSION_DENIED => "denied",
        Err(_) => "failed",
    });
    if !*cancel_rx.borrow() {
        channel.send(&response(result)).await?;
    }
    Ok(())
}

enum StreamDone {
    Http(u32),
    Ws(u32),
}

/// Multiplexed v2 E2E session supporting concurrent RPC, event streams, HTTP proxy, and WebSockets.
async fn serve_mux(
    api: Arc<Api>,
    client: String,
    grant: Grant,
    channel: Channel,
    first_raw: Vec<u8>,
    kind: SessionKind,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<()> {
    let cookies = match &kind {
        SessionKind::Operator => None,
        SessionKind::Proxy(jar) => Some(jar),
    };
    let (outbound_tx, outbound_rx) = mpsc::channel::<Vec<u8>>(256);
    let (inbound_tx, mut inbound_rx) = mpsc::channel::<Vec<u8>>(256);
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<StreamDone>();

    let pump = tokio::spawn(channel.run_pump(outbound_rx, inbound_tx));
    let mut http_bodies: HashMap<u32, mpsc::Sender<HttpBodyChunk>> = HashMap::new();
    let mut http_aborts: HashMap<u32, AbortHandle> = HashMap::new();
    let mut ws_streams: HashMap<u32, (mpsc::Sender<WsClientFrame>, AbortHandle)> = HashMap::new();
    let mut rpc_subs: HashMap<u32, JoinHandle<()>> = HashMap::new();
    let mut tasks = JoinSet::new();

    let mut next_raw = Some(first_raw);
    let result: Result<()> = loop {
        while tasks.try_join_next().is_some() {}
        while let Ok(done) = done_rx.try_recv() {
            match done {
                StreamDone::Http(sid) => {
                    http_bodies.remove(&sid);
                    http_aborts.remove(&sid);
                }
                StreamDone::Ws(sid) => {
                    ws_streams.remove(&sid);
                }
            }
        }
        if *cancel_rx.borrow() {
            break Err("revoked".into());
        }

        let raw = match next_raw.take() {
            Some(r) => r,
            None => {
                tokio::select! {
                    _ = cancel_rx.changed() => break Err("revoked".into()),
                    Some(done) = done_rx.recv() => {
                        match done {
                            StreamDone::Http(sid) => {
                                http_bodies.remove(&sid);
                                http_aborts.remove(&sid);
                            }
                            StreamDone::Ws(sid) => {
                                ws_streams.remove(&sid);
                            }
                        }
                        continue;
                    }
                    incoming = timeout(MUX_IDLE_TIMEOUT, inbound_rx.recv()) => match incoming {
                        Ok(Some(r)) => r,
                        _ => break Ok(()),
                    }
                }
            }
        };

        let Ok(frame) = MuxFrame::decode(&raw) else {
            break Err("invalid mux frame".into());
        };
        match frame.kind {
            FrameKind::Ping => {
                let pong = MuxFrame::new(FrameKind::Pong, 0, frame.payload);
                if let Ok(encoded) = pong.encode() {
                    match outbound_tx.try_send(encoded) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Full(e)) => {
                            if outbound_tx.send(e).await.is_err() {
                                break Ok(());
                            }
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => break Ok(()),
                    }
                }
            }
            FrameKind::Pong => {}
            FrameKind::RpcReq => {
                let stream_id = frame.stream_id;
                let Ok(req) = serde_json::from_slice::<Value>(&frame.payload) else {
                    continue;
                };
                if matches!(kind, SessionKind::Proxy(_)) {
                    let id = req.get("id").cloned().unwrap_or(json!(1));
                    let reply = response_envelope(&id, Err(PERMISSION_DENIED));
                    if let Ok(resp) = MuxFrame::json(FrameKind::RpcRes, stream_id, &reply) {
                        if let Ok(encoded) = resp.encode() {
                            let _ = outbound_tx.try_send(encoded);
                        }
                    }
                    continue;
                }
                if req["method"].as_str() == Some("events.subscribe") {
                    if let Some(prev) = rpc_subs.remove(&stream_id) {
                        prev.abort();
                    }
                    let api_c = api.clone();
                    let grant_c = grant.clone();
                    let client_c = client.clone();
                    let tx_c = outbound_tx.clone();
                    let cancel_c = cancel_rx.clone();
                    let handle = tokio::spawn(async move {
                        handle_mux_subscribe(
                            api_c, client_c, grant_c, stream_id, req, tx_c, cancel_c,
                        )
                        .await;
                    });
                    rpc_subs.insert(stream_id, handle);
                } else {
                    let api_c = api.clone();
                    let grant_c = grant.clone();
                    let client_c = client.clone();
                    let tx_c = outbound_tx.clone();
                    let cancel_c = cancel_rx.clone();
                    tasks.spawn(async move {
                        handle_mux_rpc(api_c, client_c, grant_c, stream_id, req, tx_c, cancel_c)
                            .await;
                    });
                }
            }
            FrameKind::RpcClose => {
                if let Some(handle) = rpc_subs.remove(&frame.stream_id) {
                    handle.abort();
                }
            }
            FrameKind::HttpReqHead => {
                let stream_id = frame.stream_id;
                let Ok(head) = serde_json::from_slice::<HttpRequestHead>(&frame.payload) else {
                    continue;
                };
                if http_aborts.len() >= MAX_CONCURRENT_HTTP_STREAMS {
                    let tx_c = outbound_tx.clone();
                    tasks.spawn(async move {
                        send_error_response(&tx_c, stream_id, 429, "too many concurrent streams")
                            .await;
                    });
                    continue;
                }
                if let Some(prev) = http_aborts.remove(&stream_id) {
                    prev.abort();
                    http_bodies.remove(&stream_id);
                }
                let body_rx = if head.has_body {
                    let (btx, brx) = mpsc::channel(64);
                    http_bodies.insert(stream_id, btx);
                    Some(brx)
                } else {
                    None
                };
                let api_c = api.clone();
                let grant_c = grant.clone();
                let client_c = client.clone();
                let tx_c = outbound_tx.clone();
                let done_c = done_tx.clone();
                let jar = cookies.cloned();
                let abort_handle = tasks.spawn(async move {
                    handle_http_stream(
                        jar, api_c, grant_c, client_c, stream_id, head, body_rx, tx_c,
                    )
                    .await;
                    let _ = done_c.send(StreamDone::Http(stream_id));
                });
                http_aborts.insert(stream_id, abort_handle);
            }
            FrameKind::HttpReqBody => {
                if let Some(btx) = http_bodies.get(&frame.stream_id) {
                    match btx.try_send(HttpBodyChunk::Data(frame.payload)) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            http_bodies.remove(&frame.stream_id);
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            // Stream consumer stalled; abort only this stream to avoid blocking mux.
                            http_bodies.remove(&frame.stream_id);
                            if let Some(h) = http_aborts.remove(&frame.stream_id) {
                                h.abort();
                            }
                            let tx_c = outbound_tx.clone();
                            let sid = frame.stream_id;
                            tasks.spawn(async move {
                                send_error_response(&tx_c, sid, 413, "request stream overflow")
                                    .await;
                            });
                        }
                    }
                }
            }
            FrameKind::HttpReqEnd => {
                if let Some(btx) = http_bodies.remove(&frame.stream_id) {
                    let _ = btx.try_send(HttpBodyChunk::End);
                }
            }
            FrameKind::HttpAbort => {
                if let Some(btx) = http_bodies.remove(&frame.stream_id) {
                    let _ = btx.try_send(HttpBodyChunk::Abort);
                }
                if let Some(abort_handle) = http_aborts.remove(&frame.stream_id) {
                    abort_handle.abort();
                }
            }
            FrameKind::WsOpen => {
                let stream_id = frame.stream_id;
                let Ok(open) = serde_json::from_slice::<WsOpenRequest>(&frame.payload) else {
                    continue;
                };
                if ws_streams.len() >= MAX_CONCURRENT_WS_STREAMS {
                    let tx_c = outbound_tx.clone();
                    tasks.spawn(async move {
                        send_ws_close(&tx_c, stream_id, 1008, "too many concurrent websockets")
                            .await;
                    });
                    continue;
                }
                if let Some((_, prev)) = ws_streams.remove(&stream_id) {
                    prev.abort();
                }
                let (wtx, wrx) = mpsc::channel(128);
                let api_c = api.clone();
                let grant_c = grant.clone();
                let client_c = client.clone();
                let tx_c = outbound_tx.clone();
                let done_c = done_tx.clone();
                let jar = cookies.cloned();
                let abort_handle = tasks.spawn(async move {
                    handle_ws_stream(jar, api_c, grant_c, client_c, stream_id, open, wrx, tx_c)
                        .await;
                    let _ = done_c.send(StreamDone::Ws(stream_id));
                });
                ws_streams.insert(stream_id, (wtx, abort_handle));
            }
            FrameKind::WsText => {
                let fin = (frame.flags & FLAG_FIN) != 0;
                forward_ws_frame(
                    &mut ws_streams,
                    frame.stream_id,
                    WsClientFrame::Text {
                        data: frame.payload,
                        fin,
                    },
                    &outbound_tx,
                    &mut tasks,
                );
            }
            FrameKind::WsBinary => {
                let fin = (frame.flags & FLAG_FIN) != 0;
                forward_ws_frame(
                    &mut ws_streams,
                    frame.stream_id,
                    WsClientFrame::Binary {
                        data: frame.payload,
                        fin,
                    },
                    &outbound_tx,
                    &mut tasks,
                );
            }
            FrameKind::WsClose => {
                if let Some((wtx, _)) = ws_streams.remove(&frame.stream_id) {
                    let close = serde_json::from_slice::<WsClosePayload>(&frame.payload).unwrap_or(
                        WsClosePayload {
                            code: 1000,
                            reason: String::new(),
                        },
                    );
                    let _ = wtx.try_send(WsClientFrame::Close {
                        code: close.code,
                        reason: close.reason,
                    });
                }
            }
            _ => {}
        }
    };

    for (_, h) in rpc_subs {
        h.abort();
    }
    http_bodies.clear();
    http_aborts.clear();
    ws_streams.clear();
    tasks.abort_all();
    pump.abort();
    result
}

fn forward_ws_frame(
    ws_streams: &mut HashMap<u32, (mpsc::Sender<WsClientFrame>, AbortHandle)>,
    stream_id: u32,
    frame: WsClientFrame,
    outbound_tx: &mpsc::Sender<Vec<u8>>,
    tasks: &mut JoinSet<()>,
) {
    let Some((wtx, _)) = ws_streams.get(&stream_id) else {
        return;
    };
    match wtx.try_send(frame) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Closed(_)) => {
            ws_streams.remove(&stream_id);
        }
        Err(mpsc::error::TrySendError::Full(_)) => {
            if let Some((_, abort_handle)) = ws_streams.remove(&stream_id) {
                abort_handle.abort();
            }
            let tx_c = outbound_tx.clone();
            tasks.spawn(async move {
                send_ws_close(&tx_c, stream_id, 1008, "backpressure limit exceeded").await;
            });
        }
    }
}

async fn handle_mux_rpc(
    api: Arc<Api>,
    client: String,
    grant: Grant,
    stream_id: u32,
    request: Value,
    tx: mpsc::Sender<Vec<u8>>,
    cancel_rx: watch::Receiver<bool>,
) {
    let id = request.get("id").cloned().unwrap_or(json!(1));
    let Some(method) = request["method"].as_str() else {
        let reply = response_envelope(&id, Err(INVALID_PARAMS));
        if let Ok(frame) = MuxFrame::json(FrameKind::RpcRes, stream_id, &reply) {
            if let Ok(encoded) = frame.encode() {
                let _ = tx.send(encoded).await;
            }
        }
        return;
    };
    let params = request.get("params").cloned().unwrap_or(json!({}));
    let result = if method == "proxy.session.create" {
        create_ephemeral_proxy_session(&api, &client, &grant, &params).await
    } else {
        let Ok(ephemeral_token) = token() else {
            return;
        };
        let caller = Caller {
            principal: Principal::Remote,
            token: &ephemeral_token,
            permissions: grant.permissions.clone(),
        };
        api.dispatch(&caller, method, &params).await
    };
    let method_name = find_method(method).map_or("unknown", |m| m.0);
    let status = match &result {
        Ok(_) => "ok",
        Err(e) if *e == PERMISSION_DENIED => "denied",
        Err(_) => "failed",
    };
    eprintln!("remote client={client} method={method_name} status={status}");
    if *cancel_rx.borrow() {
        return;
    }
    let reply = response_envelope(&id, result);
    if let Ok(frame) = MuxFrame::json(FrameKind::RpcRes, stream_id, &reply) {
        if let Ok(encoded) = frame.encode() {
            let _ = tx.send(encoded).await;
        }
    }
}

async fn handle_mux_subscribe(
    api: Arc<Api>,
    client: String,
    grant: Grant,
    stream_id: u32,
    request: Value,
    tx: mpsc::Sender<Vec<u8>>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let id = request.get("id").cloned().unwrap_or(json!(1));
    let params = &request["params"];
    let Some(topic) = params["topic"].as_str() else {
        let reply = response_envelope(&id, Err(INVALID_PARAMS));
        if let Ok(frame) = MuxFrame::json(FrameKind::RpcRes, stream_id, &reply) {
            if let Ok(encoded) = frame.encode() {
                let _ = tx.send(encoded).await;
            }
        }
        return;
    };
    let source = params["source"].as_str().unwrap_or(OPERATOR_SOURCE);
    if !(source == OPERATOR_SOURCE || valid_id(source))
        || !grant
            .permissions
            .contains(&remote_event_subscribe_scope(source, topic))
    {
        eprintln!("remote client={client} method=events.subscribe status=denied");
        let reply = response_envelope(&id, Err(PERMISSION_DENIED));
        if let Ok(frame) = MuxFrame::json(FrameKind::RpcRes, stream_id, &reply) {
            if let Ok(encoded) = frame.encode() {
                let _ = tx.send(encoded).await;
            }
        }
        return;
    }
    eprintln!("remote client={client} method=events.subscribe status=subscribed");
    let mut events = api.events.subscribe();
    let ack = response_envelope(&id, Ok(json!(true)));
    let Ok(ack_frame) = MuxFrame::json(FrameKind::RpcRes, stream_id, &ack) else {
        return;
    };
    let Ok(ack_bytes) = ack_frame.encode() else {
        return;
    };
    if tx.send(ack_bytes).await.is_err() {
        return;
    }
    loop {
        let event = tokio::select! {
            _ = cancel_rx.changed() => return,
            ev = events.recv() => match ev {
                Ok(ev) => ev,
                Err(_) => return,
            }
        };
        if event["topic"] == topic && event["source"].as_str().unwrap_or(OPERATOR_SOURCE) == source
        {
            if *cancel_rx.borrow() {
                return;
            }
            let notif = event_notification(&event);
            let Ok(frame) = MuxFrame::json(FrameKind::RpcEvent, stream_id, &notif) else {
                return;
            };
            let Ok(encoded) = frame.encode() else {
                return;
            };
            if tx.send(encoded).await.is_err() {
                return;
            }
        }
    }
}
