use super::{Api, Caller};
use akbuzat_core::{
    crypto::ct_eq,
    permissions::{SECRETS_READ, SECRETS_WRITE},
    rpc::{
        required_string, valid_secret_value, Reply, INVALID_PARAMS, PERMISSION_DENIED,
        SECRETS_UNAVAILABLE,
    },
};
use akbuzat_credentials::SecretEntry;
use serde_json::Value;

enum Operation {
    Available,
    Get,
    Set(String),
    Delete,
}

impl Api {
    pub(super) async fn secrets_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let app = caller.app().ok_or(PERMISSION_DENIED)?;
        let permission = match method {
            "secrets.get" => SECRETS_READ,
            "secrets.available" if caller.allows(SECRETS_READ) => SECRETS_READ,
            _ => SECRETS_WRITE,
        };
        if !caller.allows(permission) {
            return Err(PERMISSION_DENIED);
        }
        let name = if method == "secrets.available" {
            // Reserved read-only probe, never a user entry.
            ""
        } else {
            let name = required_string(params, "name")?;
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(INVALID_PARAMS);
            }
            name
        }
        .to_owned();
        let op = match method {
            "secrets.available" => Operation::Available,
            "secrets.get" => Operation::Get,
            "secrets.delete" => Operation::Delete,
            "secrets.set" => Operation::Set(
                params["value"]
                    .as_str()
                    .filter(|v| valid_secret_value(v))
                    .ok_or(INVALID_PARAMS)?
                    .to_owned(),
            ),
            _ => return Err(INVALID_PARAMS),
        };
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(app)
            .cloned()
            .ok_or(PERMISSION_DENIED)?;
        let lock = session.lock().unwrap().grant_lock.clone();
        let grant = lock.read_owned().await;
        let token = caller.token.to_owned();
        tokio::task::spawn_blocking(move || {
            let _grant = grant;
            let scope = {
                let s = session.lock().unwrap();
                if !s
                    .token
                    .as_ref()
                    .is_some_and(|t| ct_eq(t.as_bytes(), token.as_bytes()))
                    || !s
                        .permissions
                        .iter()
                        .any(|p| p == permission || p == "admin")
                {
                    return Err(PERMISSION_DENIED);
                }
                s.secret_scope.clone()
            };
            let entry = scope.and_then(|scope| SecretEntry::open(&scope, &name));
            match op {
                Operation::Available => Ok(Value::Bool(entry.is_some_and(|e| e.get().is_ok()))),
                Operation::Get => entry.ok_or(SECRETS_UNAVAILABLE)?.get(),
                Operation::Delete => entry.ok_or(SECRETS_UNAVAILABLE)?.delete(),
                Operation::Set(value) => entry.ok_or(SECRETS_UNAVAILABLE)?.set(&value),
            }
        })
        .await
        .unwrap_or(Err(SECRETS_UNAVAILABLE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{dispatch::tests::test_api, Principal};
    use akbuzat_core::rpc::SECRET_MAX_BYTES;
    use serde_json::json;

    #[tokio::test]
    async fn local_app_only_and_live_permissions() {
        let (api, session) = test_api(&[SECRETS_READ]);
        let caller = api.identify("app-secret").unwrap();
        let remote = Caller {
            principal: Principal::Remote,
            token: "",
            permissions: vec!["admin".into()],
        };
        for denied in [&remote, &api.identify("operator").unwrap()] {
            assert_eq!(
                api.dispatch(denied, "secrets.available", &json!({})).await,
                Err(PERMISSION_DENIED)
            );
        }
        let key = json!({"name":"key"});
        assert_eq!(
            api.dispatch(&caller, "secrets.available", &json!({})).await,
            Ok(Value::Bool(false))
        );
        assert_eq!(
            api.dispatch(&caller, "secrets.get", &key).await,
            Err(SECRETS_UNAVAILABLE)
        );
        assert_eq!(
            api.dispatch(&caller, "secrets.delete", &key).await,
            Err(PERMISSION_DENIED)
        );
        for bad in [
            json!({"name":"key","service":"operator"}),
            json!({"name":"key","app":"other"}),
            json!({"name":""}),
        ] {
            assert_eq!(
                api.dispatch(&caller, "secrets.get", &bad).await,
                Err(INVALID_PARAMS)
            );
        }
        session.lock().unwrap().permissions = vec![SECRETS_WRITE.into()];
        assert_eq!(
            api.dispatch(&caller, "secrets.get", &key).await,
            Err(PERMISSION_DENIED)
        );
        let writer = api.identify("app-secret").unwrap();
        assert_eq!(
            api.dispatch(&writer, "secrets.get", &key).await,
            Err(PERMISSION_DENIED)
        );
        for value in ["", "\0", &"x".repeat(SECRET_MAX_BYTES + 1)] {
            assert_eq!(
                api.dispatch(&writer, "secrets.set", &json!({"name":"key","value":value}))
                    .await,
                Err(INVALID_PARAMS)
            );
        }
        session.lock().unwrap().reset();
        assert_eq!(
            api.dispatch(&writer, "secrets.delete", &key).await,
            Err(PERMISSION_DENIED)
        );
    }
}

#[cfg(test)]
mod integration;
