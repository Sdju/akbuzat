//! Noise KK over WebSocket. Both static keys are pinned out of band.
use crate::Result;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::timeout;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
    MaybeTlsStream, WebSocketStream,
};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
type Key = [u8; 32];
fn builder<'a>() -> snow::Builder<'a> {
    snow::Builder::new("Noise_KK_25519_ChaChaPoly_BLAKE2s".parse().unwrap())
        .prologue(b"akbuzat/rpc/v1")
}
fn generate() -> Result<(Key, Key)> {
    let keys = builder().generate_keypair()?;
    Ok((
        keys.private.try_into().unwrap(),
        keys.public.try_into().unwrap(),
    ))
}
fn decode(s: &str) -> Result<Key> {
    if s.len() != 64 || !s.is_ascii() {
        return Err("expected 64 hex digits".into());
    }
    let mut key = [0; 32];
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
    }
    Ok(key)
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    hub: String,
    route: String,
    public: Key,
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub peer: Peer,
    pub private: Key,
    pub permissions: Vec<String>,
}
impl Grant {
    pub fn invitation(&self) -> Peer {
        // The stored peer key belongs to the client. The invitation pins this PC.
        Peer {
            public: curve25519_dalek::montgomery::MontgomeryPoint::mul_base_clamped(self.private)
                .to_bytes(),
            ..self.peer.clone()
        }
    }
    pub fn summary(&self, id: String) -> serde_json::Value {
        let mut public_hex = String::with_capacity(64);
        for b in self.peer.public {
            use std::fmt::Write;
            let _ = write!(public_hex, "{b:02x}");
        }
        serde_json::json!({
            "id": id,
            "hub": self.peer.hub,
            "routePrefix": &self.peer.route[..self.peer.route.len().min(12)],
            "publicHex": public_hex,
            "permissions": self.permissions,
        })
    }
}
pub fn pair_grant(
    clients: &Path,
    id: &str,
    hub: &str,
    key: &str,
    permissions: Vec<String>,
) -> Result<Grant> {
    if !crate::valid_id(id) {
        return Err("invalid client id".into());
    }
    let (private, _) = generate()?;
    let peer = Peer {
        hub: hub.trim_end_matches('/').into(),
        route: crate::api::session::token()?,
        public: decode(key)?,
    };
    peer.url("listen")?;
    let grant = Grant {
        peer,
        private,
        permissions,
    };
    fs::create_dir_all(clients)?;
    create(&clients.join(id), &grant)?;
    Ok(grant)
}
pub fn revoke_grant(clients: &Path, id: &str) -> Result<()> {
    if !crate::valid_id(id) {
        return Err("invalid client id".into());
    }
    fs::remove_file(clients.join(id))?;
    Ok(())
}
pub fn list_grants(clients: &Path) -> Result<Vec<(String, Grant)>> {
    if !clients.exists() {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(clients)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !crate::valid_id(&name) {
            continue;
        }
        if let Ok(bytes) = fs::read(entry.path()) {
            if let Ok(grant) = serde_json::from_slice::<Grant>(&bytes) {
                out.push((name, grant));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}
pub fn directory() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("AKBUZAT_RUNTIME").ok_or("set AKBUZAT_RUNTIME")?)
        .canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = dir.metadata()?;
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err("expected own private directory (0700)".into());
        }
    }
    Ok(dir)
}
fn create(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut f = fs::File::create_new(path)?;
    f.write_all(&serde_json::to_vec(value)?)?;
    Ok(())
}
pub fn manage(args: &[String]) -> Result<()> {
    let dir = directory()?;
    let clients = dir.join("clients");
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["remote", "init"] => {
            let (private, public) = generate()?;
            create(&dir.join("remote.key"), &private)?;
            for b in public {
                print!("{b:02x}")
            }
            println!();
        }
        ["remote", "trust"] => {
            let peer: Peer = serde_json::from_reader(std::io::stdin().lock())?;
            peer.url("join")?;
            create(&dir.join("peer.json"), &peer)?;
        }
        ["clients", "pair", id, hub, key, permissions @ ..] => {
            let grant = pair_grant(
                &clients,
                id,
                hub,
                key,
                permissions.iter().map(|s| s.to_string()).collect(),
            )?;
            println!("{}", serde_json::to_string(&grant.invitation())?);
        }
        ["clients", "revoke", id] => revoke_grant(&clients, id)?,
        ["clients", "list"] => {
            fs::create_dir_all(&clients)?;
            for (name, g) in list_grants(&clients)? {
                println!("{name} {:?}", g.permissions);
            }
        }
        _ => return Err("invalid pairing command, see --help".into()),
    }
    Ok(())
}
impl Peer {
    fn url(&self, role: &str) -> Result<String> {
        let url = reqwest::Url::parse(&self.hub)?;
        if !(url.scheme() == "wss"
            || (url.scheme() == "ws"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))))
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("expected wss://host or loopback ws://host".into());
        }
        decode(&self.route)?;
        Ok(format!("{}/v1/{role}/{}", self.hub, self.route))
    }
    async fn socket(&self, role: &str) -> Result<Socket> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(65535))
            .max_frame_size(Some(65535));
        Ok(timeout(
            Duration::from_secs(10),
            connect_async_with_config(self.url(role)?, Some(config), true),
        )
        .await??
        .0)
    }
}
async fn packet(ws: &mut Socket) -> Result<Vec<u8>> {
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
    async fn handshake(mut ws: Socket, peer: &Peer, key: &Key, initiator: bool) -> Result<Self> {
        let b = builder()
            .local_private_key(key)
            .remote_public_key(&peer.public);
        let mut hs = if initiator {
            b.build_initiator()?
        } else {
            b.build_responder()?
        };
        let mut buf = [0; 128];
        for send in [initiator, !initiator] {
            if send {
                let len = hs.write_message(&[], &mut buf)?;
                ws.send(Message::Binary(buf[..len].to_vec().into())).await?;
            } else {
                let data = packet(&mut ws).await?;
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
    pub async fn listen(g: &Grant) -> Result<Self> {
        let ws = g.peer.socket("listen").await?;
        Self::handshake(ws, &g.peer, &g.private, false).await
    }
    pub async fn send(&mut self, value: &Value) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        if data.len() > 65519 {
            return Err("remote message too large".into());
        }
        let mut out = vec![0; data.len() + 16];
        self.noise.write_message(&data, &mut out)?;
        timeout(
            Duration::from_secs(10),
            self.ws.send(Message::Binary(out.into())),
        )
        .await??;
        Ok(())
    }
    pub async fn recv(&mut self) -> Result<Value> {
        let data = packet(&mut self.ws).await?;
        let mut buf = vec![0; data.len()];
        let n = self.noise.read_message(&data, &mut buf)?;
        Ok(serde_json::from_slice(&buf[..n])?)
    }
}
pub async fn request(value: Value, subscribe: bool) -> Result<Value> {
    let dir = directory()?;
    let peer: Peer = serde_json::from_slice(&fs::read(dir.join("peer.json"))?)?;
    let key: Key = serde_json::from_slice(&fs::read(dir.join("remote.key"))?)?;
    let mut channel = timeout(Duration::from_secs(12), async {
        // A new listener is registered after each handshake. Retry only
        // rendezvous misses, never a command after it has been sent.
        let mut remaining=15;
        let ws=loop{
            match peer.socket("join").await{
                Ok(ws)=>break ws,
                Err(e) if remaining>0 && matches!(e.downcast_ref::<tokio_tungstenite::tungstenite::Error>(), Some(tokio_tungstenite::tungstenite::Error::Http(r)) if r.status()==404)=>{
                    remaining-=1;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e)=>return Err(e)
            }
        };
        Channel::handshake(ws, &peer, &key, true).await
    })
    .await??;
    channel.send(&value).await?;
    let reply = timeout(Duration::from_secs(60), channel.recv()).await??;
    if let Some(error) = reply.get("error") {
        return Err(error.to_string().into());
    }
    if subscribe {
        println!("{reply}");
        loop {
            println!("{}", channel.recv().await?)
        }
    }
    Ok(reply["result"].clone())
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
            tokio::join!(peer.socket("join"), server)
        })
        .await?;
        assert!(result.is_err());
        Ok(())
    }
    #[test]
    fn websocket_policy() {
        let mut peer = Peer {
            hub: "wss://relay.example".into(),
            route: "a".repeat(64),
            public: [1; 32],
        };
        assert!(peer.url("join").is_ok());
        for url in [
            "http://localhost",
            "ws://relay.example",
            "wss://user@relay.example",
            "wss://relay.example/path",
        ] {
            peer.hub = url.into();
            assert!(peer.url("join").is_err());
        }
    }
}
