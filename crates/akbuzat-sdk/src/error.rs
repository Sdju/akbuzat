//! Structured error types and JSON-RPC 2.0 error codes for `akbuzat-sdk`.

use std::fmt;

/// JSON-RPC 2.0 and Akbuzat API v1 error codes.
pub mod rpc_code {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;

    pub const PERMISSION_DENIED: i32 = -32001;
    pub const START_FAILED: i32 = -32002;
    pub const NOT_FOUND: i32 = -32004;
    pub const LEASE_LIMIT: i32 = -32005;
    pub const STREAM_REQUIRED: i32 = -32006;
    pub const SERVICE_TIMEOUT: i32 = -32008;
    pub const OPERATION_CANCELLED: i32 = -32009;
    pub const SERVICE_FAILED: i32 = -32010;
    pub const DUPLICATE_OPERATION: i32 = -32011;
    pub const QR_TOO_LARGE: i32 = -32012;
    pub const CONFIG_INVALID: i32 = -32013;
    pub const RELOAD_FAILED: i32 = -32014;
    pub const NOTIFICATIONS_UNAVAILABLE: i32 = -32015;
    pub const NOTIFICATION_LIMIT: i32 = -32016;
    pub const SECRETS_UNAVAILABLE: i32 = -32017;
    pub const DESKTOP_UNAVAILABLE: i32 = -32018;
    pub const DESKTOP_CONFLICT: i32 = -32019;
    pub const PERMISSION_REQUEST_LIMIT: i32 = -32020;
    pub const STORAGE_UNAVAILABLE: i32 = -32021;
    pub const DIALOGS_UNAVAILABLE: i32 = -32022;
    pub const DIALOG_BUSY: i32 = -32023;
    pub const SHELL_UNAVAILABLE: i32 = -32024;
    pub const LAUNCH_UNAVAILABLE: i32 = -32025;
    pub const PROTOCOL_CONFLICT: i32 = -32026;
    pub const WINDOWS_UNAVAILABLE: i32 = -32027;
    pub const POWER_UNAVAILABLE: i32 = -32028;
}

/// Result alias using [`SdkError`].
pub type SdkResult<T> = std::result::Result<T, SdkError>;

/// Errors returned by the Akbuzat SDK.
#[derive(Debug)]
pub enum SdkError {
    /// Missing or malformed credentials, environment variables, or `client.json`.
    Config(String),
    /// HTTP status, network, or WebSocket transport failure.
    Transport {
        message: String,
        status: Option<u16>,
    },
    /// JSON-RPC 2.0 error returned by the Akbuzat daemon.
    Rpc {
        code: i32,
        message: String,
        method: Option<String>,
    },
    /// JSON serialization or deserialization failure.
    Serialization(serde_json::Error),
    /// Filesystem or STDIO I/O failure.
    Io(std::io::Error),
}

impl SdkError {
    /// Constructs a JSON-RPC error without method metadata.
    pub fn rpc(code: i32, message: impl Into<String>) -> Self {
        Self::Rpc {
            code,
            message: message.into(),
            method: None,
        }
    }

    /// Returns the JSON-RPC error code if this is [`SdkError::Rpc`].
    pub fn rpc_code(&self) -> Option<i32> {
        match self {
            Self::Rpc { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Returns `true` if the daemon denied permission (`-32001`).
    pub fn is_permission_denied(&self) -> bool {
        self.rpc_code() == Some(rpc_code::PERMISSION_DENIED)
    }

    /// Returns `true` if the target app, client, lease, or operation was not found (`-32004`).
    pub fn is_not_found(&self) -> bool {
        self.rpc_code() == Some(rpc_code::NOT_FOUND)
    }

    /// Returns `true` if a service call timed out (`-32008`).
    pub fn is_timeout(&self) -> bool {
        self.rpc_code() == Some(rpc_code::SERVICE_TIMEOUT)
    }

    /// Returns `true` if a service call was cancelled (`-32009`).
    pub fn is_cancelled(&self) -> bool {
        self.rpc_code() == Some(rpc_code::OPERATION_CANCELLED)
    }
}

impl fmt::Display for SdkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "akbuzat config error: {msg}"),
            Self::Transport {
                message,
                status: Some(code),
            } => write!(f, "akbuzat transport error (HTTP {code}): {message}"),
            Self::Transport {
                message,
                status: None,
            } => write!(f, "akbuzat transport error: {message}"),
            Self::Rpc {
                code,
                message,
                method: Some(method),
            } => write!(f, "akbuzat RPC error calling {method} ({code}): {message}"),
            Self::Rpc {
                code,
                message,
                method: None,
            } => write!(f, "akbuzat RPC error ({code}): {message}"),
            Self::Serialization(err) => write!(f, "akbuzat serialization error: {err}"),
            Self::Io(err) => write!(f, "akbuzat I/O error: {err}"),
        }
    }
}

impl std::error::Error for SdkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Serialization(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for SdkError {
    fn from(value: serde_json::Error) -> Self {
        Self::Serialization(value)
    }
}

impl From<std::io::Error> for SdkError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}
