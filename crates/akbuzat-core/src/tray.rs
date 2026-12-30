//! Declarative and dynamic system tray specifications, validation, and PNG icon decoding.

use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

const MAX_TITLE_LEN: usize = 128;
const MAX_TOOLTIP_LEN: usize = 512;
const MAX_ID_LEN: usize = 128;
const MAX_LABEL_LEN: usize = 256;
const MAX_MENU_ITEMS: usize = 64;
const MAX_MENU_DEPTH: usize = 4;
const MAX_ICON_BASE64_LEN: usize = 1024 * 1024;
const MAX_ICON_DIMENSION: u32 = 512;

fn default_true() -> bool {
    true
}

/// Visibility/attention state of a system tray item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayStatus {
    #[default]
    Active,
    Passive,
    Attention,
}

impl TrayStatus {
    pub fn as_sni_str(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Passive => "Passive",
            Self::Attention => "NeedsAttention",
        }
    }
}

/// Icon source for a tray item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TrayIcon {
    Path {
        path: String,
    },
    PngBase64 {
        #[serde(rename = "pngBase64")]
        png_base64: String,
    },
    Name {
        name: String,
    },
    Auto(String),
}

/// Action executed when a tray icon or menu item is activated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TrayAction {
    /// Open `https://<app>.ak.localhost:8443<path>` in the user's browser.
    OpenUrl {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Open `https://<app>.ak.localhost:8443<path>` in an app window (falling back to the browser).
    OpenWindow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Start the application process if stopped.
    AppStart,
    /// Stop the application process.
    AppStop,
    /// Stop and restart the application process.
    AppRestart,
    /// Emit a `tray.action.<app>` event to subscribed listeners.
    Event {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
    },
}

/// A single entry in a tray context menu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TrayMenuItem {
    Separator {
        separator: bool,
    },
    Item {
        id: String,
        label: String,
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<TrayAction>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<TrayMenuItem>,
    },
}

/// Complete tray presentation and menu specification for an application.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TraySpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<TrayIcon>,
    #[serde(default)]
    pub status: TrayStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click: Option<TrayAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<TrayMenuItem>,
}

impl TraySpec {
    /// Validates all string lengths, action safety, icon size bounds, and menu structure.
    pub fn validate(&self) -> std::result::Result<(), &'static str> {
        if let Some(title) = &self.title {
            if title.is_empty() || title.len() > MAX_TITLE_LEN {
                return Err("invalid tray title");
            }
        }
        if let Some(tooltip) = &self.tooltip {
            if tooltip.len() > MAX_TOOLTIP_LEN {
                return Err("invalid tray tooltip");
            }
        }
        if let Some(icon) = &self.icon {
            validate_icon(icon)?;
        }
        if let Some(click) = &self.click {
            validate_action(click)?;
        }
        let mut ids = HashSet::new();
        let mut count = 0usize;
        validate_items(&self.items, 1, &mut count, &mut ids)?;
        Ok(())
    }

    /// Looks up a menu item's effective action by its `id`.
    pub fn find_item_action(&self, target_id: &str) -> Option<TrayAction> {
        find_in_items(&self.items, target_id)
    }
}

fn find_in_items(items: &[TrayMenuItem], target_id: &str) -> Option<TrayAction> {
    for item in items {
        if let TrayMenuItem::Item {
            id, action, items, ..
        } = item
        {
            if id == target_id {
                return Some(action.clone().unwrap_or_else(|| TrayAction::Event {
                    id: id.clone(),
                    data: None,
                }));
            }
            if let Some(found) = find_in_items(items, target_id) {
                return Some(found);
            }
        }
    }
    None
}

fn validate_icon(icon: &TrayIcon) -> std::result::Result<(), &'static str> {
    match icon {
        TrayIcon::Path { path } | TrayIcon::Name { name: path } | TrayIcon::Auto(path) => {
            if path.is_empty() || path.len() > 1024 {
                return Err("invalid tray icon");
            }
        }
        TrayIcon::PngBase64 { png_base64 } => {
            if png_base64.is_empty() || png_base64.len() > MAX_ICON_BASE64_LEN {
                return Err("invalid tray icon payload");
            }
        }
    }
    Ok(())
}

pub fn validate_action(action: &TrayAction) -> std::result::Result<(), &'static str> {
    match action {
        TrayAction::OpenUrl { path: Some(path) } => {
            if !path.starts_with('/') || path.len() > 1024 {
                return Err("open_url path must start with '/'");
            }
        }
        TrayAction::OpenWindow { path: Some(path) } => {
            if !crate::window::validate_window_path(path) {
                return Err("open_window path must be a safe relative path starting with '/'");
            }
        }
        TrayAction::Event { id, .. } => {
            if id.is_empty() || id.len() > MAX_ID_LEN {
                return Err("invalid tray event id");
            }
        }
        TrayAction::OpenUrl { path: None }
        | TrayAction::OpenWindow { path: None }
        | TrayAction::AppStart
        | TrayAction::AppStop
        | TrayAction::AppRestart => {}
    }
    Ok(())
}

fn validate_items<'a>(
    items: &'a [TrayMenuItem],
    depth: usize,
    count: &mut usize,
    ids: &mut HashSet<&'a str>,
) -> std::result::Result<(), &'static str> {
    if depth > MAX_MENU_DEPTH {
        return Err("tray menu nesting too deep");
    }
    for item in items {
        *count += 1;
        if *count > MAX_MENU_ITEMS {
            return Err("too many tray menu items");
        }
        match item {
            TrayMenuItem::Separator { separator } => {
                if !separator {
                    return Err("separator must be true");
                }
            }
            TrayMenuItem::Item {
                id,
                label,
                action,
                items: children,
                ..
            } => {
                if id.is_empty() || id.len() > MAX_ID_LEN {
                    return Err("invalid tray menu item id");
                }
                if !ids.insert(id.as_str()) {
                    return Err("duplicate tray menu item id");
                }
                if label.is_empty() || label.len() > MAX_LABEL_LEN {
                    return Err("invalid tray menu item label");
                }
                if let Some(action) = action {
                    validate_action(action)?;
                }
                if !children.is_empty() {
                    validate_items(children, depth + 1, count, ids)?;
                }
            }
        }
    }
    Ok(())
}

/// Decoded RGBA8 icon image ready for native tray backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedIcon {
    /// Converts RGBA8 pixels into network-byte-order ARGB32 required by Linux SNI `IconPixmap`.
    pub fn to_argb32(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgba.len());
        for px in self.rgba.chunks_exact(4) {
            out.push(px[3]);
            out.push(px[0]);
            out.push(px[1]);
            out.push(px[2]);
        }
        out
    }
}

/// Decodes a PNG image into 8-bit RGBA pixels with dimension bounds.
pub fn decode_png_rgba(bytes: &[u8]) -> Result<DecodedIcon> {
    if bytes.len() > MAX_ICON_BASE64_LEN {
        return Err("tray icon PNG too large".into());
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    if info.width == 0
        || info.height == 0
        || info.width > MAX_ICON_DIMENSION
        || info.height > MAX_ICON_DIMENSION
    {
        return Err("tray icon dimensions out of bounds".into());
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buf)?;
    let raw = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((frame.width * frame.height * 4) as usize);
            for px in raw.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((frame.width * frame.height * 4) as usize);
            for px in raw.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((frame.width * frame.height * 4) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => return Err("unexpected indexed PNG after expansion".into()),
    };
    Ok(DecodedIcon {
        width: frame.width,
        height: frame.height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_tray_spec_and_rejects_bad_paths_or_duplicates() {
        let valid: TraySpec = serde_json::from_value(json!({
            "title": "My IDE",
            "tooltip": "Workspace",
            "icon": "icon.png",
            "status": "active",
            "click": { "type": "open_url", "path": "/" },
            "items": [
                { "id": "open", "label": "Open", "action": { "type": "open_url", "path": "/editor" } },
                { "separator": true },
                { "id": "toggle", "label": "Watch", "checked": true },
                { "id": "stop", "label": "Stop", "action": { "type": "app_stop" } }
            ]
        }))
        .unwrap();
        assert!(valid.validate().is_ok());
        assert_eq!(
            valid.find_item_action("toggle"),
            Some(TrayAction::Event {
                id: "toggle".into(),
                data: None
            })
        );

        let bad_url: TraySpec = serde_json::from_value(json!({
            "click": { "type": "open_url", "path": "javascript:alert(1)" }
        }))
        .unwrap();
        assert!(bad_url.validate().is_err());

        let dup_id: TraySpec = serde_json::from_value(json!({
            "items": [
                { "id": "a", "label": "One" },
                { "id": "a", "label": "Two" }
            ]
        }))
        .unwrap();
        assert!(dup_id.validate().is_err());
    }

    #[test]
    fn decodes_png_to_rgba_and_argb32() {
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&[10, 20, 30, 40]).unwrap();
        }
        let icon = decode_png_rgba(&png_bytes).unwrap();
        assert_eq!(icon.width, 1);
        assert_eq!(icon.height, 1);
        assert_eq!(icon.rgba, vec![10, 20, 30, 40]);
        assert_eq!(icon.to_argb32(), vec![40, 10, 20, 30]);
    }
}
