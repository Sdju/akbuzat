//! TOML requests permissions. Only authenticated, matching grants enable them.
mod manage;
use crate::config::AppConfig;
use akbuzat_core::Result;
use akbuzat_credentials::{fingerprint, load_grants};
pub use manage::{check_revision, manage, manage_with_pending};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPermissionRequest {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at: u64,
}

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
            .filter(|p| {
                akbuzat_core::permissions::validate_permission_scope(p)
                    && (p.as_str() != "admin" || app.permissions.iter().any(|r| r == "admin"))
            })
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

// Capture the launch identity once. Recomputing it on RPC would let a running
// process switch namespaces by replacing the executable on disk.
pub fn secret_scope(runtime: &Path, app: &AppConfig) -> Result<String> {
    let executable = if app.runtime == crate::config::AppRuntime::Process {
        let program = Path::new(&app.argv[0]);
        let path = if program.components().count() > 1 {
            app.cwd.join(program)
        } else {
            let paths = app
                .env
                .get("PATH")
                .map(std::ffi::OsString::from)
                .or_else(|| std::env::var_os("PATH"))
                .ok_or("missing PATH")?;
            std::env::split_paths(&paths)
                .map(|dir| app.cwd.join(dir).join(program))
                .map(|path| {
                    if cfg!(windows) && path.extension().is_none() {
                        path.with_extension("exe")
                    } else {
                        path
                    }
                })
                .find(|path| {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        path.metadata()
                            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    }
                    #[cfg(not(unix))]
                    path.is_file()
                })
                .ok_or("missing executable")?
        };
        Some(akbuzat_credentials::file_fingerprint(&path)?)
    } else {
        None
    };
    Ok(fingerprint(&serde_json::to_vec(&(
        runtime.canonicalize()?,
        Approval::new(app)?.launch,
        executable,
    ))?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets_follow_the_runtime_launch_and_executable() {
        let dir = std::env::temp_dir().join(akbuzat_core::crypto::token().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let mut app: AppConfig = toml::from_str("id='demo'\nargv=['./app']").unwrap();
        app.cwd = dir.clone();
        let file = dir.join("app");
        std::fs::write(&file, "v1").unwrap();
        let scope = secret_scope(&dir, &app).unwrap();
        app.permissions.push("secrets.read".into());
        assert_eq!(scope, secret_scope(&dir, &app).unwrap());
        assert_ne!(scope, secret_scope(dir.parent().unwrap(), &app).unwrap());
        app.id = "other".into();
        assert_ne!(scope, secret_scope(&dir, &app).unwrap());
        app.id = "demo".into();
        app.argv.push("--other".into());
        assert_ne!(scope, secret_scope(&dir, &app).unwrap());
        app.argv.pop();
        std::fs::write(&file, "v2").unwrap();
        assert_ne!(scope, secret_scope(&dir, &app).unwrap());
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn approval_is_bound_to_launch_and_protects_admin() {
        let mut app: AppConfig =
            toml::from_str("id='demo'\nargv=['demo']\npermissions=['apps.list','tray.manage']")
                .unwrap();
        let mut approval = Approval::new(&app).unwrap();
        approval.permissions = vec![
            "admin".into(),
            "apps.list".into(),
            "notifications.show".into(),
        ];
        assert_eq!(
            approval.effective(&app),
            ["apps.list", "notifications.show"]
        );
        app.permissions.push("admin".into());
        assert_eq!(
            approval.effective(&app),
            ["admin", "apps.list", "notifications.show"]
        );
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
