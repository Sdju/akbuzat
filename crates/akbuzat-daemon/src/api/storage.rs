//! Host user folders and per-application persistent storage directories (`storage.*`).

use super::{Api, Caller};
use crate::config::AppRuntime;
use akbuzat_core::{
    crypto::ct_eq,
    id::is_valid_app_id,
    permissions::{STORAGE_APP_FOLDERS, STORAGE_USER_FOLDERS},
    rpc::{
        required_string, Reply, RpcError, INVALID_PARAMS, PERMISSION_DENIED, STORAGE_UNAVAILABLE,
    },
    storage::{AppFolder, UserFolder},
};
use serde_json::{json, Map, Value};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[allow(dead_code)]
#[derive(Debug, Default, Clone)]
struct EnvSnapshot {
    home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
    xdg_cache_home: Option<PathBuf>,
    xdg_state_home: Option<PathBuf>,
    xdg_download_dir: Option<PathBuf>,
    xdg_documents_dir: Option<PathBuf>,
    xdg_desktop_dir: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    app_data: Option<PathBuf>,
    user_profile: Option<PathBuf>,
}

impl EnvSnapshot {
    fn from_process() -> Self {
        Self {
            home: abs_env("HOME"),
            xdg_data_home: abs_env("XDG_DATA_HOME"),
            xdg_config_home: abs_env("XDG_CONFIG_HOME"),
            xdg_cache_home: abs_env("XDG_CACHE_HOME"),
            xdg_state_home: abs_env("XDG_STATE_HOME"),
            xdg_download_dir: abs_env("XDG_DOWNLOAD_DIR"),
            xdg_documents_dir: abs_env("XDG_DOCUMENTS_DIR"),
            xdg_desktop_dir: abs_env("XDG_DESKTOP_DIR"),
            local_app_data: abs_env("LOCALAPPDATA"),
            app_data: abs_env("APPDATA"),
            user_profile: abs_env("USERPROFILE"),
        }
    }
}

fn abs_env(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg_attr(not(unix), allow(dead_code))]
fn xdg_dir_key(folder: UserFolder) -> &'static str {
    match folder {
        UserFolder::Downloads => "XDG_DOWNLOAD_DIR",
        UserFolder::Documents => "XDG_DOCUMENTS_DIR",
        UserFolder::Desktop => "XDG_DESKTOP_DIR",
    }
}

fn default_user_subdir(folder: UserFolder) -> &'static str {
    match folder {
        UserFolder::Downloads => "Downloads",
        UserFolder::Documents => "Documents",
        UserFolder::Desktop => "Desktop",
    }
}

/// Parses `user-dirs.dirs` according to the XDG user directories specification.
///
/// Returns:
/// - `Some(Some(path))` if the key is present and resolves to a non-home absolute path,
/// - `Some(None)` if the key is explicitly disabled (points to `$HOME`),
/// - `None` if the key is not present in the file.
#[cfg_attr(not(unix), allow(dead_code))]
fn parse_xdg_user_dirs(content: &str, home: &Path, key: &str) -> Option<Option<PathBuf>> {
    let mut found = None;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let Some(value) = unquote_xdg_value(v.trim()) else {
            continue;
        };
        let resolved = if let Some(rest) = value.strip_prefix("$HOME") {
            if rest.is_empty() {
                found = Some(None);
                continue;
            }
            let Some(after_slash) = rest.strip_prefix('/') else {
                continue;
            };
            let rel = after_slash.trim_matches('/');
            if rel.is_empty() {
                // In xdg-user-dirs, pointing a folder at $HOME disables it.
                found = Some(None);
                continue;
            }
            let path = home.join(rel);
            if path == home {
                found = Some(None);
                continue;
            }
            path
        } else {
            let path = PathBuf::from(value.trim_end_matches('/'));
            if !path.is_absolute() {
                continue;
            }
            if path == home {
                found = Some(None);
                continue;
            }
            path
        };
        found = Some(Some(resolved));
    }
    found
}

#[cfg_attr(not(unix), allow(dead_code))]
fn unquote_xdg_value(raw: &str) -> Option<String> {
    if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                } else {
                    out.push('\\');
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else if !raw.is_empty() {
        Some(raw.to_owned())
    } else {
        None
    }
}

fn resolve_user_folder(env: &EnvSnapshot, folder: UserFolder) -> Option<PathBuf> {
    let candidate = resolve_user_folder_candidate(env, folder)?;
    if fs::metadata(&candidate).is_ok_and(|m| m.is_dir()) {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn resolve_user_folder_candidate(env: &EnvSnapshot, folder: UserFolder) -> Option<PathBuf> {
    env.home
        .as_ref()
        .map(|h| h.join(default_user_subdir(folder)))
}

#[cfg(target_os = "windows")]
fn resolve_user_folder_candidate(env: &EnvSnapshot, folder: UserFolder) -> Option<PathBuf> {
    env.user_profile
        .as_ref()
        .or(env.home.as_ref())
        .map(|h| h.join(default_user_subdir(folder)))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn resolve_user_folder_candidate(env: &EnvSnapshot, folder: UserFolder) -> Option<PathBuf> {
    let explicit = match folder {
        UserFolder::Downloads => env.xdg_download_dir.as_ref(),
        UserFolder::Documents => env.xdg_documents_dir.as_ref(),
        UserFolder::Desktop => env.xdg_desktop_dir.as_ref(),
    };
    if let Some(path) = explicit {
        if env.home.as_ref().is_some_and(|h| path == h) {
            return None;
        }
        return Some(path.clone());
    }
    let home = env.home.as_ref()?;
    let config_home = env
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| home.join(".config"));
    let user_dirs_file = config_home.join("user-dirs.dirs");
    if let Ok(content) = fs::read_to_string(user_dirs_file) {
        if let Some(parsed) = parse_xdg_user_dirs(&content, home, xdg_dir_key(folder)) {
            return parsed;
        }
    }
    Some(home.join(default_user_subdir(folder)))
}

#[cfg(target_os = "macos")]
fn resolve_app_folder_parts(
    env: &EnvSnapshot,
    app_id: &str,
    folder: AppFolder,
) -> Option<(PathBuf, PathBuf)> {
    if !is_valid_app_id(app_id) {
        return None;
    }
    let home = env.home.as_ref()?;
    Some(match folder {
        AppFolder::Data => (
            home.join("Library/Application Support"),
            PathBuf::from("akbuzat/apps").join(app_id).join("data"),
        ),
        AppFolder::Config => (
            home.join("Library/Application Support"),
            PathBuf::from("akbuzat/apps").join(app_id).join("config"),
        ),
        AppFolder::Cache => (
            home.join("Library/Caches"),
            PathBuf::from("akbuzat/apps").join(app_id),
        ),
        AppFolder::Logs => (
            home.join("Library/Logs"),
            PathBuf::from("akbuzat/apps").join(app_id),
        ),
    })
}

#[cfg(target_os = "windows")]
fn resolve_app_folder_parts(
    env: &EnvSnapshot,
    app_id: &str,
    folder: AppFolder,
) -> Option<(PathBuf, PathBuf)> {
    if !is_valid_app_id(app_id) {
        return None;
    }
    let local = env.local_app_data.clone().or_else(|| {
        env.user_profile
            .as_ref()
            .or(env.home.as_ref())
            .map(|h| h.join("AppData").join("Local"))
    });
    let roaming = env.app_data.clone().or_else(|| {
        env.user_profile
            .as_ref()
            .or(env.home.as_ref())
            .map(|h| h.join("AppData").join("Roaming"))
    });
    let base = match folder {
        AppFolder::Config => roaming.or(local)?,
        AppFolder::Data | AppFolder::Cache | AppFolder::Logs => local?,
    };
    let rel = PathBuf::from("akbuzat")
        .join("apps")
        .join(app_id)
        .join(folder.as_str());
    Some((base, rel))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn resolve_app_folder_parts(
    env: &EnvSnapshot,
    app_id: &str,
    folder: AppFolder,
) -> Option<(PathBuf, PathBuf)> {
    if !is_valid_app_id(app_id) {
        return None;
    }
    let base = match folder {
        AppFolder::Data => env
            .xdg_data_home
            .clone()
            .or_else(|| env.home.as_ref().map(|h| h.join(".local/share")))?,
        AppFolder::Config => env
            .xdg_config_home
            .clone()
            .or_else(|| env.home.as_ref().map(|h| h.join(".config")))?,
        AppFolder::Cache => env
            .xdg_cache_home
            .clone()
            .or_else(|| env.home.as_ref().map(|h| h.join(".cache")))?,
        AppFolder::Logs => env
            .xdg_state_home
            .clone()
            .or_else(|| env.home.as_ref().map(|h| h.join(".local/state")))?,
    };
    let rel = PathBuf::from("akbuzat/apps")
        .join(app_id)
        .join(folder.as_str());
    Some((base, rel))
}

fn resolve_app_folder_path(env: &EnvSnapshot, app_id: &str, folder: AppFolder) -> Option<PathBuf> {
    let (base, rel) = resolve_app_folder_parts(env, app_id, folder)?;
    Some(base.join(rel))
}

/// Returns all configured per-application storage folder roots (`data`, `config`, `cache`, `logs`)
/// for `app_id` without creating missing directories.
pub(crate) fn app_folder_roots(app_id: &str) -> Vec<PathBuf> {
    let env = EnvSnapshot::from_process();
    AppFolder::ALL
        .iter()
        .filter_map(|&folder| {
            let (base, rel) = resolve_app_folder_parts(&env, app_id, folder)?;
            checked_app_folder(&base, &rel, false).ok()
        })
        .collect()
}

fn path_to_string(path: &Path) -> Result<String, RpcError> {
    path.to_str().map(str::to_owned).ok_or(STORAGE_UNAVAILABLE)
}

fn ensure_dir_no_symlink(
    path: &Path,
    #[cfg_attr(not(unix), allow(unused_variables))] restrict_mode: bool,
    create: bool,
) -> Result<(), RpcError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err(STORAGE_UNAVAILABLE);
            }
            return Ok(());
        }
        Err(err) if create && err.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(STORAGE_UNAVAILABLE),
    }

    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    if restrict_mode {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(STORAGE_UNAVAILABLE),
    }

    let meta = fs::symlink_metadata(path).map_err(|_| STORAGE_UNAVAILABLE)?;
    if !meta.is_dir() {
        return Err(STORAGE_UNAVAILABLE);
    }
    Ok(())
}

fn ensure_app_folder(base: &Path, rel: &Path) -> Result<String, RpcError> {
    path_to_string(&checked_app_folder(base, rel, true)?)
}

fn checked_app_folder(base: &Path, rel: &Path, create: bool) -> Result<PathBuf, RpcError> {
    match fs::metadata(base) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(STORAGE_UNAVAILABLE),
        Err(err) if create && err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(base).map_err(|_| STORAGE_UNAVAILABLE)?;
        }
        Err(_) => return Err(STORAGE_UNAVAILABLE),
    }
    let mut cur = base.to_path_buf();
    for (idx, comp) in rel.components().enumerate() {
        cur.push(comp);
        // Restrict permissions on `<app_id>` and its subfolders (`akbuzat/apps/<app_id>/...`).
        ensure_dir_no_symlink(&cur, idx >= 2, create)?;
    }
    Ok(cur)
}

fn app_runtime(api: &Api, app_id: &str) -> AppRuntime {
    api.control
        .as_ref()
        .and_then(|c| {
            c.config
                .read()
                .unwrap()
                .apps
                .iter()
                .find(|a| a.id == app_id)
                .map(|a| a.runtime)
        })
        .unwrap_or(AppRuntime::Process)
}

fn is_containerized(runtime: AppRuntime) -> bool {
    matches!(
        runtime,
        AppRuntime::Docker | AppRuntime::Podman | AppRuntime::Compose
    )
}

enum Operation {
    Info,
    UserFolder(UserFolder),
    AppFolder(AppFolder),
}

impl Api {
    pub(super) async fn storage_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let app = caller.app().ok_or(PERMISSION_DENIED)?.to_owned();
        let op = match method {
            "storage.info" => {
                if !caller.allows(STORAGE_APP_FOLDERS) && !caller.allows(STORAGE_USER_FOLDERS) {
                    return Err(PERMISSION_DENIED);
                }
                Operation::Info
            }
            "storage.getUserFolder" => {
                if !caller.allows(STORAGE_USER_FOLDERS) {
                    return Err(PERMISSION_DENIED);
                }
                let name = required_string(params, "name")?;
                Operation::UserFolder(UserFolder::parse(name).ok_or(INVALID_PARAMS)?)
            }
            "storage.getAppFolder" => {
                if !caller.allows(STORAGE_APP_FOLDERS) {
                    return Err(PERMISSION_DENIED);
                }
                let name = required_string(params, "name")?;
                Operation::AppFolder(AppFolder::parse(name).ok_or(INVALID_PARAMS)?)
            }
            _ => return Err(INVALID_PARAMS),
        };

        let session = self
            .sessions
            .read()
            .unwrap()
            .get(&app)
            .cloned()
            .ok_or(PERMISSION_DENIED)?;
        let runtime = app_runtime(self, &app);
        let lock = session.lock().unwrap().grant_lock.clone();
        let grant = lock.read_owned().await;
        let token = caller.token.to_owned();

        tokio::task::spawn_blocking(move || {
            let _grant = grant;
            let (allow_app, allow_user) = {
                let s = session.lock().unwrap();
                if !s
                    .token
                    .as_ref()
                    .is_some_and(|t| ct_eq(t.as_bytes(), token.as_bytes()))
                {
                    return Err(PERMISSION_DENIED);
                }
                let admin = s.permissions.iter().any(|p| p == "admin");
                (
                    admin || s.permissions.iter().any(|p| p == STORAGE_APP_FOLDERS),
                    admin || s.permissions.iter().any(|p| p == STORAGE_USER_FOLDERS),
                )
            };

            let env = EnvSnapshot::from_process();
            match op {
                Operation::UserFolder(folder) => {
                    if !allow_user {
                        return Err(PERMISSION_DENIED);
                    }
                    let path = resolve_user_folder(&env, folder).ok_or(STORAGE_UNAVAILABLE)?;
                    Ok(Value::String(path_to_string(&path)?))
                }
                Operation::AppFolder(folder) => {
                    if !allow_app {
                        return Err(PERMISSION_DENIED);
                    }
                    let (base, rel) =
                        resolve_app_folder_parts(&env, &app, folder).ok_or(STORAGE_UNAVAILABLE)?;
                    Ok(Value::String(ensure_app_folder(&base, &rel)?))
                }
                Operation::Info => {
                    if !allow_app && !allow_user {
                        return Err(PERMISSION_DENIED);
                    }
                    let mut out = Map::new();
                    out.insert("app".into(), json!(app));
                    out.insert("runtime".into(), json!(runtime.as_str()));
                    out.insert("containerized".into(), json!(is_containerized(runtime)));
                    if allow_app {
                        let mut app_folders = Map::new();
                        for folder in AppFolder::ALL {
                            let value = resolve_app_folder_path(&env, &app, folder)
                                .and_then(|p| path_to_string(&p).ok())
                                .map(Value::String)
                                .unwrap_or(Value::Null);
                            app_folders.insert(folder.as_str().into(), value);
                        }
                        out.insert("appFolders".into(), Value::Object(app_folders));
                    }
                    if allow_user {
                        let mut user_folders = Map::new();
                        for folder in UserFolder::ALL {
                            let value = resolve_user_folder(&env, folder)
                                .and_then(|p| path_to_string(&p).ok())
                                .map(Value::String)
                                .unwrap_or(Value::Null);
                            user_folders.insert(folder.as_str().into(), value);
                        }
                        out.insert("userFolders".into(), Value::Object(user_folders));
                    }
                    Ok(Value::Object(out))
                }
            }
        })
        .await
        .unwrap_or(Err(STORAGE_UNAVAILABLE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::{dispatch::tests::test_api, Principal},
        config::Config,
    };
    use std::sync::{Arc, RwLock};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "akbuzat-storage-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_xdg_user_dirs_and_handles_missing_or_disabled() {
        let home = temp_dir("xdg");
        let downloads = home.join("My Downloads");
        let docs = home.join("Документы");
        fs::create_dir_all(&downloads).unwrap();
        fs::create_dir_all(&docs).unwrap();
        let config = home.join("cfg");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("user-dirs.dirs"),
            "# comment\n\
             XDG_DOWNLOAD_DIR=\"$HOME/My Downloads\"\n\
             XDG_DOWNLOAD_DIR=\n\
             XDG_DOCUMENTS_DIR=\"$HOME/Документы\"\n\
             XDG_DESKTOP_DIR=\"$HOME//\"\n",
        )
        .unwrap();

        let env = EnvSnapshot {
            home: Some(home.clone()),
            xdg_config_home: Some(config.clone()),
            ..Default::default()
        };
        assert_eq!(
            resolve_user_folder(&env, UserFolder::Downloads),
            Some(downloads.clone())
        );
        assert_eq!(resolve_user_folder(&env, UserFolder::Documents), Some(docs));
        // Explicitly disabled in user-dirs.dirs (including trailing/repeated slashes).
        assert_eq!(resolve_user_folder(&env, UserFolder::Desktop), None);

        // `$HOME/.` is also treated as disabled.
        assert_eq!(
            parse_xdg_user_dirs("XDG_DESKTOP_DIR=\"$HOME/.\"\n", &home, "XDG_DESKTOP_DIR"),
            Some(None)
        );

        // Explicit XDG_*_DIR env var pointing to $HOME disables the folder too.
        let disabled_env = EnvSnapshot {
            home: Some(home.clone()),
            xdg_download_dir: Some(home.clone()),
            xdg_config_home: Some(config),
            ..Default::default()
        };
        assert_eq!(
            resolve_user_folder(&disabled_env, UserFolder::Downloads),
            None
        );

        // Missing folder on disk must return None even when fallback points to $HOME/Downloads.
        let empty_home = temp_dir("empty-home");
        let empty_env = EnvSnapshot {
            home: Some(empty_home.clone()),
            ..Default::default()
        };
        assert_eq!(resolve_user_folder(&empty_env, UserFolder::Downloads), None);

        let _ = fs::remove_dir_all(home);
        let _ = fs::remove_dir_all(empty_home);
    }

    #[test]
    fn isolates_app_folders_between_apps_and_rejects_symlinks() {
        let root = temp_dir("apps");
        let env = EnvSnapshot {
            home: Some(root.clone()),
            xdg_data_home: Some(root.join("data")),
            xdg_config_home: Some(root.join("config")),
            xdg_cache_home: Some(root.join("cache")),
            xdg_state_home: Some(root.join("state")),
            ..Default::default()
        };

        for folder in AppFolder::ALL {
            let (base_a, rel_a) = resolve_app_folder_parts(&env, "app-a", folder).unwrap();
            let (base_b, rel_b) = resolve_app_folder_parts(&env, "app-b", folder).unwrap();
            assert_ne!(base_a.join(&rel_a), base_b.join(&rel_b));
            let created_a = ensure_app_folder(&base_a, &rel_a).unwrap();
            assert!(Path::new(&created_a).is_dir());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let leaf_mode = fs::symlink_metadata(&created_a)
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(leaf_mode & 0o777, 0o700);
            }
            fs::write(Path::new(&created_a).join("marker.txt"), "ok").unwrap();
            // Calling again keeps existing data intact.
            assert_eq!(ensure_app_folder(&base_a, &rel_a).unwrap(), created_a);
            assert_eq!(
                fs::read_to_string(Path::new(&created_a).join("marker.txt")).unwrap(),
                "ok"
            );
        }

        // All four app folders stay distinct even when XDG base directories point to the same root.
        let shared = root.join("shared");
        let shared_env = EnvSnapshot {
            home: Some(root.clone()),
            xdg_data_home: Some(shared.clone()),
            xdg_config_home: Some(shared.clone()),
            xdg_cache_home: Some(shared.clone()),
            xdg_state_home: Some(shared),
            ..Default::default()
        };
        let unique_paths: std::collections::HashSet<PathBuf> = AppFolder::ALL
            .into_iter()
            .map(|f| resolve_app_folder_path(&shared_env, "same-root", f).unwrap())
            .collect();
        assert_eq!(unique_paths.len(), AppFolder::ALL.len());

        // Invalid app IDs never resolve.
        assert_eq!(
            resolve_app_folder_path(&env, "../escape", AppFolder::Data),
            None
        );

        // Non-directory at target path returns STORAGE_UNAVAILABLE.
        let (base, rel) = resolve_app_folder_parts(&env, "blocked", AppFolder::Cache).unwrap();
        let blocked = base.join(&rel);
        fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        fs::write(&blocked, "not a dir").unwrap();
        assert_eq!(ensure_app_folder(&base, &rel), Err(STORAGE_UNAVAILABLE));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = temp_dir("outside");

            // Leaf symlink pointing to a real directory must be rejected.
            let (base, rel) = resolve_app_folder_parts(&env, "leaf-link", AppFolder::Data).unwrap();
            let leaf = base.join(&rel);
            fs::create_dir_all(leaf.parent().unwrap()).unwrap();
            symlink(&outside, &leaf).unwrap();
            assert_eq!(ensure_app_folder(&base, &rel), Err(STORAGE_UNAVAILABLE));

            // Intermediate `<app_id>` symlink pointing to a real directory must also be rejected.
            let (base, rel) =
                resolve_app_folder_parts(&env, "parent-link", AppFolder::Logs).unwrap();
            let app_root = base.join(&rel).parent().unwrap().to_path_buf();
            fs::create_dir_all(app_root.parent().unwrap()).unwrap();
            symlink(&outside, &app_root).unwrap();
            assert_eq!(ensure_app_folder(&base, &rel), Err(STORAGE_UNAVAILABLE));
            assert!(!outside.join("logs").exists());

            let _ = fs::remove_dir_all(outside);
        }

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn enforces_local_app_only_permissions_and_live_revocation() {
        let (api, session) = test_api(&[STORAGE_APP_FOLDERS]);
        let caller = api.identify("app-secret").unwrap();
        let remote = Caller {
            principal: Principal::Remote,
            token: "",
            permissions: vec!["admin".into()],
        };
        let operator = api.identify("operator").unwrap();
        for denied in [&remote, &operator] {
            for (method, params) in [
                ("storage.info", json!({})),
                ("storage.getAppFolder", json!({"name": "data"})),
                ("storage.getUserFolder", json!({"name": "downloads"})),
            ] {
                assert_eq!(
                    api.dispatch(denied, method, &params).await,
                    Err(PERMISSION_DENIED),
                    "{method}"
                );
            }
        }

        // App has appFolders, not userFolders.
        assert_eq!(
            api.dispatch(
                &caller,
                "storage.getUserFolder",
                &json!({"name": "downloads"})
            )
            .await,
            Err(PERMISSION_DENIED)
        );
        // Invalid folder names and extra params are rejected.
        for bad in [
            json!({"name": "unknown"}),
            json!({"name": "data", "app": "other"}),
            json!({}),
        ] {
            assert_eq!(
                api.dispatch(&caller, "storage.getAppFolder", &bad).await,
                Err(INVALID_PARAMS)
            );
        }

        let info = api
            .dispatch(&caller, "storage.info", &json!({}))
            .await
            .unwrap();
        assert_eq!(info["app"], "demo");
        assert_eq!(info["runtime"], "process");
        assert_eq!(info["containerized"], false);
        assert!(info.get("appFolders").is_some());
        assert!(info.get("userFolders").is_none());

        // Live permission revocation takes effect immediately without restarting.
        session.lock().unwrap().permissions.clear();
        assert_eq!(
            api.dispatch(&caller, "storage.info", &json!({})).await,
            Err(PERMISSION_DENIED)
        );
        assert_eq!(
            api.dispatch(&caller, "storage.getAppFolder", &json!({"name": "data"}))
                .await,
            Err(PERMISSION_DENIED)
        );
    }

    #[tokio::test]
    async fn reports_containerized_runtime_and_preserves_paths_across_runtime_change() {
        let (mut api, _) = test_api(&[STORAGE_APP_FOLDERS]);
        let cfg_process: Config = toml::from_str(
            r#"
            [[apps]]
            id = "demo"
            argv = ["true"]
            "#,
        )
        .unwrap();
        let cfg_docker: Config = toml::from_str(
            r#"
            [[apps]]
            id = "demo"
            runtime = "docker"
            [apps.container]
            image = "alpine:latest"
            "#,
        )
        .unwrap();
        let domains = cfg_process.validate().unwrap();
        let control = Arc::new(crate::api::RuntimeControl {
            config_path: PathBuf::from("akbuzat.toml"),
            runtime_dir: temp_dir("rt"),
            runtime_tag: "test".into(),
            api_url: "http://127.0.0.1:1".into(),
            api_addr: "127.0.0.1:1".parse().unwrap(),
            caddy_admin_addr: None,
            auth_address: String::new(),
            auth_secret: String::new(),
            container_api_bridge_port: None,
            config: RwLock::new(cfg_process),
            domains: Arc::new(RwLock::new(domains)),
            next_endpoint_index: Default::default(),
        });
        let rt_dir = control.runtime_dir.clone();
        api.control = Some(control.clone());

        let caller = api.identify("app-secret").unwrap();
        let info_process = api
            .dispatch(&caller, "storage.info", &json!({}))
            .await
            .unwrap();
        assert_eq!(info_process["runtime"], "process");
        assert_eq!(info_process["containerized"], false);

        // Switch runtime from process to docker: appFolders stay identical, containerized flips to true.
        *control.config.write().unwrap() = cfg_docker;
        let info_docker = api
            .dispatch(&caller, "storage.info", &json!({}))
            .await
            .unwrap();
        assert_eq!(info_docker["runtime"], "docker");
        assert_eq!(info_docker["containerized"], true);
        assert_eq!(info_docker["appFolders"], info_process["appFolders"]);

        let _ = fs::remove_dir_all(rt_dir);
    }

    #[tokio::test]
    #[ignore = "tests/api/storage runs this with isolated HOME and XDG_* directories"]
    async fn storage_http_cli() -> akbuzat_core::Result<()> {
        let (api, session) = test_api(&[STORAGE_APP_FOLDERS, STORAGE_USER_FOLDERS]);
        let (_, other) = test_api(&[STORAGE_APP_FOLDERS]);
        other.lock().unwrap().token = Some("other".into());
        api.sessions.write().unwrap().insert("second".into(), other);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/api/v1/rpc", listener.local_addr()?);
        let router = crate::api::transport::router(Arc::new(api));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let client = akbuzat_sdk::AkbuzatClient::connect(&url, "app-secret")?;
        let second = akbuzat_sdk::AkbuzatClient::connect(&url, "other")?;

        let info = client.storage_info().await?;
        assert_eq!(info.app, "demo");
        assert!(!info.containerized);
        assert!(info.app_folders.is_some());
        let user_folders = info.user_folders.as_ref().unwrap();
        assert!(user_folders.downloads.is_some());
        assert_eq!(user_folders.desktop, None);

        let demo_data = client.storage_get_app_folder(AppFolder::Data).await?;
        let second_data = second.storage_get_app_folder(AppFolder::Data).await?;
        assert_ne!(demo_data, second_data);
        assert!(Path::new(&demo_data).is_dir());
        assert!(Path::new(&second_data).is_dir());

        let downloads = client
            .storage_get_user_folder(UserFolder::Downloads)
            .await?;
        assert!(Path::new(&downloads).is_dir());
        let err = client
            .storage_get_user_folder(UserFolder::Desktop)
            .await
            .unwrap_err();
        assert_eq!(
            err.rpc_code(),
            Some(akbuzat_sdk::rpc_code::STORAGE_UNAVAILABLE)
        );

        // Verify CLI subcommands against the same live HTTP endpoint.
        let out = tokio::process::Command::new("akbuzat")
            .env("AKBUZAT_API", &url)
            .env("AKBUZAT_TOKEN", "app-secret")
            .args(["storage", "app-folder", "config", "--json"])
            .output()
            .await?;
        assert!(out.status.success(), "{out:?}");
        let cli_config: String = serde_json::from_slice(&out.stdout)?;
        assert!(Path::new(&cli_config).is_dir());

        let out = tokio::process::Command::new("akbuzat")
            .env("AKBUZAT_API", &url)
            .env("AKBUZAT_TOKEN", "app-secret")
            .args(["storage", "user-folder", "downloads", "--json"])
            .output()
            .await?;
        assert!(out.status.success(), "{out:?}");
        let cli_downloads: String = serde_json::from_slice(&out.stdout)?;
        assert_eq!(cli_downloads, downloads);

        // Live revocation immediately blocks subsequent SDK calls.
        session.lock().unwrap().permissions.clear();
        assert!(client
            .storage_get_app_folder(AppFolder::Data)
            .await
            .unwrap_err()
            .is_permission_denied());

        server.abort();
        Ok(())
    }
}
