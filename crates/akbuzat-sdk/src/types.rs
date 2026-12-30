//! Strongly typed request and response structures for Akbuzat API v1.

pub use akbuzat_core::tray::{TrayAction, TrayIcon, TrayMenuItem, TraySpec, TrayStatus};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

use crate::error::SdkResult;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiMethodDescription {
    pub method: String,
    pub params: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiSchema {
    pub version: u32,
    pub methods: Vec<ApiMethodDescription>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfInfo {
    pub app: Option<String>,
    pub admin: bool,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionQueryResult {
    pub name: String,
    pub state: String,
    pub declared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequestResult {
    pub id: Option<String>,
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionChangedEvent {
    pub app: String,
    pub effective: Vec<String>,
    pub granted: Vec<String>,
    pub revoked: Vec<String>,
    pub denied: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageAppFolders {
    pub data: Option<String>,
    pub config: Option<String>,
    pub cache: Option<String>,
    pub logs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageUserFolders {
    pub downloads: Option<String>,
    pub documents: Option<String>,
    pub desktop: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    pub app: String,
    pub runtime: String,
    pub containerized: bool,
    #[serde(default)]
    pub app_folders: Option<StorageAppFolders>,
    #[serde(default)]
    pub user_folders: Option<StorageUserFolders>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseGrant {
    pub id: String,
    pub ttl: u64,
    #[serde(default)]
    pub prevent_sleep: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseInfo {
    pub id: String,
    pub reason: String,
    pub ttl: u64,
    pub remaining_ms: u64,
    #[serde(default)]
    pub prevent_sleep: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppLogEntry {
    pub seq: u64,
    pub ts_ms: u64,
    pub stream: String,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLogsResponse {
    pub id: String,
    pub lines: Vec<AppLogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppAddResult {
    pub id: String,
    pub added: bool,
    pub persisted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRemoveResult {
    pub id: String,
    pub removed: bool,
    pub persisted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigReloadResult {
    pub reloaded: bool,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub id: String,
    pub running: bool,
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default)]
    pub transport: Option<String>,
    #[serde(default)]
    pub lifetime: Option<String>,
    #[serde(default)]
    pub grace_seconds: Option<u32>,
    #[serde(default)]
    pub ready_check: Option<String>,
    #[serde(default)]
    pub ready_path: Option<String>,
    #[serde(default)]
    pub start_timeout_seconds: Option<u64>,
    #[serde(default)]
    pub stop_timeout_seconds: Option<u64>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub autostart: Option<bool>,
    #[serde(default)]
    pub autostart_order: Option<i32>,
    #[serde(default)]
    pub autostart_delay_seconds: Option<u64>,
    #[serde(default)]
    pub restart: Option<String>,
    #[serde(default)]
    pub restart_delay_seconds: Option<u64>,
    #[serde(default)]
    pub max_restarts: Option<u32>,
    #[serde(default)]
    pub restarts: Option<u32>,
    #[serde(default)]
    pub restart_pending: Option<bool>,
    #[serde(default)]
    pub next_restart_in_ms: Option<u64>,
    #[serde(default)]
    pub restart_exhausted: Option<bool>,
    #[serde(default)]
    pub last_exit_code: Option<i32>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub compose_files: Option<Vec<String>>,
    #[serde(default)]
    pub static_root: Option<String>,
    #[serde(default)]
    pub spa: Option<bool>,
    #[serde(default)]
    pub static_index: Option<String>,
    #[serde(default)]
    pub static_browse: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub leases: Vec<LeaseInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartRunResult {
    pub started: bool,
    pub run_id: u64,
    pub queued: Vec<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartAppStatus {
    pub id: String,
    pub autostart: bool,
    pub implicit_dependency: bool,
    pub order: i32,
    pub delay_seconds: u64,
    pub restart: String,
    #[serde(default)]
    pub restart_delay_seconds: Option<u64>,
    #[serde(default)]
    pub max_restarts: Option<u32>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub phase: String,
    pub running: bool,
    pub attempts: u32,
    pub restarts: u32,
    #[serde(default)]
    pub restart_pending: bool,
    #[serde(default)]
    pub next_restart_in_ms: Option<u64>,
    #[serde(default)]
    pub restart_exhausted: bool,
    #[serde(default)]
    pub last_exit_code: Option<i32>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub enabled: bool,
    #[serde(default)]
    pub config_enabled: bool,
    #[serde(default)]
    pub disabled_by_env: bool,
    #[serde(default)]
    pub max_concurrency: usize,
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub retry_delay_seconds: u64,
    pub running: bool,
    pub run_id: u64,
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    #[serde(default)]
    pub apps: Vec<AutostartAppStatus>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartSetParams {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart_delay_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_restarts: Option<Option<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persist: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartSetResult {
    pub id: String,
    pub autostart: bool,
    pub autostart_order: i32,
    pub autostart_delay_seconds: u64,
    pub restart: String,
    pub restart_delay_seconds: u64,
    pub max_restarts: Option<u32>,
    pub persisted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrayState {
    pub app: String,
    pub active: bool,
    pub dynamic: bool,
    pub backend: String,
    pub available: bool,
    pub tray: Option<TraySpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrayListResponse {
    pub backend: String,
    pub available: bool,
    pub apps: Vec<TrayState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrayActionEvent {
    pub app: String,
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventMessage<T = Value> {
    pub topic: String,
    pub source: Option<String>,
    pub data: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedClientSummary {
    pub id: String,
    pub hub: String,
    pub route_prefix: String,
    pub public_hex: String,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientPairResult {
    pub invitation: Value,
    pub qr_data_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientQrResult {
    pub data_url: String,
}

/// Encodes PNG bytes as a [`TrayIcon::PngBase64`] payload.
pub fn tray_icon_from_png_bytes(bytes: &[u8]) -> TrayIcon {
    TrayIcon::PngBase64 {
        png_base64: BASE64.encode(bytes),
    }
}

/// Loads a PNG file from disk and encodes it as a [`TrayIcon::PngBase64`] payload.
pub fn tray_icon_from_png_file(path: impl AsRef<Path>) -> SdkResult<TrayIcon> {
    let bytes = std::fs::read(path)?;
    Ok(tray_icon_from_png_bytes(&bytes))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopResult {
    pub id: String,
    pub installed: bool,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppOpenResult {
    pub id: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutState {
    pub app: String,
    pub id: String,
    pub keys: String,
    pub mode: akbuzat_core::shortcut::ShortcutMode,
    pub dynamic: bool,
    pub status: String,
    #[serde(default)]
    pub held: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutActionEvent {
    pub app: String,
    pub shortcut: String,
    pub id: String,
    #[serde(default)]
    pub data: Value,
    pub phase: String,
    #[serde(default)]
    pub reason: Option<String>,
}
