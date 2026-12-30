//! Centralized permission scope builders and remote authorization policies.

pub const APPS_LIST: &str = "apps.list";
pub const DIALOGS_OPEN: &str = "dialogs.open";
pub const LAUNCH_RECEIVE: &str = "launch.receive";
pub const LIFECYCLE_HOLD: &str = "lifecycle.hold";
pub const NOTIFICATIONS_SHOW: &str = "notifications.show";
pub const POWER_INHIBIT: &str = "power.inhibit";
pub const SECRETS_READ: &str = "secrets.read";
pub const SECRETS_WRITE: &str = "secrets.write";
pub const SHELL_OPEN_EXTERNAL: &str = "shell.openExternal";
pub const SHELL_OPEN_PATH: &str = "shell.openPath";
pub const SHELL_SHOW_ITEM_IN_FOLDER: &str = "shell.showItemInFolder";
pub const SHELL_TRASH_ITEM: &str = "shell.trashItem";
pub const SHORTCUTS_MANAGE: &str = "shortcuts.manage";
pub const STORAGE_USER_FOLDERS: &str = "storage.userFolders";
pub const STORAGE_APP_FOLDERS: &str = "storage.appFolders";
pub const TRAY_MANAGE: &str = "tray.manage";
pub const WINDOWS_OPEN: &str = "windows.open";
pub const OPERATOR_SOURCE: &str = "@operator";
pub const TRAY_SOURCE: &str = "@tray";
pub const LAUNCH_SOURCE: &str = "@launch";
pub const PERMISSIONS_REQUESTED_TOPIC: &str = "permissions.requested";

pub fn permissions_changed_topic(app_id: &str) -> String {
    format!("permissions.changed.{app_id}")
}

pub fn launch_received_topic(app_id: &str) -> String {
    format!("launch.received.{app_id}")
}

pub fn is_reserved_internal_topic(topic: &str) -> bool {
    topic == PERMISSIONS_REQUESTED_TOPIC
        || topic.starts_with("launch.received.")
        || topic.starts_with("permissions.changed.")
        || topic.starts_with("shortcuts.action.")
        || topic.starts_with("tray.action.")
}

fn valid_topic_name(topic: &str) -> bool {
    !topic.is_empty()
        && topic.len() <= 200
        && !topic.bytes().any(|b| b <= 0x20 || b == 0x7f)
        && !is_reserved_internal_topic(topic)
}

fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub fn is_wildcard_target_prefix(prefix: &str) -> bool {
    matches!(
        prefix,
        "apps.get"
            | "apps.start"
            | "apps.stop"
            | "apps.logs"
            | "apps.metrics"
            | "apps.remove"
            | "autostart.set"
            | "tray.get"
            | "lifecycle.list"
            | "power.list"
            | "clients.qr"
            | "clients.revoke"
    )
}

pub fn validate_permission_scope(scope: &str) -> bool {
    if scope.is_empty() || scope.len() > 256 || scope.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return false;
    }
    if matches!(
        scope,
        "admin"
            | "apps.list"
            | "apps.add"
            | "autostart.status"
            | "autostart.run"
            | "clients.list"
            | "clients.pair"
            | "config.reload"
            | "dialogs.open"
            | "hub.config"
            | "launch.receive"
            | "lifecycle.hold"
            | "notifications.show"
            | "power.inhibit"
            | "secrets.read"
            | "secrets.write"
            | "shell.openExternal"
            | "shell.openPath"
            | "shell.showItemInFolder"
            | "shell.trashItem"
            | "shortcuts.manage"
            | "storage.userFolders"
            | "storage.appFolders"
            | "tray.manage"
            | "tray.list"
            | "windows.open"
    ) {
        return true;
    }
    if let Some(method) = scope.strip_prefix("services.") {
        return valid_service_name(method);
    }
    if let Some(topic) = scope.strip_prefix("events.emit.") {
        return valid_topic_name(topic);
    }
    if let Some(topic) = scope.strip_prefix("events.subscribe.") {
        return valid_topic_name(topic);
    }
    if let Some((prefix, target)) = scope.rsplit_once('.') {
        if is_wildcard_target_prefix(prefix) {
            return target == "*" || crate::id::valid_id(target);
        }
        if prefix == "apps.proxy" {
            return crate::id::valid_id(target);
        }
    }
    false
}

pub fn is_app_requestable_scope(scope: &str) -> bool {
    scope != "admin" && validate_permission_scope(scope)
}

pub fn scope_matches(granted: &str, requested: &str) -> bool {
    if granted == "admin" || granted == requested {
        return true;
    }
    if let Some(prefix) = granted.strip_suffix(".*") {
        if is_wildcard_target_prefix(prefix) {
            if let Some(target) = requested
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix('.'))
            {
                return crate::id::valid_id(target);
            }
        }
    }
    false
}

pub fn is_remote_rpc_method_allowed(method: &str) -> bool {
    matches!(
        method,
        "apps.list"
            | "apps.get"
            | "apps.start"
            | "apps.stop"
            | "services.list"
            | "services.call"
            | "proxy.session.create"
    )
}

pub fn app_method_scope(method: &str, id: &str) -> String {
    format!("{method}.{id}")
}

pub fn app_get_scope(id: &str) -> String {
    format!("apps.get.{id}")
}

pub fn app_metrics_scope(id: &str) -> String {
    format!("apps.metrics.{id}")
}

pub fn app_start_scope(id: &str) -> String {
    format!("apps.start.{id}")
}

pub fn app_proxy_scope(id: &str) -> String {
    format!("apps.proxy.{id}")
}

pub fn client_qr_scope(id: &str) -> String {
    format!("clients.qr.{id}")
}

pub fn service_scope(method: &str) -> String {
    format!("services.{method}")
}

pub fn event_emit_scope(topic: &str) -> String {
    format!("events.emit.{topic}")
}

pub fn event_subscribe_scope(topic: &str) -> String {
    format!("events.subscribe.{topic}")
}

pub fn remote_event_subscribe_scope(source: &str, topic: &str) -> String {
    format!("events.subscribe.{source}.{topic}")
}

pub fn tray_action_topic(app_id: &str) -> String {
    format!("tray.action.{app_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_scopes_and_rejects_reserved_or_admin_requests() {
        for valid in [
            "admin",
            "apps.list",
            "dialogs.open",
            "launch.receive",
            "lifecycle.hold",
            "notifications.show",
            "power.inhibit",
            "secrets.read",
            "secrets.write",
            "shell.openExternal",
            "shell.openPath",
            "shell.showItemInFolder",
            "shell.trashItem",
            "shortcuts.manage",
            "storage.userFolders",
            "storage.appFolders",
            "tray.manage",
            "windows.open",
            "apps.get.worker",
            "apps.get.*",
            "apps.metrics.worker",
            "apps.metrics.*",
            "clients.qr.phone",
            "services.echo.copy",
            "events.emit.demo.done",
            "events.subscribe.demo.done",
        ] {
            assert!(validate_permission_scope(valid), "expected valid: {valid}");
        }
        assert!(!is_app_requestable_scope("admin"));
        assert!(is_app_requestable_scope("notifications.show"));

        for invalid in [
            "",
            " ",
            "*",
            "apps.*",
            "unknown.scope",
            "apps.get.BadId",
            "apps.get.a.b",
            "services.",
            "services..foo",
            "events.emit.",
            "events.emit.shortcuts.action.demo",
            "events.subscribe.launch.received.demo",
            "events.subscribe.tray.action.demo",
            "events.emit.permissions.changed.demo",
            "events.subscribe.permissions.requested",
        ] {
            assert!(
                !validate_permission_scope(invalid),
                "expected invalid: {invalid}"
            );
        }
    }

    #[test]
    fn scope_matching_handles_exact_wildcard_and_admin() {
        assert!(scope_matches("admin", "tray.manage"));
        assert!(scope_matches("tray.manage", "tray.manage"));
        assert!(scope_matches("apps.get.*", "apps.get.worker"));
        assert!(!scope_matches("apps.get.*", "apps.get.bad.id"));
        assert!(!scope_matches("apps.get.*", "apps.stop.worker"));
        assert!(!scope_matches("tray.manage", "shortcuts.manage"));
    }
}
