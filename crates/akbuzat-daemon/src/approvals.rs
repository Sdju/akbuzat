//! TOML requests permissions. Only authenticated, matching grants enable them.
mod manage;
use crate::config::AppConfig;
use akbuzat_core::Result;
use akbuzat_credentials::{fingerprint, load_grants};
pub use manage::manage;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

pub type Approvals = BTreeMap<String, Approval>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    launch: String,
    pub permissions: Vec<String>,
    // Absent in older signed grants. Preserve their serialized form for MAC verification.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fields: BTreeMap<String, String>,
}

impl Approval {
    pub fn new(app: &AppConfig) -> Result<Self> {
        // Bind relative paths to the launch directory. Scheduling is mutable
        // through autostart.set and does not change the program being run.
        let bytes = serde_json::to_vec(&(
            std::env::current_dir()?,
            &app.id,
            &app.runtime,
            &app.cwd,
            &app.argv,
            &app.env,
            &app.transport,
            &app.container,
            &app.compose,
            &app.static_site,
            &app.domain,
            &app.aliases,
            app.wildcard,
        ))?;
        let values = serde_json::to_value(app)?;
        let mut fields = BTreeMap::new();
        for key in [
            "runtime",
            "cwd",
            "argv",
            "env",
            "transport",
            "container",
            "compose",
            "static",
            "domain",
            "aliases",
            "wildcard",
        ] {
            fields.insert(
                key.to_owned(),
                fingerprint(&serde_json::to_vec(&values[key])?),
            );
        }
        fields.insert(
            "baseDir".into(),
            fingerprint(std::env::current_dir()?.as_os_str().as_encoded_bytes()),
        );
        Ok(Self {
            fields,
            launch: fingerprint(&bytes),
            permissions: app.permissions.clone(),
        })
    }

    pub fn effective(&self, app: &AppConfig) -> Vec<String> {
        let Ok(request) = Self::new(app) else {
            return vec![];
        };
        if self.launch != request.launch {
            return vec![];
        }
        self.permissions
            .iter()
            .filter(|p| manage::requested(app, p))
            .cloned()
            .collect()
    }
}

pub fn read(dir: &Path) -> Approvals {
    load_grants(dir).unwrap_or_else(|e| {
        eprintln!("Cannot verify grants.json, denying all additional app permissions: {e}");
        Approvals::new()
    })
}

pub fn effective(grants: &Approvals, app: &AppConfig) -> Vec<String> {
    grants
        .get(&app.id)
        .map(|g| g.effective(app))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_is_bound_to_launch_and_only_permits_requested_subset() {
        let mut app: AppConfig =
            toml::from_str("id='demo'\nargv=['demo']\npermissions=['apps.list','tray.manage']")
                .unwrap();
        let approval = Approval::new(&app).unwrap();
        app.permissions = vec!["admin".into(), "apps.list".into()];
        assert_eq!(approval.effective(&app), ["apps.list"]);
        app.argv.push("--new".into());
        assert!(approval.effective(&app).is_empty());
        app.argv.pop();
        app.env.insert("MODE".into(), "other".into());
        assert!(approval.effective(&app).is_empty());
        app.env.clear();
        app.id = "other".into();
        assert!(approval.effective(&app).is_empty());
    }
}
