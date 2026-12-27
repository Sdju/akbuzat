//! Noise KK encrypted channel over WebSocket + upstream local WebSocket helper.

use akbuzat_core::{
    crypto::{noise_builder, Key},
    mux::{MuxFrame, MAX_NOISE_PLAINTEXT},
    peer::{Grant, Peer},
    Result,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderName, HeaderValue},
        protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
        Message,
    },
    MaybeTlsStream, WebSocketStream,
};

pub type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) async fn connect_socket(peer: &Peer, role: &str) -> Result<Socket> {
    connect_socket_with_token(peer, role, None).await
}

pub(crate) async fn connect_socket_with_token(
    peer: &Peer,
    role: &str,
    hub_token: Option<&str>,
) -> Result<Socket> {
    let url = peer.ws_url(role)?;
    let mut request = url.into_client_request()?;
    if let Some(tok) = hub_token.map(str::trim).filter(|t| !t.is_empty()) {
        let value = HeaderValue::from_str(&format!("Bearer {tok}"))?;
        request.headers_mut().insert("authorization", value);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(65535))
        .max_frame_size(Some(65535));
    Ok(timeout(
        Duration::from_secs(10),
        connect_async_with_config(request, Some(config), true),
    )
    .await??
    .0)
}

/// Connects to a local upstream application WebSocket (for E2E WS proxying).
pub async fn connect_local_ws(
    url: &str,
    headers: &[(String, String)],
    protocols: &[String],
    host_header: Option<&str>,
) -> Result<(Socket, Option<String>)> {
    let mut request = url.into_client_request()?;
    if let Some(host) = host_header.map(str::trim).filter(|h| !h.is_empty()) {
        if let Ok(val) = HeaderValue::from_str(host) {
            request.headers_mut().insert("host", val);
        }
    }
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "connection"
                | "upgrade"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-extensions"
                | "sec-websocket-protocol"
                | "content-length"
        ) {
            continue;
        }
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            request.headers_mut().append(k, v);
        }
    }
    if !protocols.is_empty() {
        if let Ok(val) = HeaderValue::from_str(&protocols.join(", ")) {
            request.headers_mut().insert("sec-websocket-protocol", val);
        }
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(16 * 1024 * 1024))
        .max_frame_size(Some(4 * 1024 * 1024));
    let (socket, response) = timeout(
        Duration::from_secs(10),
        connect_async_with_config(request, Some(config), true),
    )
    .await??;
    let negotiated = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    Ok((socket, negotiated))
}

/// Helper to build a WebSocket Close message for upstream WS proxying.
pub fn ws_close_message(code: u16, reason: String) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: reason.into(),
    }))
}

pub use tokio_tungstenite::tungstenite::Message as WsMessage;

async fn read_binary_packet(ws: &mut Socket) -> Result<Vec<u8>> {
    loop {
        match ws.next().await.ok_or("relay disconnected")?? {
            Message::Binary(data) => return Ok(data.to_vec()),
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => return Err("relay closed".into()),
            _ => return Err("expected binary packet".into()),
        }
    }
}

pub struct Channel {
    ws: Socket,
    noise: snow::TransportState,
}

impl Channel {
    pub(crate) async fn handshake(
        mut ws: Socket,
        peer: &Peer,
        key: &Key,
        initiator: bool,
    ) -> Result<Self> {
        let builder = noise_builder()
            .local_private_key(key)
            .remote_public_key(&peer.public);
        let mut hs = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        let mut buf = [0u8; 128];
        for send in [initiator, !initiator] {
            if send {
                let len = hs.write_message(&[], &mut buf)?;
                ws.send(Message::Binary(buf[..len].to_vec().into())).await?;
            } else {
                let data = read_binary_packet(&mut ws).await?;
                if data.len() > 128 || hs.read_message(&data, &mut buf)? != 0 {
                    return Err("invalid handshake".into());
                }
            }
        }
        Ok(Self {
            ws,
            noise: hs.into_transport_mode()?,
        })
    }

    pub async fn listen(grant: &Grant) -> Result<Self> {
        Self::listen_with_token(grant, None).await
    }

    pub async fn join(peer: &Peer, key: &Key) -> Result<Self> {
        let ws = connect_socket(peer, "join").await?;
        Self::handshake(ws, peer, key, true).await
    }

    pub async fn listen_with_token(grant: &Grant, hub_token: Option<&str>) -> Result<Self> {
        let ws = connect_socket_with_token(&grant.peer, "listen", hub_token).await?;
        Self::handshake(ws, &grant.peer, &grant.private, false).await
    }

    /// Connects as a listener (before Noise handshake) so callers can distinguish
    /// Hub connection errors from waiting for a peer.
    pub async fn connect_listener(grant: &Grant, hub_token: Option<&str>) -> Result<Socket> {
        connect_socket_with_token(&grant.peer, "listen", hub_token).await
    }

    pub async fn accept_listener(ws: Socket, grant: &Grant) -> Result<Self> {
        Self::handshake(ws, &grant.peer, &grant.private, false).await
    }

    pub async fn send_raw(&mut self, data: &[u8]) -> Result<()> {
        if data.len() > MAX_NOISE_PLAINTEXT {
            return Err("remote message too large".into());
        }
        let mut out = vec![0u8; data.len() + 16];
        let n = self.noise.write_message(data, &mut out)?;
        out.truncate(n);
        timeout(
            Duration::from_secs(15),
            self.ws.send(Message::Binary(out.into())),
        )
        .await??;
        Ok(())
    }

    pub async fn recv_raw(&mut self) -> Result<Vec<u8>> {
        let data = read_binary_packet(&mut self.ws).await?;
        let mut buf = vec![0u8; data.len()];
        let n = self.noise.read_message(&data, &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub async fn send_frame(&mut self, frame: &MuxFrame) -> Result<()> {
        let raw = frame.encode()?;
        self.send_raw(&raw).await
    }

    pub async fn recv_frame(&mut self) -> Result<MuxFrame> {
        let raw = self.recv_raw().await?;
        MuxFrame::decode(&raw)
    }

    pub async fn send(&mut self, value: &Value) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        self.send_raw(&data).await
    }

    pub async fn recv(&mut self) -> Result<Value> {
        let raw = self.recv_raw().await?;
        Ok(serde_json::from_slice(&raw)?)
    }

    /// Runs a bidirectional Noise I/O pump driven by `outbound_rx` and forwarding
    /// decrypted incoming payloads to `inbound_tx`.
    ///
    /// Uses non-blocking `try_send` + `reserve()` on `inbound_tx` so inbound
    /// backpressure never stalls draining `outbound_rx` (preventing circular deadlocks).
    pub async fn run_pump(
        mut self,
        mut outbound_rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
        inbound_tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    ) {
        let mut buf = vec![0u8; 65_535];
        let mut pending_in: Option<Vec<u8>> = None;
        loop {
            tokio::select! {
                outbound = outbound_rx.recv() => {
                    let Some(plain) = outbound else { break };
                    if self.send_raw(&plain).await.is_err() {
                        break;
                    }
                }
                permit = inbound_tx.reserve(), if pending_in.is_some() => {
                    let Ok(permit) = permit else { break };
                    if let Some(msg) = pending_in.take() {
                        permit.send(msg);
                    }
                }
                incoming = self.ws.next(), if pending_in.is_none() => {
                    match incoming {
                        Some(Ok(Message::Binary(data))) => {
                            if data.len() > buf.len() {
                                buf.resize(data.len(), 0);
                            }
                            let Ok(n) = self.noise.read_message(&data, &mut buf) else {
                                break;
                            };
                            let plain = buf[..n].to_vec();
                            match inbound_tx.try_send(plain) {
                                Ok(()) => {}
                                Err(tokio::sync::mpsc::error::TrySendError::Full(p)) => {
                                    pending_in = Some(p);
                                }
                                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                            }
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => break,
                    }
                }
            }
        }
        let _ = self.ws.close(None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wss_starts_tls_before_websocket() -> Result<()> {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let peer = Peer {
            hub: format!("wss://{}", listener.local_addr()?),
            route: "b".repeat(64),
            public: [1; 32],
        };
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), 22); // TLS handshake record
        };
        let (result, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(connect_socket(&peer, "join"), server)
        })
        .await?;
        assert!(result.is_err());
        Ok(())
    }
}
