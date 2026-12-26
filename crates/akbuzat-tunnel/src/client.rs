//! Remote RPC client over the Noise KK rendezvous tunnel.

use crate::{
    channel::{connect_socket, Channel},
    store::load_remote_credentials,
};
use akbuzat_core::{crypto::Key, peer::Peer, Result};
use serde_json::Value;
use std::{path::Path, time::Duration};
use tokio::time::timeout;

async fn join_with_retry(peer: &Peer, key: &Key) -> Result<Channel> {
    timeout(Duration::from_secs(12), async {
        // A new listener is registered after each handshake. Retry only
        // rendezvous misses, never a command after it has been sent.
        let mut remaining = 15;
        let ws = loop {
            match connect_socket(peer, "join").await {
                Ok(ws) => break ws,
                Err(e)
                    if remaining > 0
                        && matches!(
                            e.downcast_ref::<tokio_tungstenite::tungstenite::Error>(),
                            Some(tokio_tungstenite::tungstenite::Error::Http(r))
                                if r.status() == 404
                        ) =>
                {
                    remaining -= 1;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e) => return Err(e),
            }
        };
        Channel::handshake(ws, peer, key, true).await
    })
    .await?
}

pub async fn request(dir: &Path, value: Value) -> Result<Value> {
    let (peer, key) = load_remote_credentials(dir)?;
    let mut channel = join_with_retry(&peer, &key).await?;
    channel.send(&value).await?;
    let reply = timeout(Duration::from_secs(60), channel.recv()).await??;
    if let Some(error) = reply.get("error") {
        return Err(error.to_string().into());
    }
    Ok(reply["result"].clone())
}

pub async fn subscribe(dir: &Path, value: Value, mut on_message: impl FnMut(Value)) -> Result<()> {
    let (peer, key) = load_remote_credentials(dir)?;
    let mut channel = join_with_retry(&peer, &key).await?;
    channel.send(&value).await?;
    let reply = timeout(Duration::from_secs(60), channel.recv()).await??;
    if let Some(error) = reply.get("error") {
        return Err(error.to_string().into());
    }
    on_message(reply);
    loop {
        on_message(channel.recv().await?);
    }
}
