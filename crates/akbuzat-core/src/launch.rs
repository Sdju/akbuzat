//! Launch context, relaunch dispatch, and URL protocol registration contracts (`launch.*`).

use serde::{Deserialize, Serialize};
use std::path::Path;
use url::Url;

pub const MAX_LAUNCH_URL_BYTES: usize = 4096;
pub const MAX_LAUNCH_ARGS: usize = 64;
pub const MAX_LAUNCH_ARG_BYTES: usize = 4096;
pub const MAX_LAUNCH_FILES: usize = 64;
pub const MAX_LAUNCH_PATH_BYTES: usize = 4096;
pub const MAX_PROTOCOLS_PER_APP: usize = 16;
pub const LAUNCH_QUEUE_LIMIT: usize = 32;
pub const LAUNCH_QUEUE_TTL_SECS: u64 = 30;

/// Built-in or dangerous schemes that applications cannot claim via `launch.registerProtocol`.
const RESERVED_PROTOCOL_SCHEMES: &[&str] = &[
    "about",
    "blob",
    "chrome",
    "chrome-extension",
    "data",
    "dav",
    "davs",
    "edge",
    "file",
    "ftp",
    "ftps",
    "geo",
    "http",
    "https",
    "irc",
    "ircs",
    "javascript",
    "magnet",
    "mailto",
    "moz-extension",
    "news",
    "nfs",
    "sftp",
    "smb",
    "sms",
    "ssh",
    "tel",
    "urn",
    "vbscript",
    "view-source",
    "ws",
    "wss",
];

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Validates and normalizes a custom URL protocol scheme name (lowercase RFC 3986, 2..=32 chars).
pub fn normalize_protocol_scheme(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.trim() != raw || has_control_chars(raw) {
        return None;
    }
    let scheme = raw.to_ascii_lowercase();
    if scheme.len() < 2 || scheme.len() > 32 || RESERVED_PROTOCOL_SCHEMES.contains(&scheme.as_str())
    {
        return None;
    }
    let mut bytes = scheme.bytes();
    let first = bytes.next()?;
    if !first.is_ascii_lowercase() {
        return None;
    }
    if !bytes
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    Some(scheme)
}

/// Validates an incoming launch URL and returns its normalized custom scheme.
pub fn validate_launch_url(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_LAUNCH_URL_BYTES
        || raw.trim() != raw
        || has_control_chars(raw)
        || raw.starts_with('-')
    {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    normalize_protocol_scheme(parsed.scheme())
}

/// Validates an untrusted launch argument string.
pub fn validate_launch_arg(raw: &str) -> bool {
    raw.len() <= MAX_LAUNCH_ARG_BYTES && !has_control_chars(raw)
}

/// Validates an untrusted absolute file path string for launch delivery.
pub fn validate_launch_file_path(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_LAUNCH_PATH_BYTES
        && !has_control_chars(raw)
        && Path::new(raw).is_absolute()
}

/// A single launch or relaunch delivery payload sent to an application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPayload {
    pub id: String,
    pub app: String,
    pub cold_start: bool,
    pub received_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

/// Current instance launch context returned by `launch.info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchInfo {
    pub app: String,
    pub instance_id: String,
    pub started_at: u64,
    pub protocols: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial: Option<LaunchPayload>,
}

/// Parameters for `launch.dispatch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LaunchDispatchRequest {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

/// Result of `launch.registerProtocol` and `launch.unregisterProtocol`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolRegistration {
    pub id: String,
    pub scheme: String,
    pub registered: bool,
    pub changed: bool,
}

/// Result of `launch.isProtocolRegistered`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolStatus {
    pub app: String,
    pub scheme: String,
    pub registered: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_normalizes_protocol_schemes() {
        assert_eq!(
            normalize_protocol_scheme("Projector"),
            Some("projector".into())
        );
        assert_eq!(
            normalize_protocol_scheme("my-app+1.0"),
            Some("my-app+1.0".into())
        );
        for invalid in [
            "",
            "a",
            "1app",
            " projector",
            "projector ",
            "bad scheme",
            "bad\nscheme",
            "http",
            "HTTPS",
            "file",
            "mailto",
            "javascript",
            "data",
            "ws",
            "wss",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert_eq!(
                normalize_protocol_scheme(invalid),
                None,
                "expected invalid: {invalid:?}"
            );
        }
    }

    #[test]
    fn validates_launch_urls_args_and_paths() {
        assert_eq!(
            validate_launch_url("projector://open?path=/home/user/demo"),
            Some("projector".into())
        );
        assert_eq!(
            validate_launch_url("MY-APP://task/42#top"),
            Some("my-app".into())
        );
        for invalid in [
            "",
            "not-a-url",
            "https://example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            " projector://open",
            "-projector://open",
            "projector://open\nbar",
        ] {
            assert_eq!(
                validate_launch_url(invalid),
                None,
                "expected invalid url: {invalid:?}"
            );
        }

        assert!(validate_launch_arg("--project=demo"));
        assert!(!validate_launch_arg("bad\0arg"));
        assert!(!validate_launch_arg("bad\narg"));

        assert!(validate_launch_file_path("/tmp/example.txt"));
        assert!(!validate_launch_file_path("relative/example.txt"));
        assert!(!validate_launch_file_path(""));
        assert!(!validate_launch_file_path("/tmp/bad\nfile"));
    }
}
