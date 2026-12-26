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

#[cfg(target_os = "linux")]
fn spawn_browser(url: &str) -> std::io::Result<()> {
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn spawn_browser(url: &str) -> std::io::Result<()> {
    Command::new("open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(windows)]
fn spawn_browser(url: &str) -> std::io::Result<()> {
    Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn spawn_browser(_url: &str) -> std::io::Result<()> {
    Ok(())
}
