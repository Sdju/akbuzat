//! The same authenticated store is used by the operator API and the offline CLI.
use super::{effective, Approval, Approvals};
use crate::{config::AppConfig, platform};
use akbuzat_core::rpc::{
    required_string, Reply, RpcError, INTERNAL_ERROR, INVALID_PARAMS, UNKNOWN_APP,
};
use akbuzat_credentials::{clear_grants, fingerprint, load_grants, save_grants};
use serde_json::{json, Value};
use std::path::Path;

const STALE: RpcError = (
    -32015,
    "permissions or launch configuration changed, refresh and review",
);
const STORE: RpcError = (-32016, "cannot access or verify application approvals");

fn request(app: Option<&AppConfig>) -> Result<Option<Approval>, RpcError> {
    app.map(Approval::new)
        .transpose()
        .map_err(|_| INTERNAL_ERROR)
}

fn revision(current: &Option<Approval>, saved: Option<&Approval>) -> String {
    fingerprint(&serde_json::to_vec(&(current, saved)).expect("serializable approvals"))
}

pub(super) fn requested(app: &AppConfig, permission: &str) -> bool {
    app.permissions.iter().any(|p| {
        p == permission
            || p.strip_suffix(".*").is_some_and(|action| {
                matches!(
                    action,
                    "apps.get"
                        | "apps.start"
                        | "apps.stop"
                        | "apps.logs"
                        | "apps.remove"
                        | "autostart.set"
                        | "tray.get"
                        | "lifecycle.list"
                        | "clients.qr"
                        | "clients.revoke"
                ) && permission.rsplit_once('.').is_some_and(|(prefix, target)| {
                    prefix == action && akbuzat_core::id::valid_id(target)
                })
            })
    })
}

fn list(apps: &[AppConfig], grants: &Approvals) -> Reply {
    let mut rows = Vec::new();
    for app in apps {
        let saved = grants.get(&app.id);
        let current = request(Some(app))?;
        let changed =
            saved.is_some_and(|old| Some(&old.launch) != current.as_ref().map(|v| &v.launch));
        let changed_fields: Vec<_> = match (saved, &current) {
            (Some(old), Some(new)) => old
                .fields
                .iter()
                .filter_map(|(k, v)| (new.fields.get(k) != Some(v)).then_some(k))
                .collect(),
            _ => vec![],
        };
        rows.push(json!({
            "id":app.id,"requested":app.permissions,
            "approved":saved.map(|a|a.permissions.as_slice()).unwrap_or_default(),
            "effective":effective(grants,app),"launchChanged":changed,
            "revision":revision(&current,saved),"changedFields":changed_fields,
            "launch":{"baseDir":std::env::current_dir().ok(),"wildcard":app.wildcard,"runtime":app.runtime,"argv":app.argv,"cwd":app.cwd,"envKeys":app.env.keys().collect::<Vec<_>>(),
                "container":app.container,"compose":app.compose,"transport":app.transport,"domain":app.domain,"aliases":app.aliases}
        }));
    }
    for (id, saved) in grants {
        if !apps.iter().any(|a| a.id == *id) {
            rows.push(
                json!({"id":id,"requested":[],"approved":saved.permissions,"effective":[],
                "revision":revision(&None,Some(saved)),"launch":null,"launchChanged":true,"changedFields":[]}),
            );
        }
    }
    Ok(Value::Array(rows))
}

fn update(apps: &[AppConfig], grants: &mut Approvals, method: &str, params: &Value) -> Reply {
    let id = required_string(params, "id")?;
    let app = apps.iter().find(|app| app.id == id);
    let current = request(app)?;
    if required_string(params, "revision")? != revision(&current, grants.get(id)) {
        return Err(STALE);
    }
    let selection = params
        .get("permissions")
        .map(|value| serde_json::from_value::<Vec<String>>(value.clone()))
        .transpose()
        .map_err(|_| INVALID_PARAMS)?;
    match method {
        "permissions.grant" => {
            let app = app.ok_or(UNKNOWN_APP)?;
            let mut grant = current.ok_or(UNKNOWN_APP)?;
            let selected = selection.ok_or(INVALID_PARAMS)?;
            if selected.is_empty()
                || selected.iter().any(|p| p.is_empty() || !requested(app, p))
                || (selected.iter().any(|p| p == "admin") && params["confirmAdmin"] != id)
            {
                return Err(INVALID_PARAMS);
            }
            grant.permissions = selected;
            grants.insert(id.into(), grant);
        }
        "permissions.revoke" => {
            let grant = grants.get_mut(id).ok_or(INVALID_PARAMS)?;
            if let Some(remove) = selection {
                if remove.is_empty() || remove.iter().any(|p| !grant.permissions.contains(p)) {
                    return Err(INVALID_PARAMS);
                }
                grant.permissions.retain(|p| !remove.contains(p));
            } else {
                grant.permissions.clear();
            }
            if grant.permissions.is_empty() {
                grants.remove(id);
            }
        }
        _ => return Err(INVALID_PARAMS),
    }
    Ok(json!({"id":id,"effective":app.map(|a|effective(grants,a)).unwrap_or_default()}))
}

pub fn manage(dir: &Path, apps: &[AppConfig], method: &str, params: &Value) -> Reply {
    if method == "permissions.list" {
        return list(apps, &load_grants(dir).map_err(|_| STORE)?);
    }
    let lock_dir = dir.join("permissions");
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(&lock_dir)
        .map_err(|_| STORE)?;
    let _lock = platform::lock(&lock_dir).map_err(|_| STORE)?;
    let mut grants: Approvals = load_grants(dir).map_err(|_| STORE)?;
    let result = update(apps, &mut grants, method, params)?;
    if grants.is_empty() {
        clear_grants(dir)
    } else {
        save_grants(dir, &grants)
    }
    .map_err(|_| STORE)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(apps: &[AppConfig], grants: &Approvals) -> Value {
        list(apps, grants).unwrap()[0].clone()
    }
    #[test]
    fn selection_requires_review_of_current_request_and_grants() {
        let mut apps: Vec<AppConfig> = vec![toml::from_str(
            "id='panel'\nargv=['panel']\npermissions=['admin','apps.get.*','apps.list']",
        )
        .unwrap()];
        let mut grants = Approvals::new();
        let mut params = json!({"id":"panel","revision":snapshot(&apps,&grants)["revision"],"permissions":["admin"]});
        for permission in ["admin", "apps.stop.worker", "apps.get.bad.id"] {
            params["permissions"] = json!([permission]);
            assert_eq!(
                update(&apps, &mut grants, "permissions.grant", &params),
                Err(INVALID_PARAMS)
            );
        }
        params["permissions"] = json!(["apps.get.worker", "apps.list"]);
        update(&apps, &mut grants, "permissions.grant", &params).unwrap();
        assert_eq!(snapshot(&apps, &grants)["effective"], params["permissions"]);
        assert_eq!(
            update(&apps, &mut grants, "permissions.grant", &params),
            Err(STALE)
        );
        params["revision"] = snapshot(&apps, &grants)["revision"].clone();
        params["permissions"] = json!(["apps.list"]);
        update(&apps, &mut grants, "permissions.revoke", &params).unwrap();
        assert_eq!(
            snapshot(&apps, &grants)["effective"],
            json!(["apps.get.worker"])
        );
        params["revision"] = snapshot(&apps, &grants)["revision"].clone();
        apps[0].argv.push("changed".into());
        assert_eq!(
            update(&apps, &mut grants, "permissions.grant", &params),
            Err(STALE)
        );
        assert_eq!(snapshot(&apps, &grants)["launchChanged"], true);
        assert_eq!(snapshot(&apps, &grants)["changedFields"], json!(["argv"]));
        params["revision"] = snapshot(&apps, &grants)["revision"].clone();
        params["permissions"] = json!(["admin"]);
        params["confirmAdmin"] = json!("panel");
        update(&apps, &mut grants, "permissions.grant", &params).unwrap();
        assert_eq!(snapshot(&apps, &grants)["effective"], json!(["admin"]));
        let revoke = json!({"id":"panel","revision":snapshot(&apps,&grants)["revision"]});
        update(&apps, &mut grants, "permissions.revoke", &revoke).unwrap();
        assert!(grants.is_empty());
    }
}
