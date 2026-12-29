//! Native host file dialogs (`dialogs.pickDirectory`, `dialogs.openFiles`, `dialogs.saveFile`).

use super::{Api, Caller};
use crate::state::session::SharedSession;
use akbuzat_core::{
    crypto::ct_eq,
    dialog::{OpenFilesRequest, PickDirectoryRequest, SaveFileRequest},
    permissions::DIALOGS_OPEN,
    rpc::{
        Reply, DIALOGS_UNAVAILABLE, DIALOG_BUSY, INVALID_PARAMS, PERMISSION_DENIED,
    },
};
use serde_json::Value;

#[cfg(target_os = "linux")]
mod linux;

#[derive(Debug, Clone)]
pub(crate) enum DialogRequest {
    PickDirectory(PickDirectoryRequest),
    OpenFiles(OpenFilesRequest),
    SaveFile(SaveFileRequest),
}

struct DialogSlotGuard {
    session: SharedSession,
    dialog_id: u64,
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
            if std::env::var_os("AKBUZAT_NO_DIALOGS").is_some_and(|v| v == "1") {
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

        let _slot = DialogSlotGuard { session, dialog_id };

        #[cfg(target_os = "linux")]
        {
            linux::run(request, cancel_rx).await
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (request, cancel_rx);
            Err(DIALOGS_UNAVAILABLE)
        }
    }
}

#[cfg(test)]
mod tests;
