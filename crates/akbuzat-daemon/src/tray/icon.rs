//! Resolves tray icon specifications (file paths, base64 PNGs, or theme names) into backend assets.

use akbuzat_core::tray::{decode_png_rgba, DecodedIcon, TrayIcon};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Normalized icon payload consumed by platform tray backends.
#[derive(Debug, Clone, Default)]
pub struct ResolvedIcon {
    /// Theme icon name or file path when appropriate (used by Linux SNI `IconName`).
    pub name: Option<String>,
    /// Parent directory of a file-based icon (used by Linux SNI `IconThemePath`).
    pub theme_path: Option<String>,
    /// Absolute path to a PNG file on disk if available.
    pub file_path: Option<PathBuf>,
    /// Decoded RGBA8 bitmap for PNG icons (used by Linux `IconPixmap`, Windows `HICON`, macOS `NSImage`).
    pub decoded: Option<DecodedIcon>,
    /// Raw PNG bytes if loaded from file or base64 (useful for macOS helper).
    pub png_bytes: Option<Vec<u8>>,
}

pub fn resolve_icon(icon: Option<&TrayIcon>, cwd: &Path) -> ResolvedIcon {
    let Some(icon) = icon else {
        return ResolvedIcon::default();
    };
    match icon {
        TrayIcon::Name { name } => ResolvedIcon {
            name: Some(name.clone()),
            ..ResolvedIcon::default()
        },
        TrayIcon::PngBase64 { png_base64 } => resolve_base64_png(png_base64),
        TrayIcon::Path { path } => resolve_file(path, cwd),
        TrayIcon::Auto(value) => {
            if looks_like_path(value) {
                resolve_file(value, cwd)
            } else {
                let candidate = resolve_path(value, cwd);
                if candidate.is_file() {
                    resolve_file(value, cwd)
                } else {
                    ResolvedIcon {
                        name: Some(value.clone()),
                        ..ResolvedIcon::default()
                    }
                }
            }
        }
    }
}

fn looks_like_path(value: &str) -> bool {
    value.contains('/')
        || value.contains('\\')
        || value.ends_with(".png")
        || value.ends_with(".svg")
        || value.ends_with(".ico")
}

fn resolve_path(raw: &str, cwd: &Path) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    }
}

fn resolve_file(raw: &str, cwd: &Path) -> ResolvedIcon {
    let path = resolve_path(raw, cwd);
    let canonical = path.canonicalize().unwrap_or(path);
    let theme_path = canonical.parent().map(|p| p.to_string_lossy().into_owned());
    let name = Some(canonical.to_string_lossy().into_owned());
    let (decoded, png_bytes) = if canonical
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        match fs::read(&canonical) {
            Ok(bytes) => match decode_png_rgba(&bytes) {
                Ok(img) => (Some(img), Some(bytes)),
                Err(err) => {
                    eprintln!("tray icon decode failed ({}): {err}", canonical.display());
                    (None, None)
                }
            },
            Err(err) => {
                eprintln!("tray icon read failed ({}): {err}", canonical.display());
                (None, None)
            }
        }
    } else {
        (None, None)
    };
    ResolvedIcon {
        name,
        theme_path,
        file_path: Some(canonical),
        decoded,
        png_bytes,
    }
}

fn resolve_base64_png(raw: &str) -> ResolvedIcon {
    let encoded = raw
        .strip_prefix("data:image/png;base64,")
        .unwrap_or(raw)
        .trim();
    match STANDARD.decode(encoded) {
        Ok(bytes) => match decode_png_rgba(&bytes) {
            Ok(img) => ResolvedIcon {
                decoded: Some(img),
                png_bytes: Some(bytes),
                ..ResolvedIcon::default()
            },
            Err(err) => {
                eprintln!("tray base64 icon decode failed: {err}");
                ResolvedIcon::default()
            }
        },
        Err(err) => {
            eprintln!("tray base64 icon invalid: {err}");
            ResolvedIcon::default()
        }
    }
}
