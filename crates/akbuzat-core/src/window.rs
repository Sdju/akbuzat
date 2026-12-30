//! Application window opening contracts, configuration, and parameter validation.

use serde::{Deserialize, Serialize};

pub const MIN_WINDOW_DIMENSION: u32 = 200;
pub const MAX_WINDOW_DIMENSION: u32 = 16384;
pub const MAX_WINDOW_PATH_LEN: usize = 1024;
pub const MAX_PROFILE_NAME_LEN: usize = 64;

/// How an application URL should be opened.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    /// Open in a regular browser tab via the OS default browser.
    #[default]
    Tab,
    /// Open in a dedicated chromeless browser window (`--app=<url>`), falling back to `tab`.
    App,
}

impl WindowMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tab => "tab",
            Self::App => "app",
        }
    }
}

fn default_window_config_mode() -> WindowMode {
    WindowMode::App
}

fn default_window_browser() -> String {
    "auto".to_owned()
}

fn is_default_window_browser(v: &str) -> bool {
    v.eq_ignore_ascii_case("auto")
}

/// Declarative per-application window configuration (`[apps.window]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowConfig {
    #[serde(default = "default_window_config_mode")]
    pub mode: WindowMode,
    #[serde(
        default = "default_window_browser",
        skip_serializing_if = "is_default_window_browser"
    )]
    pub browser: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            mode: default_window_config_mode(),
            browser: default_window_browser(),
            width: None,
            height: None,
            profile: None,
        }
    }
}

impl WindowConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if normalize_window_browser(&self.browser).is_none() {
            return Err(
                "invalid window.browser: expected auto, system, chromium, chrome, brave, edge, or vivaldi",
            );
        }
        validate_window_dimensions(self.width, self.height)?;
        if let Some(profile) = self.profile.as_deref() {
            if !validate_window_profile(profile) {
                return Err("invalid window.profile");
            }
        }
        Ok(())
    }
}

/// Optional parameters for `windows.open` and `apps.open`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowOpenOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<WindowMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl WindowOpenOptions {
    pub fn validate(&self) -> Result<(), &'static str> {
        if let Some(path) = self.path.as_deref() {
            if !validate_window_path(path) {
                return Err("window path must be a safe relative path starting with '/'");
            }
        }
        if let Some(browser) = self.browser.as_deref() {
            if normalize_window_browser(browser).is_none() {
                return Err("invalid window browser");
            }
        }
        validate_window_dimensions(self.width, self.height)?;
        if let Some(profile) = self.profile.as_deref() {
            if !validate_window_profile(profile) {
                return Err("invalid window profile");
            }
        }
        Ok(())
    }
}

/// Result returned by `windows.open` and `apps.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowOpenResult {
    pub id: String,
    pub url: String,
    pub mode: WindowMode,
    pub requested_mode: WindowMode,
    pub browser: String,
    pub fallback: bool,
}

/// Normalizes a configured or requested browser family identifier.
pub fn normalize_window_browser(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Some("auto"),
        "system" => Some("system"),
        "chromium" => Some("chromium"),
        "chrome" => Some("chrome"),
        "brave" => Some("brave"),
        "edge" => Some("edge"),
        "vivaldi" => Some("vivaldi"),
        _ => None,
    }
}

/// Validates a relative in-app URL path (must start with `/`, not `//`, no control chars or `\`).
pub fn validate_window_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= MAX_WINDOW_PATH_LEN
        && !path.contains('\\')
        && !path.contains(char::is_control)
        && !path.contains(char::is_whitespace)
}

/// Validates optional window dimensions. When provided, both width and height must be in range.
pub fn validate_window_dimensions(
    width: Option<u32>,
    height: Option<u32>,
) -> Result<(), &'static str> {
    match (width, height) {
        (None, None) => Ok(()),
        (Some(_), None) | (None, Some(_)) => Err("window width and height must both be set"),
        (Some(w), Some(h)) => {
            if !(MIN_WINDOW_DIMENSION..=MAX_WINDOW_DIMENSION).contains(&w)
                || !(MIN_WINDOW_DIMENSION..=MAX_WINDOW_DIMENSION).contains(&h)
            {
                return Err("window dimensions out of bounds");
            }
            Ok(())
        }
    }
}

/// Validates a Chromium profile identifier (`isolated` or a safe profile directory name).
pub fn validate_window_profile(profile: &str) -> bool {
    let trimmed = profile.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_PROFILE_NAME_LEN
        || trimmed != profile
        || trimmed.starts_with('.')
        || trimmed.starts_with('-')
        || trimmed.contains("..")
    {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_paths_browsers_dimensions_and_profiles() {
        assert!(validate_window_path("/"));
        assert!(validate_window_path("/settings?tab=general#top"));
        assert!(!validate_window_path(""));
        assert!(!validate_window_path("settings"));
        assert!(!validate_window_path("//evil.example"));
        assert!(!validate_window_path("/a\\b"));
        assert!(!validate_window_path("/bad path"));
        assert!(!validate_window_path("/bad\npath"));

        for b in [
            "auto", "system", "chromium", "chrome", "brave", "edge", "vivaldi", "CHROME",
        ] {
            assert!(normalize_window_browser(b).is_some(), "expected valid: {b}");
        }
        assert!(normalize_window_browser("/usr/bin/chromium").is_none());
        assert!(normalize_window_browser("firefox").is_none());

        assert!(validate_window_dimensions(None, None).is_ok());
        assert!(validate_window_dimensions(Some(1280), Some(900)).is_ok());
        assert!(validate_window_dimensions(Some(1280), None).is_err());
        assert!(validate_window_dimensions(Some(100), Some(900)).is_err());
        assert!(validate_window_dimensions(Some(1280), Some(20000)).is_err());

        assert!(validate_window_profile("isolated"));
        assert!(validate_window_profile("Profile 1"));
        assert!(validate_window_profile("Default"));
        assert!(!validate_window_profile(""));
        assert!(!validate_window_profile("--user-data-dir=/tmp"));
        assert!(!validate_window_profile("../other"));
        assert!(!validate_window_profile("a/b"));
        assert!(!validate_window_profile(" leading"));
    }

    #[test]
    fn validates_window_config() {
        let cfg = WindowConfig {
            mode: WindowMode::App,
            browser: "auto".into(),
            width: Some(1280),
            height: Some(900),
            profile: Some("Profile 1".into()),
        };
        assert!(cfg.validate().is_ok());

        let bad = WindowConfig {
            browser: "custom-cmd".into(),
            ..Default::default()
        };
        assert!(bad.validate().is_err());
    }
}
