//! RPC handler for `events.emit`.

use crate::api::{Api, Caller};
use akbuzat_core::{
    permissions::event_emit_scope,
    rpc::{required_string, Reply, PERMISSION_DENIED},
};
use serde_json::{json, Value};

impl Api {
    pub(crate) fn events_emit(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let topic = required_string(params, "topic")?;
        if topic.starts_with("shortcuts.action.") || !caller.allows(&event_emit_scope(topic)) {
            return Err(PERMISSION_DENIED);
        }
        let _ = self.events.send(json!({
            "topic": topic,
            "source": caller.app(),
            "data": params["data"],
        }));
        Ok(json!(true))
    }
}
