//! Noise KK encrypted channel over a WebSocket connection.

use akbuzat_core::{
    crypto::{noise_builder, Key},
    peer::{Grant, Peer},
    Result,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
    MaybeTlsStream, WebSocketStream,
};

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) async fn connect_socket(peer: &Peer, role: &str) -> Result<Socket> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(65535))
        .max_frame_size(Some(65535));
    Ok(timeout(
        Duration::from_secs(10),
        connect_async_with_config(peer.ws_url(role)?, Some(config), true),
    )
    .await??
    .0)
}

async fn read_binary_packet(ws: &mut Socket) -> Result<Vec<u8>> {
    match ws.next().await.ok_or("relay disconnected")?? {
        Message::Binary(data) => Ok(data.to_vec()),
        _ => Err("expected binary packet".into()),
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
        let ws = connect_socket(&grant.peer, "listen").await?;
        Self::handshake(ws, &grant.peer, &grant.private, false).await
    }

    pub async fn send(&mut self, value: &Value) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        if data.len() > 65519 {
            return Err("remote message too large".into());
        }
        let mut out = vec![0u8; data.len() + 16];
        self.noise.write_message(&data, &mut out)?;
        timeout(
            Duration::from_secs(10),
            self.ws.send(Message::Binary(out.into())),
        )
        .await??;
        Ok(())
    }

    pub async fn recv(&mut self) -> Result<Value> {
        let data = read_binary_packet(&mut self.ws).await?;
        let mut buf = vec![0u8; data.len()];
        let n = self.noise.read_message(&data, &mut buf)?;
        Ok(serde_json::from_slice(&buf[..n])?)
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
