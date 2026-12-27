//! Single-chord global shortcuts. Numeric values follow Qt::KeyboardModifier and Qt::Key.
use crate::tray::{validate_action, TrayAction};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    pub id: String,
    pub keys: String,
    pub action: TrayAction,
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
        chord(&self.keys).ok_or("invalid shortcut keys")
    }
}

fn chord(keys: &str) -> Option<i32> {
    let mut parts = keys.rsplit('+');
    let key = parts.next()?;
    let code = match key {
        "Space" => 32,
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => {
            key.as_bytes()[0].to_ascii_uppercase() as i32
        }
        _ => {
            0x01000030
                + key
                    .strip_prefix('F')?
                    .parse::<u8>()
                    .ok()
                    .filter(|n| (1..=24).contains(n))? as i32
                - 1
        }
    };
    let mut mask = 0;
    for part in parts {
        let flag = match part {
            "Ctrl" => 0x04000000,
            "Alt" => 0x08000000,
            "Super" => 0x10000000,
            "Shift" => 0x02000000,
            _ => return None,
        };
        if mask & flag != 0 {
            return None;
        }
        mask |= flag;
    }
    (mask & 0x1c000000 != 0).then_some(code | mask)
}

#[test]
fn qt_chords() {
    assert_eq!(chord("Ctrl+Alt+Space"), Some(0x0c000020));
    assert_eq!(chord("Super+Shift+F12"), Some(0x1300003b));
    assert_eq!(chord("Alt+Ctrl+p"), chord("Ctrl+Alt+P"));
    for bad in [
        "P",
        "Shift+P",
        "Ctrl+Ctrl+P",
        "Alt+",
        "Super+F25",
        "Meta+Space",
    ] {
        assert_eq!(chord(bad), None);
    }
}
