//! Linux host shell backends (`xdg-open`, `org.freedesktop.FileManager1`, and XDG Trash).

use akbuzat_core::rpc::{Reply, SHELL_UNAVAILABLE};
use serde_json::json;
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, time::timeout};
use url::Url;
use zbus::{Connection, Proxy};

pub(in crate::api) const FILE_MANAGER_SERVICE: &str = "org.freedesktop.FileManager1";
const FILE_MANAGER_PATH: &str = "/org/freedesktop/FileManager1";
const FILE_MANAGER_IFACE: &str = "org.freedesktop.FileManager1";
const DBUS_TIMEOUT: Duration = Duration::from_secs(5);
const OPEN_WAIT: Duration = Duration::from_secs(2);
const TRASH_TIMEOUT: Duration = Duration::from_secs(15);

fn has_graphical_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

async fn run_xdg_open(target: &OsStr) -> Reply {
    let mut child = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| SHELL_UNAVAILABLE)?;

    match timeout(OPEN_WAIT, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(json!(true)),
        Ok(_) => Err(SHELL_UNAVAILABLE),
        Err(_) => {
            // A desktop handler may already be running. Reap the launcher without
            // terminating the user's application or reporting unconfirmed success.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Err(SHELL_UNAVAILABLE)
        }
    }
}

pub(super) async fn open_external(url: &str) -> Reply {
    if !has_graphical_session() {
        return Err(SHELL_UNAVAILABLE);
    }
    run_xdg_open(OsStr::new(url)).await
}

pub(super) async fn open_path(path: &Path) -> Reply {
    if !has_graphical_session() {
        return Err(SHELL_UNAVAILABLE);
    }
    run_xdg_open(path.as_os_str()).await
}

async fn show_items_dbus(uri: &str) -> bool {
    let Ok(Ok(bus)) = timeout(DBUS_TIMEOUT, Connection::session()).await else {
        return false;
    };
    let Ok(proxy) = Proxy::new(
        &bus,
        FILE_MANAGER_SERVICE,
        FILE_MANAGER_PATH,
        FILE_MANAGER_IFACE,
    )
    .await
    else {
        return false;
    };
    let uris = vec![uri];
    matches!(
        timeout(
            DBUS_TIMEOUT,
            proxy.call::<_, _, ()>("ShowItems", &(uris, "")),
        )
        .await,
        Ok(Ok(()))
    )
}

pub(super) async fn show_item_in_folder(path: &Path) -> Reply {
    if !has_graphical_session() {
        return Err(SHELL_UNAVAILABLE);
    }
    if let Ok(uri) = Url::from_file_path(path) {
        if show_items_dbus(uri.as_str()).await {
            return Ok(json!(true));
        }
    }
    let folder = if tokio::fs::metadata(path)
        .await
        .is_ok_and(|meta| meta.is_dir())
    {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    run_xdg_open(folder.as_os_str()).await
}

fn xdg_trash_dir() -> Option<PathBuf> {
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        if data_home.is_absolute() {
            return Some(data_home.join("Trash"));
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    if !home.is_absolute() {
        return None;
    }
    Some(home.join(".local/share/Trash"))
}

fn percent_encode_trash_path(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn local_deletion_date() -> String {
    // Safety: localtime_r initializes `tm` for the given Unix timestamp.
    unsafe {
        let mut now: libc::time_t = 0;
        libc::time(&mut now);
        let mut tm: libc::tm = std::mem::zeroed();
        if !libc::localtime_r(&now, &mut tm).is_null() {
            return format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            );
        }
    }
    "1970-01-01T00:00:00".to_string()
}

fn xdg_trash_move(path: &Path) -> io::Result<()> {
    let trash_dir = xdg_trash_dir().ok_or_else(|| io::Error::other("no XDG trash dir"))?;
    xdg_trash_move_to(path, &trash_dir)
}

pub(super) fn xdg_trash_move_to(path: &Path, trash_dir: &Path) -> io::Result<()> {
    let files_dir = trash_dir.join("files");
    let info_dir = trash_dir.join("info");
    fs::create_dir_all(&files_dir)?;
    fs::create_dir_all(&info_dir)?;

    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains('/'))
        .ok_or_else(|| io::Error::other("invalid file name"))?;

    let encoded = percent_encode_trash_path(path);
    let deletion_date = local_deletion_date();
    let info_body = format!("[Trash Info]\nPath={encoded}\nDeletionDate={deletion_date}\n");

    let mut chosen_name = None;
    let mut info_path = PathBuf::new();
    for attempt in 1..=1000u32 {
        let candidate = if attempt == 1 {
            base_name.to_string()
        } else {
            format!("{base_name}.{attempt}")
        };
        let candidate_info = info_dir.join(format!("{candidate}.trashinfo"));
        let candidate_file = files_dir.join(&candidate);
        if candidate_file.exists() {
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate_info)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(info_body.as_bytes()) {
                    let _ = fs::remove_file(&candidate_info);
                    return Err(err);
                }
                chosen_name = Some(candidate);
                info_path = candidate_info;
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    let Some(name) = chosen_name else {
        return Err(io::Error::other("unable to allocate trash entry"));
    };

    let dest = files_dir.join(name);
    if let Err(err) = fs::rename(path, &dest) {
        let _ = fs::remove_file(&info_path);
        return Err(err);
    }
    Ok(())
}

pub(super) async fn trash_item(path: &Path) -> Reply {
    let gio_attempt = Command::new("gio")
        .arg("trash")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    match gio_attempt {
        Ok(mut child) => match timeout(TRASH_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) if status.success() => {
                if tokio::fs::symlink_metadata(path)
                    .await
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                {
                    Ok(json!(true))
                } else {
                    Err(SHELL_UNAVAILABLE)
                }
            }
            _ => {
                let _ = child.kill().await;
                Err(SHELL_UNAVAILABLE)
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let target = path.to_path_buf();
            match tokio::task::spawn_blocking(move || xdg_trash_move(&target)).await {
                Ok(Ok(())) => Ok(json!(true)),
                _ => Err(SHELL_UNAVAILABLE),
            }
        }
        Err(_) => Err(SHELL_UNAVAILABLE),
    }
}
