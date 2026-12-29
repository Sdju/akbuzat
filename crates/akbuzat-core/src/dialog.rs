//! Native file dialog request/response contracts and validation rules.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MAX_TITLE_BYTES: usize = 256;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_NAME_BYTES: usize = 255;
pub const MAX_FILTERS: usize = 16;
pub const MAX_FILTER_NAME_BYTES: usize = 128;
pub const MAX_FILTER_EXTENSIONS: usize = 32;
pub const MAX_EXTENSION_BYTES: usize = 32;

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn valid_optional_title(title: Option<&str>) -> bool {
    match title {
        None => true,
        Some(raw) => {
            let trimmed = raw.trim();
            !trimmed.is_empty() && raw.len() <= MAX_TITLE_BYTES && !has_control_chars(raw)
        }
    }
}

fn valid_optional_default_path(path: Option<&str>) -> bool {
    match path {
        None => true,
        Some(raw) => {
            !raw.is_empty()
                && raw.len() <= MAX_PATH_BYTES
                && !has_control_chars(raw)
                && Path::new(raw).is_absolute()
        }
    }
}

fn valid_optional_default_name(name: Option<&str>) -> bool {
    match name {
        None => true,
        Some(raw) => {
            !raw.is_empty()
                && raw.len() <= MAX_NAME_BYTES
                && !has_control_chars(raw)
                && !raw.contains('/')
                && !raw.contains('\\')
                && raw != "."
                && raw != ".."
        }
    }
}

fn valid_extension(ext: &str) -> bool {
    !ext.is_empty()
        && ext.len() <= MAX_EXTENSION_BYTES
        && !ext.starts_with('.')
        && !ext.ends_with('.')
        && !ext.contains("..")
        && ext
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// File type filter displayed in native open/save dialogs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

impl FileFilter {
    pub fn valid(&self) -> bool {
        let trimmed = self.name.trim();
        !trimmed.is_empty()
            && self.name.len() <= MAX_FILTER_NAME_BYTES
            && !has_control_chars(&self.name)
            && !self.extensions.is_empty()
            && self.extensions.len() <= MAX_FILTER_EXTENSIONS
            && self.extensions.iter().all(|ext| valid_extension(ext))
    }
}

fn valid_filters(filters: &[FileFilter]) -> bool {
    filters.len() <= MAX_FILTERS && filters.iter().all(FileFilter::valid)
}

/// Parameters for `dialogs.pickDirectory`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PickDirectoryRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
}

impl PickDirectoryRequest {
    pub fn valid(&self) -> bool {
        valid_optional_title(self.title.as_deref())
            && valid_optional_default_path(self.default_path.as_deref())
    }
}

/// Parameters for `dialogs.openFiles`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenFilesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<FileFilter>,
}

impl OpenFilesRequest {
    pub fn valid(&self) -> bool {
        valid_optional_title(self.title.as_deref())
            && valid_optional_default_path(self.default_path.as_deref())
            && valid_filters(&self.filters)
    }
}

/// Parameters for `dialogs.saveFile`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveFileRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<FileFilter>,
}

impl SaveFileRequest {
    pub fn valid(&self) -> bool {
        valid_optional_title(self.title.as_deref())
            && valid_optional_default_path(self.default_path.as_deref())
            && valid_optional_default_name(self.default_name.as_deref())
            && valid_filters(&self.filters)
    }
}

/// Result of `dialogs.pickDirectory`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickDirectoryResult {
    pub canceled: bool,
    pub path: Option<String>,
}

impl PickDirectoryResult {
    pub fn canceled() -> Self {
        Self {
            canceled: true,
            path: None,
        }
    }

    pub fn selected(path: String) -> Self {
        Self {
            canceled: false,
            path: Some(path),
        }
    }
}

/// Result of `dialogs.openFiles`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFilesResult {
    pub canceled: bool,
    pub paths: Vec<String>,
}

impl OpenFilesResult {
    pub fn canceled() -> Self {
        Self {
            canceled: true,
            paths: Vec::new(),
        }
    }

    pub fn selected(paths: Vec<String>) -> Self {
        Self {
            canceled: false,
            paths,
        }
    }
}

/// Result of `dialogs.saveFile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveFileResult {
    pub canceled: bool,
    pub path: Option<String>,
}

impl SaveFileResult {
    pub fn canceled() -> Self {
        Self {
            canceled: true,
            path: None,
        }
    }

    pub fn selected(path: String) -> Self {
        Self {
            canceled: false,
            path: Some(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pick_open_and_save_requests() {
        assert!(PickDirectoryRequest::default().valid());
        assert!(PickDirectoryRequest {
            title: Some("Choose project".into()),
            default_path: Some("/tmp/my project".into()),
        }
        .valid());
        assert!(!PickDirectoryRequest {
            title: Some("   ".into()),
            default_path: None,
        }
        .valid());
        assert!(!PickDirectoryRequest {
            title: None,
            default_path: Some("relative/dir".into()),
        }
        .valid());

        assert!(OpenFilesRequest {
            title: Some("Open files".into()),
            default_path: Some("/tmp".into()),
            multiple: true,
            filters: vec![FileFilter {
                name: "Archives".into(),
                extensions: vec!["tar.gz".into(), "zip".into()],
            }],
        }
        .valid());
        assert!(!OpenFilesRequest {
            filters: vec![FileFilter {
                name: "Bad".into(),
                extensions: vec!["*.txt".into()],
            }],
            ..Default::default()
        }
        .valid());
        assert!(!OpenFilesRequest {
            filters: vec![FileFilter {
                name: "Empty".into(),
                extensions: vec![],
            }],
            ..Default::default()
        }
        .valid());

        assert!(SaveFileRequest {
            title: Some("Export".into()),
            default_path: Some("/tmp".into()),
            default_name: Some("отчёт 2026.pdf".into()),
            filters: vec![FileFilter {
                name: "PDF".into(),
                extensions: vec!["pdf".into()],
            }],
        }
        .valid());
        for bad_name in ["", ".", "..", "a/b.txt", "a\\b.txt", "bad\0name"] {
            assert!(
                !SaveFileRequest {
                    default_name: Some(bad_name.into()),
                    ..Default::default()
                }
                .valid(),
                "expected invalid default_name: {bad_name:?}"
            );
        }
    }
}

#[test]
fn dialog_http_deadline_leaves_time_for_cleanup() {
    use crate::rpc::default_http_timeout;
    for method in [
        "dialogs.pickDirectory",
        "dialogs.openFiles",
        "dialogs.saveFile",
    ] {
        assert_eq!(default_http_timeout(method).as_secs(), 330);
    }
    assert_eq!(default_http_timeout("apps.list").as_secs(), 60);
}
