//! Shared domain types and validation for system sleep inhibition (`power.*`).

use serde::{Deserialize, Serialize};

/// Default time-to-live (in seconds) for a `power.inhibit` lease.
pub const DEFAULT_POWER_TTL_SECS: u64 = 300;
/// Maximum allowed time-to-live (in seconds) for a `power.inhibit` lease.
pub const MAX_POWER_TTL_SECS: u64 = 3600;
/// Maximum concurrent active power inhibitor leases per application.
pub const MAX_POWER_LEASES_PER_APP: usize = 64;

/// Response returned by `power.inhibit` and `power.renew`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerGrant {
    pub id: String,
    pub ttl: u64,
    pub backend: String,
}

/// Active sleep inhibition lease entry returned by `power.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerLeaseInfo {
    pub id: String,
    pub reason: String,
    pub ttl: u64,
    pub remaining_ms: u64,
    pub backend: String,
}

/// Validates and trims a human-readable inhibition reason (1..=256 bytes, no control chars).
pub fn validate_reason(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validates a sleep inhibition TTL in seconds (`1..=3600`).
pub fn validate_ttl(ttl: u64) -> Option<u64> {
    (1..=MAX_POWER_TTL_SECS).contains(&ttl).then_some(ttl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_reason_and_ttl() {
        assert_eq!(
            validate_reason("  Model training  "),
            Some("Model training".into())
        );
        assert_eq!(validate_reason(""), None);
        assert_eq!(validate_reason("   "), None);
        assert_eq!(validate_reason("line1\nline2"), None);
        assert_eq!(validate_reason(&"a".repeat(257)), None);
        assert_eq!(validate_ttl(0), None);
        assert_eq!(validate_ttl(1), Some(1));
        assert_eq!(validate_ttl(3600), Some(3600));
        assert_eq!(validate_ttl(3601), None);
    }
}
