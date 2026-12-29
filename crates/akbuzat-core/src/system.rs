//! Host system information and session capability contracts (`system.info`, `system.capabilities`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Host operating system, locale, and graphical session metadata returned by `system.info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub os: String,
    pub arch: String,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub locales: Vec<String>,
    pub graphical_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<String>,
}

/// Availability status of a single host capability for the current session and caller.
///
/// Explicitly separates OS target support (`os_supported`), runtime adapter health
/// (`adapter_available`), and caller authorization (`permitted`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityStatus {
    pub available: bool,
    pub os_supported: bool,
    pub adapter_available: bool,
    pub permitted: bool,
    pub backend: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub granted_permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl CapabilityStatus {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        os_supported: bool,
        adapter_available: bool,
        permitted: bool,
        backend: impl Into<String>,
        permissions: Vec<String>,
        granted_permissions: Vec<String>,
        reason: Option<String>,
    ) -> Self {
        let adapter_available = os_supported && adapter_available;
        Self {
            available: os_supported && adapter_available && permitted,
            os_supported,
            adapter_available,
            permitted,
            backend: backend.into(),
            permissions,
            granted_permissions,
            reason,
        }
    }
}

/// Aggregated host capability report returned by `system.capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCapabilities {
    pub graphical_session: bool,
    pub capabilities: BTreeMap<String, CapabilityStatus>,
}

/// Normalizes a POSIX or BCP 47 locale string (e.g. `ru_RU.UTF-8`, `sr_RS@latin`, `en-US`)
/// into a canonical BCP 47 language tag. Returns `None` for empty, `C`, `POSIX`, or invalid values.
pub fn normalize_locale_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Split off `@modifier` first, then `.codeset`.
    let (before_mod, modifier) = match trimmed.split_once('@') {
        Some((head, m)) => (head, Some(m.trim())),
        None => (trimmed, None),
    };
    let base = before_mod.split('.').next().unwrap_or("").trim();
    if base.is_empty() || base.eq_ignore_ascii_case("c") || base.eq_ignore_ascii_case("posix") {
        return None;
    }

    let raw_parts: Vec<&str> = base
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .collect();
    if raw_parts.is_empty() {
        return None;
    }

    let lang = raw_parts[0];
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }

    let mut script: Option<String> = None;
    let mut region: Option<String> = None;
    let mut variants: Vec<String> = Vec::new();

    for part in &raw_parts[1..] {
        if script.is_none()
            && region.is_none()
            && part.len() == 4
            && part.bytes().all(|b| b.is_ascii_alphabetic())
        {
            let mut chars = part.chars();
            let first = chars.next().unwrap().to_ascii_uppercase();
            let rest: String = chars.map(|c| c.to_ascii_lowercase()).collect();
            script = Some(format!("{first}{rest}"));
        } else if region.is_none()
            && ((part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
                || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())))
        {
            region = Some(part.to_ascii_uppercase());
        } else if (5..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            variants.push(part.to_ascii_lowercase());
        } else {
            return None;
        }
    }

    if script.is_none() {
        if let Some(m) = modifier {
            let mapped = match m.to_ascii_lowercase().as_str() {
                "latin" | "latn" => Some("Latn"),
                "cyrillic" | "cyrl" => Some("Cyrl"),
                "arabic" | "arab" => Some("Arab"),
                "devanagari" | "deva" => Some("Deva"),
                "hans" => Some("Hans"),
                "hant" => Some("Hant"),
                _ => None,
            };
            if let Some(s) = mapped {
                script = Some(s.to_owned());
            }
        }
    }

    let mut out = lang.to_ascii_lowercase();
    if let Some(s) = script {
        out.push('-');
        out.push_str(&s);
    }
    if let Some(r) = region {
        out.push('-');
        out.push_str(&r);
    }
    for v in variants {
        out.push('-');
        out.push_str(&v);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_posix_and_bcp47_locales() {
        assert_eq!(normalize_locale_tag("ru_RU.UTF-8"), Some("ru-RU".into()));
        assert_eq!(normalize_locale_tag("en_US.utf8"), Some("en-US".into()));
        assert_eq!(normalize_locale_tag("en-gb"), Some("en-GB".into()));
        assert_eq!(
            normalize_locale_tag("sr_RS.UTF-8@latin"),
            Some("sr-Latn-RS".into())
        );
        assert_eq!(
            normalize_locale_tag("zh_hans_cn"),
            Some("zh-Hans-CN".into())
        );
        assert_eq!(normalize_locale_tag("de_DE@euro"), Some("de-DE".into()));
        assert_eq!(normalize_locale_tag("es_419"), Some("es-419".into()));
        assert_eq!(normalize_locale_tag("fr"), Some("fr".into()));
        assert_eq!(normalize_locale_tag("C"), None);
        assert_eq!(normalize_locale_tag("C.UTF-8"), None);
        assert_eq!(normalize_locale_tag("POSIX"), None);
        assert_eq!(normalize_locale_tag(""), None);
        assert_eq!(normalize_locale_tag("bad/locale"), None);
    }

    #[test]
    fn capability_status_computes_available_from_all_three_axes() {
        let ok = CapabilityStatus::new(
            true,
            true,
            true,
            "portal",
            vec!["dialogs.open".into()],
            vec!["dialogs.open".into()],
            None,
        );
        assert!(ok.available);

        let no_perm = CapabilityStatus::new(
            true,
            true,
            false,
            "portal",
            vec!["dialogs.open".into()],
            vec![],
            None,
        );
        assert!(!no_perm.available);
        assert!(no_perm.os_supported);
        assert!(no_perm.adapter_available);
        assert!(!no_perm.permitted);

        let no_os = CapabilityStatus::new(
            false,
            true,
            true,
            "none",
            vec!["dialogs.open".into()],
            vec!["dialogs.open".into()],
            Some("unsupported OS".into()),
        );
        assert!(!no_os.available);
        assert!(!no_os.os_supported);
        assert!(!no_os.adapter_available);
        assert!(no_os.permitted);
    }
}
