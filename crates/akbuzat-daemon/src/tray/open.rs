//! Opens managed application URLs in the user's default browser.

use std::process::{Command, Stdio};

/// Constructs the canonical local HTTPS URL for an Akbuzat application path.
pub fn app_url(app_id: &str, path: &str) -> String {
    let clean = if path.starts_with('/') { path } else { "/" };
    format!("https://{app_id}.ak.localhost:8443{clean}")
}

/// Launches the OS default browser for the given URL without blocking.
pub fn open_url(url: &str) {
    if let Err(err) = spawn_browser(url) {
        eprintln!("tray open_url failed for {url}: {err}");
    }
}

/// Launches the OS default browser for the given default application URL without blocking.
pub fn open_app_url(app_id: &str, path: &str) {
    let url = app_url(app_id, path);
    open_url(&url);
}

pub(crate) fn spawn_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    let mut cmd = Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(windows)]
    let mut cmd = {
        let mut cmd = Command::new("rundll32");
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    };
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        let mut child = cmd
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // Tray callbacks can also run outside the async runtime.
        std::thread::Builder::new().spawn(move || {
            let _ = child.wait();
        })?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Err(std::io::ErrorKind::Unsupported.into())
}
