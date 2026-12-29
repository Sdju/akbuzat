//! Host shell actions (`shell.openExternal`, `shell.openPath`, `shell.showItemInFolder`, `shell.trashItem`).

use super::{storage, Api, Caller};
use crate::config::ShellConfig;
use akbuzat_core::{
    crypto::ct_eq,
    permissions::{
        SHELL_OPEN_EXTERNAL, SHELL_OPEN_PATH, SHELL_SHOW_ITEM_IN_FOLDER, SHELL_TRASH_ITEM,
    },
    rpc::{Reply, RpcError, INVALID_PARAMS, PERMISSION_DENIED, SHELL_UNAVAILABLE},
    shell::{
        is_blocked_executable_extension, validate_external_url, OpenExternalRequest,
        OpenPathRequest, ShowItemInFolderRequest, TrashItemRequest,
    },
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
pub(super) mod linux;

pub(super) fn disabled() -> bool {
    std::env::var_os("AKBUZAT_NO_SHELL").is_some_and(|v| v == "1")
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathAction {
    OpenPath,
    ShowItemInFolder,
    TrashItem,
}

fn required_scope(method: &str) -> Result<&'static str, RpcError> {
    match method {
        "shell.openExternal" => Ok(SHELL_OPEN_EXTERNAL),
        "shell.openPath" => Ok(SHELL_OPEN_PATH),
        "shell.showItemInFolder" => Ok(SHELL_SHOW_ITEM_IN_FOLDER),
        "shell.trashItem" => Ok(SHELL_TRASH_ITEM),
        _ => Err(INVALID_PARAMS),
    }
}

fn canonical_existing(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    paths
        .into_iter()
        .filter_map(|p| fs::canonicalize(p).ok())
        .collect()
}

fn is_path_within_allowed(
    real_path: &Path,
    dir_roots: &[PathBuf],
    dialog_grants: &[(PathBuf, bool)],
) -> bool {
    if dir_roots.iter().any(|root| real_path.starts_with(root)) {
        return true;
    }
    dialog_grants.iter().any(|(granted, is_dir)| {
        if *is_dir {
            real_path.starts_with(granted)
        } else {
            real_path == granted
        }
    })
}

fn is_executable_file(raw_path: &Path, real_path: &Path) -> Result<bool, RpcError> {
    let meta = fs::metadata(real_path).map_err(|_| SHELL_UNAVAILABLE)?;
    if meta.is_dir() {
        return Ok(false);
    }
    if is_blocked_executable_extension(raw_path) || is_blocked_executable_extension(real_path) {
        return Ok(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.is_file() && (meta.permissions().mode() & 0o111) != 0 {
            return Ok(true);
        }
    }

    Ok(false)
}

impl Api {
    async fn app_shell_config(&self, app_id: &str) -> ShellConfig {
        let inst = self.reg.read().unwrap().get(app_id).cloned();
        if let Some(inst) = inst {
            if let Some(cfg) = inst.lock().await.app.shell.clone() {
                return cfg;
            }
            return ShellConfig::default();
        }
        if let Some(control) = &self.control {
            if let Ok(cfg) = control.config.read() {
                if let Some(app) = cfg.apps.iter().find(|a| a.id == app_id) {
                    return app.shell.clone().unwrap_or_default();
                }
            }
        }
        ShellConfig::default()
    }

    pub(super) async fn shell_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let scope = required_scope(method)?;
        let app = caller
            .app()
            .filter(|_| caller.allows(scope))
            .ok_or(PERMISSION_DENIED)?;

        let session = self
            .sessions
            .read()
            .unwrap()
            .get(app)
            .cloned()
            .ok_or(PERMISSION_DENIED)?;

        let shell_cfg = self.app_shell_config(app).await;
        let lock = session.lock().unwrap().grant_lock.clone();
        let _grant = lock.read_owned().await;
        let dialog_grants = {
            let guard = session.lock().unwrap();
            if !guard
                .token
                .as_ref()
                .is_some_and(|t| ct_eq(t.as_bytes(), caller.token.as_bytes()))
                || !guard.permissions.iter().any(|p| p == scope || p == "admin")
            {
                return Err(PERMISSION_DENIED);
            }
            guard.dialog_granted_paths.clone()
        };

        if method == "shell.openExternal" {
            let req: OpenExternalRequest =
                serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
            if !validate_external_url(&req.url, &shell_cfg.allowed_schemes) {
                return Err(INVALID_PARAMS);
            }
            if disabled() {
                return Err(SHELL_UNAVAILABLE);
            }
            #[cfg(target_os = "linux")]
            {
                return linux::open_external(&req.url).await;
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = req;
                return Err(SHELL_UNAVAILABLE);
            }
        }

        let (raw_path, action) = match method {
            "shell.openPath" => {
                let req: OpenPathRequest =
                    serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
                if !req.valid() {
                    return Err(INVALID_PARAMS);
                }
                (PathBuf::from(req.path), PathAction::OpenPath)
            }
            "shell.showItemInFolder" => {
                let req: ShowItemInFolderRequest =
                    serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
                if !req.valid() {
                    return Err(INVALID_PARAMS);
                }
                (PathBuf::from(req.path), PathAction::ShowItemInFolder)
            }
            "shell.trashItem" => {
                let req: TrashItemRequest =
                    serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
                if !req.valid() {
                    return Err(INVALID_PARAMS);
                }
                (PathBuf::from(req.path), PathAction::TrashItem)
            }
            _ => return Err(INVALID_PARAMS),
        };

        if disabled() {
            return Err(SHELL_UNAVAILABLE);
        }

        let app = app.to_owned();
        let real_path = tokio::task::spawn_blocking(move || {
            let normalized: PathBuf = raw_path.components().collect();
            let meta = fs::symlink_metadata(&normalized).map_err(|_| SHELL_UNAVAILABLE)?;
            if action == PathAction::TrashItem && meta.is_symlink() {
                return Err(PERMISSION_DENIED);
            }
            let real_path = fs::canonicalize(&raw_path).map_err(|_| SHELL_UNAVAILABLE)?;

            let app_roots = canonical_existing(storage::app_folder_roots(&app));
            let mut dir_roots = app_roots.clone();
            dir_roots.extend(canonical_existing(shell_cfg.allowed_paths));

            if !is_path_within_allowed(&real_path, &dir_roots, &dialog_grants) {
                return Err(PERMISSION_DENIED);
            }

            match action {
                PathAction::OpenPath => {
                    if is_executable_file(&raw_path, &real_path)? {
                        return Err(PERMISSION_DENIED);
                    }
                }
                PathAction::TrashItem => {
                    if app_roots.iter().any(|root| root == &real_path) {
                        return Err(PERMISSION_DENIED);
                    }
                }
                PathAction::ShowItemInFolder => {}
            }

            Ok(real_path)
        })
        .await
        .map_err(|_| SHELL_UNAVAILABLE)??;

        // The instance may have stopped while resolving paths.
        if !session
            .lock()
            .unwrap()
            .token
            .as_ref()
            .is_some_and(|t| ct_eq(t.as_bytes(), caller.token.as_bytes()))
        {
            return Err(PERMISSION_DENIED);
        }

        #[cfg(target_os = "linux")]
        {
            match action {
                PathAction::OpenPath => linux::open_path(&real_path).await,
                PathAction::ShowItemInFolder => linux::show_item_in_folder(&real_path).await,
                PathAction::TrashItem => linux::trash_item(&real_path).await,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (real_path, action);
            Err(SHELL_UNAVAILABLE)
        }
    }
}
