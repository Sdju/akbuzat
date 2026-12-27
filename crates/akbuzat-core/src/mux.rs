//! Multiplexed E2E tunnel v2 framing over a single Noise KK channel.
//!
//! Each Noise transport message carries a 7-byte header + payload (max 65,519 bytes total):
//! - byte 0: version (`0x02`) — distinguishes v2 frames from v1 JSON (`0x7B` = `{`)
//! - byte 1: frame kind (`FrameKind`)
//! - bytes 2..6: `stream_id` (u32 big-endian; `0` for connection-level control frames)
//! - byte 6: `flags` (`FLAG_FIN = 0x01` marks final fragment of a WS message)
//! - bytes 7..: payload

use crate::Result;
use serde::{Deserialize, Serialize};

pub const MUX_VERSION: u8 = 0x02;
pub const MUX_HEADER_LEN: usize = 7;
pub const MAX_NOISE_PLAINTEXT: usize = 65_519;
pub const MAX_MUX_PAYLOAD: usize = MAX_NOISE_PLAINTEXT - MUX_HEADER_LEN;
pub const DEFAULT_CHUNK_SIZE: usize = 49_152;
pub const FLAG_FIN: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Ping = 0x01,
    Pong = 0x02,
    RpcReq = 0x10,
    RpcRes = 0x11,
    RpcEvent = 0x12,
    RpcClose = 0x13,
    HttpReqHead = 0x20,
    HttpReqBody = 0x21,
    HttpReqEnd = 0x22,
    HttpResHead = 0x23,
    HttpResBody = 0x24,
    HttpResEnd = 0x25,
    HttpAbort = 0x26,
    WsOpen = 0x30,
    WsOpenOk = 0x31,
    WsText = 0x32,
    WsBinary = 0x33,
    WsClose = 0x34,
}

impl FrameKind {
    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            0x01 => Ok(Self::Ping),
            0x02 => Ok(Self::Pong),
            0x10 => Ok(Self::RpcReq),
            0x11 => Ok(Self::RpcRes),
            0x12 => Ok(Self::RpcEvent),
            0x13 => Ok(Self::RpcClose),
            0x20 => Ok(Self::HttpReqHead),
            0x21 => Ok(Self::HttpReqBody),
            0x22 => Ok(Self::HttpReqEnd),
            0x23 => Ok(Self::HttpResHead),
            0x24 => Ok(Self::HttpResBody),
            0x25 => Ok(Self::HttpResEnd),
            0x26 => Ok(Self::HttpAbort),
            0x30 => Ok(Self::WsOpen),
            0x31 => Ok(Self::WsOpenOk),
            0x32 => Ok(Self::WsText),
            0x33 => Ok(Self::WsBinary),
            0x34 => Ok(Self::WsClose),
            _ => Err(format!("unknown mux frame kind 0x{v:02x}").into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxFrame {
    pub kind: FrameKind,
    pub stream_id: u32,
    pub flags: u8,
    pub payload: Vec<u8>,
}

impl MuxFrame {
    pub fn new(kind: FrameKind, stream_id: u32, payload: Vec<u8>) -> Self {
        Self {
            kind,
            stream_id,
            flags: FLAG_FIN,
            payload,
        }
    }

    pub fn with_flags(kind: FrameKind, stream_id: u32, flags: u8, payload: Vec<u8>) -> Self {
        Self {
            kind,
            stream_id,
            flags,
            payload,
        }
    }

    pub fn json<T: Serialize>(kind: FrameKind, stream_id: u32, value: &T) -> Result<Self> {
        Ok(Self::new(kind, stream_id, serde_json::to_vec(value)?))
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.payload.len() > MAX_MUX_PAYLOAD {
            return Err("mux payload exceeds Noise frame limit".into());
        }
        let mut out = Vec::with_capacity(MUX_HEADER_LEN + self.payload.len());
        out.push(MUX_VERSION);
        out.push(self.kind as u8);
        out.extend_from_slice(&self.stream_id.to_be_bytes());
        out.push(self.flags);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < MUX_HEADER_LEN {
            return Err("truncated mux frame".into());
        }
        if bytes[0] != MUX_VERSION {
            return Err(format!("unsupported mux version 0x{:02x}", bytes[0]).into());
        }
        let kind = FrameKind::from_u8(bytes[1])?;
        let stream_id = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
        let flags = bytes[6];
        let payload = bytes[MUX_HEADER_LEN..].to_vec();
        Ok(Self {
            kind,
            stream_id,
            flags,
            payload,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequestHead {
    pub app: String,
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub has_body: bool,
    #[serde(default)]
    pub use_cookies: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpResponseHead {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsOpenRequest {
    pub app: String,
    pub path: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub protocols: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsOpenResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsClosePayload {
    pub code: u16,
    #[serde(default)]
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mux_frame_roundtrip() {
        let frame = MuxFrame::with_flags(FrameKind::HttpResBody, 42, 0, b"hello world".to_vec());
        let encoded = frame.encode().unwrap();
        assert_eq!(encoded[0], MUX_VERSION);
        assert_eq!(encoded[1], FrameKind::HttpResBody as u8);
        let decoded = MuxFrame::decode(&encoded).unwrap();
        assert_eq!(decoded, frame);
    }

    #[test]
    fn rejects_oversized_payload() {
        let frame = MuxFrame::new(FrameKind::HttpResBody, 1, vec![0u8; MAX_MUX_PAYLOAD + 1]);
        assert!(frame.encode().is_err());
    }
}
