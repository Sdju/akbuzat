//! Native host file dialogs (`dialogs.pickDirectory`, `dialogs.openFiles`, `dialogs.saveFile`).

use super::{Api, Caller};
use crate::state::session::SharedSession;
use akbuzat_core::{
    crypto::ct_eq,
    dialog::{OpenFilesRequest, PickDirectoryRequest, SaveFileRequest},
    permissions::DIALOGS_OPEN,
    rpc::{Reply, DIALOGS_UNAVAILABLE, DIALOG_BUSY, INVALID_PARAMS, PERMISSION_DENIED},
};
use serde_json::Value;

#[cfg(target_os = "linux")]
pub(super) mod linux;

pub(super) fn disabled() -> bool {
    std::env::var_os("AKBUZAT_NO_DIALOGS").is_some_and(|v| v == "1")
}

#[derive(Debug, Clone)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum DialogRequest {
    PickDirectory(PickDirectoryRequest),
    OpenFiles(OpenFilesRequest),
    SaveFile(SaveFileRequest),
}

struct DialogSlotGuard {
    session: SharedSession,
    dialog_id: u64,
}

impl DialogSlotGuard {
    fn record_paths(
        &self,
        token: &str,
        paths: Vec<std::path::PathBuf>,
        directory: bool,
    ) -> Result<(), akbuzat_core::rpc::RpcError> {
        let mut guard = self.session.lock().unwrap();
        if guard
            .dialog_cancel
            .as_ref()
            .is_none_or(|(id, _)| *id != self.dialog_id)
            || !guard
                .token
                .as_ref()
                .is_some_and(|t| ct_eq(t.as_bytes(), token.as_bytes()))
        {
            return Err(PERMISSION_DENIED);
        }
        for path in paths {
            guard.record_dialog_path(path, directory);
        }
        Ok(())
    }
}

impl Drop for DialogSlotGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.session.lock() {
            if guard
                .dialog_cancel
                .as_ref()
                .is_some_and(|(id, _)| *id == self.dialog_id)
            {
                guard.dialog_cancel = None;
            }
        }
    }
}

impl Api {
    pub(super) async fn dialogs_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let app = caller
            .app()
            .filter(|_| caller.allows(DIALOGS_OPEN))
            .ok_or(PERMISSION_DENIED)?;

        let request = match method {
            "dialogs.pickDirectory" => {
                let req: PickDirectoryRequest =
                    serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
                if !req.valid() {
                    return Err(INVALID_PARAMS);
                }
                DialogRequest::PickDirectory(req)
            }
            "dialogs.openFiles" => {
                let req: OpenFilesRequest =
                    serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
                if !req.valid() {
                    return Err(INVALID_PARAMS);
                }
                DialogRequest::OpenFiles(req)
            }
            "dialogs.saveFile" => {
                let req: SaveFileRequest =
                    serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
                if !req.valid() {
                    return Err(INVALID_PARAMS);
                }
                DialogRequest::SaveFile(req)
            }
            _ => return Err(INVALID_PARAMS),
        };

        let session = self
            .sessions
            .read()
            .unwrap()
            .get(app)
            .cloned()
            .ok_or(PERMISSION_DENIED)?;

        let (dialog_id, cancel_rx) = {
            let mut guard = session.lock().unwrap();
            if !guard
                .token
                .as_ref()
                .is_some_and(|t| ct_eq(t.as_bytes(), caller.token.as_bytes()))
                || !guard
                    .permissions
                    .iter()
                    .any(|p| p == DIALOGS_OPEN || p == "admin")
            {
                return Err(PERMISSION_DENIED);
            }
            if disabled() {
                return Err(DIALOGS_UNAVAILABLE);
            }
            if guard.dialog_cancel.is_some() {
                return Err(DIALOG_BUSY);
            }
            guard.next_dialog_id = guard.next_dialog_id.wrapping_add(1);
            let id = guard.next_dialog_id;
            let (tx, rx) = tokio::sync::oneshot::channel();
            guard.dialog_cancel = Some((id, tx));
            (id, rx)
        };

        let slot = DialogSlotGuard { session, dialog_id };

        let reply: Reply = {
            #[cfg(target_os = "linux")]
            {
                linux::run(request, cancel_rx).await
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (request, cancel_rx);
                Err(DIALOGS_UNAVAILABLE)
            }
        };

        let value = reply?;
        if value.get("canceled").and_then(Value::as_bool) != Some(false) {
            return Ok(value);
        }
        let directory = method == "dialogs.pickDirectory";
        let save = method == "dialogs.saveFile";
        let paths: Vec<_> = value
            .get("path")
            .into_iter()
            .chain(
                value
                    .get("paths")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .filter_map(Value::as_str)
            .map(std::path::PathBuf::from)
            .collect();
        let paths = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .filter_map(|path| {
                    std::fs::canonicalize(&path).ok().or_else(|| {
                        // A save target need not exist yet.
                        if !save {
                            return None;
                        }
                        Some(
                            std::fs::canonicalize(path.parent()?)
                                .ok()?
                                .join(path.file_name()?),
                        )
                    })
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| DIALOGS_UNAVAILABLE)?;
        slot.record_paths(caller.token, paths, directory)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests;
