//! Centralized permission scope builders and remote authorization policies.

pub const APPS_LIST: &str = "apps.list";
pub const LIFECYCLE_HOLD: &str = "lifecycle.hold";
pub const OPERATOR_SOURCE: &str = "@operator";

pub fn is_remote_rpc_method_allowed(method: &str) -> bool {
    matches!(
        method,
        "apps.list" | "apps.get" | "apps.start" | "apps.stop" | "services.list" | "services.call"
    )
}

pub fn app_method_scope(method: &str, id: &str) -> String {
    format!("{method}.{id}")
}

pub fn app_get_scope(id: &str) -> String {
    format!("apps.get.{id}")
}

pub fn app_start_scope(id: &str) -> String {
    format!("apps.start.{id}")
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
