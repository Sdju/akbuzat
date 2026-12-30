//! JSON-RPC 2.0 protocol schema, error codes, parameter validation, and envelopes.

use serde_json::{json, Value};

/// Leave time for the daemon to close a dialog after its five-minute deadline.
pub fn default_http_timeout(method: &str) -> std::time::Duration {
    std::time::Duration::from_secs(if method.starts_with("dialogs.") {
        330
    } else {
        60
    })
}

pub type RpcError = (i32, &'static str);
pub type Reply = std::result::Result<Value, RpcError>;

pub const PARSE_ERROR: RpcError = (-32700, "parse error");
pub const INVALID_REQUEST: RpcError = (-32600, "invalid request");
pub const METHOD_NOT_FOUND: RpcError = (-32601, "method not found");
pub const SERVICE_METHOD_NOT_FOUND: RpcError = (-32601, "service method not found");
pub const INVALID_PARAMS: RpcError = (-32602, "invalid params");
pub const INTERNAL_ERROR: RpcError = (-32603, "internal error");

pub const PERMISSION_DENIED: RpcError = (-32001, "permission denied");
pub const START_FAILED: RpcError = (-32002, "start failed");
pub const UNKNOWN_APP: RpcError = (-32004, "unknown application");
pub const UNKNOWN_CLIENT: RpcError = (-32004, "unknown client");
pub const UNKNOWN_OPERATION: RpcError = (-32004, "unknown operation");
pub const UNKNOWN_LEASE: RpcError = (-32004, "unknown or expired lease");
pub const APP_STOPPED: RpcError = (-32004, "application is stopped");
pub const LEASE_LIMIT: RpcError = (-32005, "lease limit reached");
pub const STREAM_REQUIRED: RpcError = (-32006, "requires a streaming connection");
pub const SERVICE_TIMEOUT: RpcError = (-32008, "service timeout");
pub const OPERATION_CANCELLED: RpcError = (-32009, "operation cancelled");
pub const SERVICE_FAILED: RpcError = (-32010, "service failed");
pub const HTTP_SERVICES_REQUIRE_TCP: RpcError = (-32010, "HTTP services require TCP");
pub const DUPLICATE_OPERATION: RpcError = (-32011, "duplicate operation");
pub const QR_TOO_LARGE: RpcError = (-32012, "invitation too large for QR");
pub const CONFIG_INVALID: RpcError = (-32013, "invalid configuration");
pub const RELOAD_FAILED: RpcError = (-32014, "reload failed");
pub const NOTIFICATIONS_UNAVAILABLE: RpcError = (-32015, "notifications unavailable");
pub const NOTIFICATION_LIMIT: RpcError = (-32016, "notification limit reached");
pub const SECRETS_UNAVAILABLE: RpcError = (-32017, "secret store unavailable");

pub const DESKTOP_UNAVAILABLE: RpcError = (-32018, "desktop integration unavailable");
pub const DESKTOP_CONFLICT: RpcError = (
    -32019,
    "desktop entry or icon belongs to another installation or was modified",
);
pub const PERMISSION_REQUEST_LIMIT: RpcError = (-32020, "permission request limit reached");
pub const STORAGE_UNAVAILABLE: RpcError = (-32021, "storage folder unavailable");
pub const DIALOGS_UNAVAILABLE: RpcError = (-32022, "native dialogs unavailable");
pub const DIALOG_BUSY: RpcError = (-32023, "another dialog is already open");
pub const SHELL_UNAVAILABLE: RpcError = (-32024, "shell action unavailable");
pub const LAUNCH_UNAVAILABLE: RpcError = (-32025, "launch integration unavailable");
pub const PROTOCOL_CONFLICT: RpcError = (
    -32026,
    "URL protocol handler belongs to another application or was modified",
);
pub const WINDOWS_UNAVAILABLE: RpcError = (-32027, "window opening unavailable");
pub const POWER_UNAVAILABLE: RpcError = (-32028, "power inhibition unavailable");

pub const METHODS: &[(&str, &str)] = &[
    ("api.methods", ""),
    ("api.describe", "method"),
    ("api.schema", ""),
    ("self.get", ""),
    ("permissions.list", ""),
    ("permissions.grant", "id revision permissions confirmAdmin?"),
    ("permissions.revoke", "id revision permissions?"),
    ("permissions.deny", "id revision permissions?"),
    ("permissions.query", "name"),
    ("permissions.request", "name reason?"),
    ("clients.list", ""),
    ("clients.pair", "id hub publicKey permissions?"),
    ("clients.revoke", "id"),
    ("clients.qr", "id"),
    ("hub.config", ""),
    ("proxy.session.create", "app publicKey"),
    ("apps.list", ""),
    ("apps.get", "id"),
    ("desktop.install", "id"),
    ("desktop.uninstall", "id"),
    (
        "apps.open",
        "id path? mode? browser? width? height? profile?",
    ),
    ("apps.start", "id"),
    ("apps.stop", "id"),
    ("apps.logs", "id tail?"),
    ("apps.metrics", "id"),
    ("apps.add", "config persist?"),
    ("apps.remove", "id persist?"),
    ("autostart.status", ""),
    ("autostart.run", "force?"),
    (
        "autostart.set",
        "id enabled? order? delaySeconds? restart? restartDelaySeconds? maxRestarts? persist?",
    ),
    ("config.reload", ""),
    ("lifecycle.list", "app?"),
    ("lifecycle.hold", "reason ttl? preventSleep? app?"),
    ("lifecycle.release", "id app?"),
    ("lifecycle.renew", "id app?"),
    ("power.list", "app?"),
    ("power.inhibit", "reason ttl? app?"),
    ("power.release", "id app?"),
    ("power.renew", "id app?"),
    ("services.list", ""),
    ("services.call", "method params? operation?"),
    ("services.cancel", "id"),
    ("events.emit", "topic data?"),
    ("events.subscribe", "topic"),
    ("events.unsubscribe", "topic"),
    ("secrets.available", ""),
    ("secrets.get", "name"),
    ("secrets.set", "name value"),
    ("secrets.delete", "name"),
    ("notifications.show", "id title body? action?"),
    ("notifications.close", "id"),
    ("shortcuts.capabilities", ""),
    ("shortcuts.list", ""),
    ("shortcuts.register", "id keys mode?"),
    ("shortcuts.unregister", "id"),
    ("storage.info", ""),
    ("storage.getUserFolder", "name"),
    ("storage.getAppFolder", "name"),
    ("system.info", ""),
    ("system.capabilities", ""),
    ("dialogs.pickDirectory", "title? defaultPath?"),
    (
        "dialogs.openFiles",
        "title? defaultPath? multiple? filters?",
    ),
    (
        "dialogs.saveFile",
        "title? defaultPath? defaultName? filters?",
    ),
    ("shell.openExternal", "url"),
    ("shell.openPath", "path"),
    ("shell.showItemInFolder", "path"),
    ("shell.trashItem", "path"),
    ("launch.info", "app?"),
    ("launch.isProtocolRegistered", "scheme app?"),
    ("launch.registerProtocol", "id scheme"),
    ("launch.unregisterProtocol", "id scheme"),
    ("launch.dispatch", "id url? files? args?"),
    ("tray.list", ""),
    ("tray.get", "app?"),
    (
        "tray.set",
        "app? title? tooltip? icon? status? click? items?",
    ),
    ("tray.clear", "app?"),
    (
        "windows.open",
        "app? path? mode? browser? width? height? profile?",
    ),
];

pub fn find_method(method: &str) -> Option<&'static (&'static str, &'static str)> {
    METHODS.iter().find(|(m, _)| *m == method)
}

pub fn validate_method_params(method: &str, params: &Value) -> std::result::Result<(), RpcError> {
    let (_, args) = find_method(method).ok_or(METHOD_NOT_FOUND)?;
    let map = params.as_object().ok_or(INVALID_PARAMS)?;
    if map.keys().any(|key| {
        !args
            .split_whitespace()
            .any(|a| a.trim_end_matches('?') == key)
    }) {
        return Err(INVALID_PARAMS);
    }
    Ok(())
}

pub const SECRET_MAX_BYTES: usize = 1024;

pub fn valid_secret_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= SECRET_MAX_BYTES && !value.contains('\0')
}

pub fn required_string<'a>(params: &'a Value, key: &str) -> std::result::Result<&'a str, RpcError> {
    params[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or(INVALID_PARAMS)
}

pub fn request_envelope(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
}

pub fn response_envelope(id: &Value, reply: Reply) -> Value {
    match reply {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    }
}

pub fn event_notification(event: &Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "events.message", "params": event})
}
