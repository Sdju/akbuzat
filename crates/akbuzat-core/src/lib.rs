//! Pure domain, protocol, cryptographic, and permission primitives for Akbuzat.
//!
//! This crate intentionally has no dependency on HTTP servers, OS processes,
//! WebSocket transports, or filesystem storage.

pub mod crypto;
pub mod dialog;
pub mod domain;
pub mod id;
pub mod launch;
pub mod metrics;
pub mod mux;
pub mod notification;
pub mod peer;
pub mod permissions;
pub mod power;
pub mod qr;
pub mod rpc;
pub mod shell;
pub mod shortcut;
pub mod storage;
pub mod system;
pub mod tray;
pub mod window;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
