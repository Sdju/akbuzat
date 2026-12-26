//! Paired remote peer invitations and authorization grants.

use crate::{
    crypto::{decode_hex_key, derive_public_key, encode_hex_key, Key},
    Result,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub hub: String,
    pub route: String,
    pub public: Key,
}

impl Peer {
    pub fn ws_url(&self, role: &str) -> Result<String> {
        let url = url::Url::parse(&self.hub)?;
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
        decode_hex_key(&self.route)?;
        Ok(format!("{}/v1/{role}/{}", self.hub, self.route))
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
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
            public: derive_public_key(self.private),
            ..self.peer.clone()
        }
    }

    pub fn summary(&self, id: String) -> Value {
        json!({
            "id": id,
            "hub": self.peer.hub,
            "routePrefix": &self.peer.route[..self.peer.route.len().min(12)],
            "publicHex": encode_hex_key(&self.peer.public),
            "permissions": self.permissions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_policy() {
        let mut peer = Peer {
            hub: "wss://relay.example".into(),
            route: "a".repeat(64),
            public: [1; 32],
        };
        assert!(peer.ws_url("join").is_ok());
        for bad_url in [
            "http://localhost",
            "ws://relay.example",
            "wss://user@relay.example",
            "wss://relay.example/path",
        ] {
            peer.hub = bad_url.into();
            assert!(peer.ws_url("join").is_err());
        }
    }
}
