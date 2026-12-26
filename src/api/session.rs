use crate::Result;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fmt::Write,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

pub fn token() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes)?;
    let mut out = String::with_capacity(64);
    for b in bytes {
        write!(out, "{b:02x}")?;
    }
    Ok(out)
}

pub type Shared = Arc<Mutex<Session>>;
#[derive(Default)]
pub struct Session {
    pub token: Option<String>,
    pub permissions: Vec<String>,
    leases: HashMap<String, Lease>,
    pub calls: usize,
}
struct Lease {
    owner: String,
    reason: String,
    ttl: u64,
    expires: Instant,
}
impl Session {
    pub fn reset(&mut self) {
        self.token = None;
        self.leases.clear();
        self.calls = 0;
    }
    fn expire(&mut self) {
        self.leases.retain(|_, l| l.expires > Instant::now());
    }
    pub fn held(&mut self) -> bool {
        self.expire();
        self.calls > 0 || !self.leases.is_empty()
    }
    pub fn list(&mut self) -> Value {
        self.expire();
        json!(self.leases.iter().map(|(id,l)|json!({"id":id,"reason":l.reason,"ttl":l.ttl,"remainingMs":l.expires.saturating_duration_since(Instant::now()).as_millis()})).collect::<Vec<_>>())
    }
    pub fn update(&mut self, method: &str, p: &Value, owner: &str, admin: bool) -> super::Reply {
        self.expire();
        if self.token.is_none() {
            return Err((-32004, "application is stopped"));
        }
        if method == "lifecycle.list" {
            return Ok(self.list());
        }
        if method == "lifecycle.hold" {
            let reason = super::string(p, "reason")?;
            let ttl = p
                .get("ttl")
                .map_or(Some(60), Value::as_u64)
                .filter(|x| (1..=3600).contains(x))
                .ok_or(super::INVALID)?;
            if self.leases.len() >= 256 {
                return Err((-32005, "lease limit reached"));
            }
            let id = token().map_err(|_| super::INTERNAL)?;
            self.leases.insert(
                id.clone(),
                Lease {
                    owner: owner.into(),
                    reason: reason.into(),
                    ttl,
                    expires: Instant::now() + Duration::from_secs(ttl),
                },
            );
            return Ok(json!({"id":id,"ttl":ttl}));
        }
        let id = super::string(p, "id")?;
        let lease = self
            .leases
            .get_mut(id)
            .filter(|l| admin || l.owner == owner)
            .ok_or((-32004, "unknown or expired lease"))?;
        if method == "lifecycle.release" {
            self.leases.remove(id);
            return Ok(json!(true));
        }
        lease.expires = Instant::now() + Duration::from_secs(lease.ttl);
        Ok(json!({"id":id,"ttl":lease.ttl}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_lease_cannot_be_revived() {
        let mut s = Session {
            token: Some("token".into()),
            ..Session::default()
        };
        let grant = s
            .update("lifecycle.hold", &json!({"reason":"index"}), "token", false)
            .unwrap();
        s.leases.values_mut().next().unwrap().expires = Instant::now();
        assert!(s
            .update(
                "lifecycle.renew",
                &json!({"id":grant["id"]}),
                "token",
                false
            )
            .is_err());
        assert!(!s.held());
    }
}
