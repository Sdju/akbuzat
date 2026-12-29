//! Single-chord global shortcuts. Numeric values follow Qt::KeyboardModifier and Qt::Key.
use crate::tray::{validate_action, TrayAction};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShortcutMode {
    #[default]
    Trigger,
    Hold,
}

impl ShortcutMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trigger => "trigger",
            Self::Hold => "hold",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    pub id: String,
    pub keys: String,
    pub action: TrayAction,
    #[serde(default)]
    pub mode: ShortcutMode,
}

impl Shortcut {
    pub fn validate(&self) -> Result<i32, &'static str> {
        if self.id.is_empty()
            || self.id.len() > 128
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("invalid shortcut id");
        }
        validate_action(&self.action)?;
        if self.mode == ShortcutMode::Hold && !matches!(self.action, TrayAction::Event { .. }) {
            return Err("hold mode requires event action");
        }
        chord(&self.keys).ok_or("invalid shortcut keys")
    }

    pub fn xdg_trigger(&self) -> Option<String> {
        xdg_trigger_for_keys(&self.keys)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutFeatureSupport {
    pub register: bool,
    pub hold: bool,
    pub capture: bool,
    pub mouse: bool,
    pub scancodes: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutCapabilities {
    pub available: bool,
    pub backend: String,
    pub features: ShortcutFeatureSupport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ShortcutCapabilities {
    pub fn kglobalaccel() -> Self {
        Self {
            available: true,
            backend: "kglobalaccel".into(),
            features: ShortcutFeatureSupport {
                register: true,
                hold: true,
                capture: false,
                mouse: false,
                scancodes: false,
            },
            reason: None,
        }
    }

    pub fn portal() -> Self {
        Self {
            available: true,
            backend: "portal".into(),
            features: ShortcutFeatureSupport {
                register: true,
                hold: true,
                capture: false,
                mouse: false,
                scancodes: false,
            },
            reason: None,
        }
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            backend: "none".into(),
            features: ShortcutFeatureSupport::default(),
            reason: Some(reason.into()),
        }
    }
}

impl Default for ShortcutCapabilities {
    fn default() -> Self {
        Self::unavailable("shortcut backend not initialized")
    }
}

struct ParsedKeys {
    qt_code: i32,
    ctrl: bool,
    alt: bool,
    super_key: bool,
    shift: bool,
    xdg_key: String,
}

fn parse_keys(keys: &str) -> Option<ParsedKeys> {
    let mut parts = keys.rsplit('+');
    let key = parts.next()?;
    let (code, xdg_key) = match key {
        "Space" => (0x20, "space".to_owned()),
        "Escape" => (0x01000000, "Escape".to_owned()),
        "Tab" => (0x01000001, "Tab".to_owned()),
        "Backspace" => (0x01000003, "BackSpace".to_owned()),
        "Enter" | "Return" => (0x01000004, "Return".to_owned()),
        "Insert" => (0x01000006, "Insert".to_owned()),
        "Delete" => (0x01000007, "Delete".to_owned()),
        "Pause" => (0x01000008, "Pause".to_owned()),
        "PrintScreen" => (0x01000009, "Print".to_owned()),
        "Home" => (0x01000010, "Home".to_owned()),
        "End" => (0x01000011, "End".to_owned()),
        "Left" => (0x01000012, "Left".to_owned()),
        "Up" => (0x01000013, "Up".to_owned()),
        "Right" => (0x01000014, "Right".to_owned()),
        "Down" => (0x01000015, "Down".to_owned()),
        "PageUp" => (0x01000016, "Page_Up".to_owned()),
        "PageDown" => (0x01000017, "Page_Down".to_owned()),
        "Minus" => (0x2d, "minus".to_owned()),
        "Equal" => (0x3d, "equal".to_owned()),
        "BracketLeft" => (0x5b, "bracketleft".to_owned()),
        "BracketRight" => (0x5d, "bracketright".to_owned()),
        "Backslash" => (0x5c, "backslash".to_owned()),
        "Semicolon" => (0x3b, "semicolon".to_owned()),
        "Quote" => (0x27, "apostrophe".to_owned()),
        "Comma" => (0x2c, "comma".to_owned()),
        "Period" => (0x2e, "period".to_owned()),
        "Slash" => (0x2f, "slash".to_owned()),
        "Grave" => (0x60, "grave".to_owned()),
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => {
            let b = key.as_bytes()[0];
            (
                b.to_ascii_uppercase() as i32,
                (b.to_ascii_lowercase() as char).to_string(),
            )
        }
        _ => {
            let n = key
                .strip_prefix('F')?
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=24).contains(n))?;
            (0x01000030 + n as i32 - 1, format!("F{n}"))
        }
    };
    let mut mask = 0;
    let mut ctrl = false;
    let mut alt = false;
    let mut super_key = false;
    let mut shift = false;
    for part in parts {
        let flag = match part {
            "Ctrl" => {
                ctrl = true;
                0x04000000
            }
            "Alt" => {
                alt = true;
                0x08000000
            }
            "Super" => {
                super_key = true;
                0x10000000
            }
            "Shift" => {
                shift = true;
                0x02000000
            }
            _ => return None,
        };
        if mask & flag != 0 {
            return None;
        }
        mask |= flag;
    }
    if mask & 0x1c000000 == 0 {
        return None;
    }
    Some(ParsedKeys {
        qt_code: code | mask,
        ctrl,
        alt,
        super_key,
        shift,
        xdg_key,
    })
}

fn chord(keys: &str) -> Option<i32> {
    parse_keys(keys).map(|p| p.qt_code)
}

pub fn xdg_trigger_for_keys(keys: &str) -> Option<String> {
    let parsed = parse_keys(keys)?;
    let mut parts = Vec::with_capacity(5);
    if parsed.ctrl {
        parts.push("CTRL");
    }
    if parsed.alt {
        parts.push("ALT");
    }
    if parsed.super_key {
        parts.push("LOGO");
    }
    if parsed.shift {
        parts.push("SHIFT");
    }
    parts.push(&parsed.xdg_key);
    Some(parts.join("+"))
}

#[test]
fn qt_chords() {
    assert_eq!(chord("Ctrl+Alt+Space"), Some(0x0c000020));
    assert_eq!(chord("Super+Shift+F12"), Some(0x1300003b));
    assert_eq!(chord("Alt+Ctrl+p"), chord("Ctrl+Alt+P"));
    assert_eq!(chord("Ctrl+Enter"), Some(0x05000004));
    assert_eq!(chord("Ctrl+Return"), chord("Ctrl+Enter"));
    assert_eq!(chord("Super+Grave"), Some(0x10000060));
    assert_eq!(chord("Alt+PageUp"), Some(0x09000016));
    assert_eq!(
        xdg_trigger_for_keys("Alt+Ctrl+Space"),
        Some("CTRL+ALT+space".to_owned())
    );
    assert_eq!(
        xdg_trigger_for_keys("Super+Shift+F12"),
        Some("LOGO+SHIFT+F12".to_owned())
    );
    assert_eq!(
        xdg_trigger_for_keys("Ctrl+PageDown"),
        Some("CTRL+Page_Down".to_owned())
    );
    for bad in [
        "P",
        "Shift+P",
        "Ctrl+Ctrl+P",
        "Alt+",
        "Super+F25",
        "Meta+Space",
    ] {
        assert_eq!(chord(bad), None);
        assert_eq!(xdg_trigger_for_keys(bad), None);
    }
}

#[test]
fn hold_mode_requires_event_action() {
    let valid = Shortcut {
        id: "dictate".into(),
        keys: "Ctrl+Alt+Space".into(),
        action: TrayAction::Event {
            id: "dictate".into(),
            data: None,
        },
        mode: ShortcutMode::Hold,
    };
    assert!(valid.validate().is_ok());

    let invalid = Shortcut {
        id: "open".into(),
        keys: "Ctrl+Alt+O".into(),
        action: TrayAction::AppStart,
        mode: ShortcutMode::Hold,
    };
    assert_eq!(invalid.validate(), Err("hold mode requires event action"));
}
