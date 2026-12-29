//! Host shell action request contracts and validation rules (`shell.*`).

use serde::{Deserialize, Serialize};
use std::path::Path;
use url::Url;

pub const MAX_URL_BYTES: usize = 4096;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_ALLOWED_PATHS: usize = 64;
pub const MAX_ALLOWED_SCHEMES: usize = 16;

/// Default URL schemes permitted for `shell.openExternal`.
pub const DEFAULT_ALLOWED_SCHEMES: &[&str] = &["https", "http", "mailto"];

/// Schemes that are always rejected, even if configured in `[apps.shell].allowed_schemes`.
const DISALLOWED_SCHEMES: &[&str] = &[
    "file",
    "javascript",
    "data",
    "vbscript",
    "about",
    "blob",
    "chrome",
    "edge",
    "view-source",
];

/// File extensions treated as executable or desktop-launcher payloads and blocked by `shell.openPath`.
const BLOCKED_EXECUTABLE_EXTENSIONS: &[&str] = &[
    "desktop", "sh", "bash", "zsh", "ksh", "csh", "fish", "appimage", "run", "exe", "bat", "cmd",
    "com", "msi", "msp", "ps1", "vbs", "vbe", "wsf", "wsh", "scr", "pif", "cpl", "hta", "reg",
    "app", "command", "pkg", "dmg",
];

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Validates a custom URL scheme name for `[apps.shell].allowed_schemes`.
pub fn valid_scheme_name(raw: &str) -> bool {
    let scheme = raw.to_ascii_lowercase();
    if scheme.is_empty() || scheme.len() > 32 || DISALLOWED_SCHEMES.contains(&scheme.as_str()) {
        return false;
    }
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'))
}

/// Validates a URL for `shell.openExternal` against the default schemes plus any extra allowed schemes.
pub fn validate_external_url(raw: &str, extra_schemes: &[String]) -> bool {
    if raw.is_empty()
        || raw.len() > MAX_URL_BYTES
        || raw.trim() != raw
        || has_control_chars(raw)
        || raw.starts_with('-')
    {
        return false;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    let scheme = parsed.scheme();
    if DISALLOWED_SCHEMES.contains(&scheme) {
        return false;
    }
    let allowed = DEFAULT_ALLOWED_SCHEMES.contains(&scheme)
        || extra_schemes
            .iter()
            .any(|s| valid_scheme_name(s) && s.eq_ignore_ascii_case(scheme));
    if !allowed {
        return false;
    }
    match scheme {
        "http" | "https" => parsed.has_host(),
        "mailto" => !parsed.path().is_empty(),
        _ => true,
    }
}

/// Validates an absolute host filesystem path string for `shell.*` path methods.
pub fn validate_shell_path(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_PATH_BYTES
        && !has_control_chars(raw)
        && Path::new(raw).is_absolute()
}

/// Returns true if the path's extension matches a blocked executable or launcher format.
pub fn is_blocked_executable_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| BLOCKED_EXECUTABLE_EXTENSIONS.contains(&ext.as_str()))
}

/// Parameters for `shell.openExternal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenExternalRequest {
    pub url: String,
}

/// Parameters for `shell.openPath`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenPathRequest {
    pub path: String,
}

impl OpenPathRequest {
    pub fn valid(&self) -> bool {
        validate_shell_path(&self.path)
    }
}

/// Parameters for `shell.showItemInFolder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShowItemInFolderRequest {
    pub path: String,
}

impl ShowItemInFolderRequest {
    pub fn valid(&self) -> bool {
        validate_shell_path(&self.path)
    }
}

/// Parameters for `shell.trashItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrashItemRequest {
    pub path: String,
}

impl TrashItemRequest {
    pub fn valid(&self) -> bool {
        validate_shell_path(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_default_and_custom_external_urls() {
        assert!(validate_external_url("https://example.com/report?a=1", &[]));
        assert!(validate_external_url("http://localhost:8080/", &[]));
        assert!(validate_external_url("mailto:user@example.com", &[]));
        assert!(!validate_external_url("file:///etc/passwd", &[]));
        assert!(!validate_external_url("javascript:alert(1)", &[]));
        assert!(!validate_external_url("data:text/html,hi", &[]));
        assert!(!validate_external_url("ftp://example.com/file", &[]));
        assert!(!validate_external_url("https://", &[]));
        assert!(!validate_external_url("mailto:", &[]));
        assert!(!validate_external_url("https://example.com/\nfoo", &[]));
        assert!(!validate_external_url(" https://example.com", &[]));

        let custom = vec!["vscode".to_string(), "file".to_string()];
        assert!(validate_external_url("vscode://file/tmp/a", &custom));
        assert!(!validate_external_url("file:///tmp/a", &custom));
    }

    #[test]
    fn validates_scheme_names() {
        assert!(valid_scheme_name("vscode"));
        assert!(valid_scheme_name("my-app+1.0"));
        assert!(!valid_scheme_name(""));
        assert!(!valid_scheme_name("1abc"));
        assert!(!valid_scheme_name("file"));
        assert!(!valid_scheme_name("javascript"));
        assert!(!valid_scheme_name("bad scheme"));
    }

    #[test]
    fn validates_paths_and_executable_extensions() {
        assert!(validate_shell_path("/tmp/report.pdf"));
        assert!(!validate_shell_path("relative/report.pdf"));
        assert!(!validate_shell_path(""));
        assert!(!validate_shell_path("/tmp/bad\npath"));

        assert!(is_blocked_executable_extension(Path::new(
            "/tmp/app.desktop"
        )));
        assert!(is_blocked_executable_extension(Path::new("/tmp/run.SH")));
        assert!(is_blocked_executable_extension(Path::new(
            "/tmp/tool.AppImage"
        )));
        assert!(is_blocked_executable_extension(Path::new("/tmp/setup.exe")));
        assert!(!is_blocked_executable_extension(Path::new(
            "/tmp/report.pdf"
        )));
        assert!(!is_blocked_executable_extension(Path::new(
            "/tmp/notes.txt"
        )));
    }
}
