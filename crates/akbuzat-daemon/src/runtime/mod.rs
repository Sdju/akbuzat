//! Application runtime: endpoints, process/container supervisor, logs, Caddy orchestration, forward_auth, and native tab bridge.

pub mod auth;
pub mod bridge;
pub mod caddy;
pub mod container;
pub mod endpoint;
pub mod logs;
pub mod process;
