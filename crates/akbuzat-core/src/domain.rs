//! Domain pattern parsing, validation, matching, and URL formatting for Akbuzat.

use crate::{id::valid_id, Result};
use std::fmt;

/// Default base domain suffix used for `<id>.ak.localhost`, `api.ak.localhost`, and `ui.ak.localhost`.
pub const DEFAULT_BASE_DOMAIN: &str = "ak.localhost";

/// Default HTTPS port served by the managed Caddy reverse proxy.
pub const DEFAULT_HTTPS_PORT: u16 = 8443;

/// A validated lowercase ASCII DNS hostname or single-label wildcard pattern (`*.example.local`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DomainPattern {
    /// Exact hostname such as `myide.ak.localhost` or `ide.local`.
    Exact(String),
    /// Single-level wildcard hostname `*.<suffix>` such as `*.myide.ak.localhost` or `*.ide.local`.
    Wildcard(String),
}

impl DomainPattern {
    /// Parses and validates an exact or wildcard domain pattern.
    ///
    /// Accepts lowercase (or case-folded ASCII) DNS hostnames with optional leading `*.`.
    /// Rejects schemes, ports, paths, whitespace, empty or oversized labels, and non-leftmost wildcards.
    pub fn parse(raw: &str) -> Result<Self> {
        let normalized = raw.trim().to_ascii_lowercase();
        if let Some(suffix) = normalized.strip_prefix("*.") {
            validate_exact_domain(suffix)?;
            Ok(Self::Wildcard(suffix.to_owned()))
        } else {
            validate_exact_domain(&normalized)?;
            Ok(Self::Exact(normalized))
        }
    }

    /// Parses and validates a non-wildcard exact domain name.
    pub fn parse_exact(raw: &str) -> Result<String> {
        let normalized = raw.trim().to_ascii_lowercase();
        validate_exact_domain(&normalized)?;
        Ok(normalized)
    }

    /// Returns `true` if this pattern is a wildcard (`*.<suffix>`).
    pub fn is_wildcard(&self) -> bool {
        matches!(self, Self::Wildcard(_))
    }

    /// Returns the exact hostname if this pattern is `Exact`.
    pub fn as_exact(&self) -> Option<&str> {
        match self {
            Self::Exact(host) => Some(host),
            Self::Wildcard(_) => None,
        }
    }

    /// Returns the wildcard suffix (`<suffix>` without `*.`) if this pattern is `Wildcard`.
    pub fn wildcard_suffix(&self) -> Option<&str> {
        match self {
            Self::Exact(_) => None,
            Self::Wildcard(suffix) => Some(suffix),
        }
    }

    /// Returns the canonical pattern string (`example.local` or `*.example.local`).
    pub fn to_pattern_string(&self) -> String {
        match self {
            Self::Exact(host) => host.clone(),
            Self::Wildcard(suffix) => format!("*.{suffix}"),
        }
    }

    /// Returns `true` if this pattern matches the given hostname (without port).
    ///
    /// Wildcards follow RFC 6125 / Caddy TLS semantics: `*.example.local` matches a single
    /// DNS label before `.example.local` (e.g. `foo.example.local`), not the apex or deeper levels.
    pub fn matches(&self, host: &str) -> bool {
        let candidate = host.trim().to_ascii_lowercase();
        match self {
            Self::Exact(exact) => candidate == *exact,
            Self::Wildcard(suffix) => is_single_level_subdomain(&candidate, suffix),
        }
    }

    /// Returns `true` if this is an exact single-level subdomain `<label>.<base>`.
    pub fn is_single_subdomain_of(&self, base: &str) -> bool {
        match self {
            Self::Exact(host) => is_single_level_subdomain(host, base),
            Self::Wildcard(_) => false,
        }
    }

    /// Returns `true` if this pattern is literally `*.<base>`.
    pub fn is_wildcard_of(&self, base: &str) -> bool {
        match self {
            Self::Wildcard(suffix) => suffix.eq_ignore_ascii_case(base),
            Self::Exact(_) => false,
        }
    }
}

impl fmt::Display for DomainPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(host) => f.write_str(host),
            Self::Wildcard(suffix) => write!(f, "*.{suffix}"),
        }
    }
}

/// Validates a lowercase exact DNS domain name (no leading/trailing dot, no wildcards, <= 253 bytes).
pub fn validate_exact_domain(domain: &str) -> Result<()> {
    if domain.is_empty() || domain.len() > 253 {
        return Err(format!("invalid domain '{domain}'").into());
    }
    if domain.starts_with('.') || domain.ends_with('.') {
        return Err(format!("invalid domain '{domain}'").into());
    }
    for label in domain.split('.') {
        if !valid_id(label) {
            return Err(format!("invalid domain label '{label}' in '{domain}'").into());
        }
    }
    Ok(())
}

/// Returns `true` if `host` is a valid single-level subdomain `<label>.<base>`.
pub fn is_single_level_subdomain(host: &str, base: &str) -> bool {
    let Some(prefix) = host.strip_suffix(base) else {
        return false;
    };
    let Some(label) = prefix.strip_suffix('.') else {
        return false;
    };
    !label.contains('.') && valid_id(label)
}

/// Formats an HTTPS URL for `host`, omitting `:443` for the default HTTPS port.
pub fn format_https_url(host: &str, port: u16, path: &str) -> String {
    let clean = if path.starts_with('/') { path } else { "/" };
    if port == 443 {
        format!("https://{host}{clean}")
    } else {
        format!("https://{host}:{port}{clean}")
    }
}

/// Formats an HTTP `Host` header value for `host` and `port`.
pub fn format_host_header(host: &str, port: u16) -> String {
    if port == 443 {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    }
}

/// Splits a `host` or `host:port` string into `(lowercase_hostname, port)`.
///
/// Defaults `port` to `443` when omitted. Returns `None` for invalid port values.
pub fn split_host_and_port(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('[') {
        return None;
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        if port == 0 {
            return None;
        }
        Some((host.to_ascii_lowercase(), port))
    } else {
        Some((trimmed.to_ascii_lowercase(), 443))
    }
}

/// Resolved domain routing metadata for a single managed application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDomains {
    /// All validated domain patterns (primary, optional wildcard, and aliases) in display order.
    pub patterns: Vec<DomainPattern>,
    /// First exact (non-wildcard) domain suitable for opening in a browser, if any.
    pub primary_host: Option<String>,
    /// Shared HTTPS port served by Caddy.
    pub port: u16,
    /// Fallback hostname used for health checks when all configured patterns are wildcards.
    pub healthcheck_host: String,
}

impl AppDomains {
    /// Builds default domain metadata for `<app_id>.ak.localhost:8443`.
    pub fn default_for_app(app_id: &str) -> Self {
        let host = format!("{app_id}.{DEFAULT_BASE_DOMAIN}");
        Self {
            patterns: vec![DomainPattern::Exact(host.clone())],
            primary_host: Some(host.clone()),
            port: DEFAULT_HTTPS_PORT,
            healthcheck_host: host,
        }
    }

    /// Returns the primary HTTPS URL for `path`, or `None` if all configured domains are wildcards.
    pub fn primary_url(&self, path: &str) -> Option<String> {
        self.primary_host
            .as_deref()
            .map(|host| format_https_url(host, self.port, path))
    }

    /// Returns the `Host` header value for `/healthz` probes.
    pub fn healthcheck_host_header(&self) -> String {
        format_host_header(&self.healthcheck_host, self.port)
    }

    /// Returns all configured domain pattern strings in display order.
    pub fn pattern_strings(&self) -> Vec<String> {
        self.patterns
            .iter()
            .map(DomainPattern::to_pattern_string)
            .collect()
    }

    /// Returns `true` if any exact pattern matches `host`.
    pub fn matches_exact(&self, host: &str) -> bool {
        self.patterns
            .iter()
            .any(|p| !p.is_wildcard() && p.matches(host))
    }

    /// Returns `true` if any wildcard pattern matches `host`.
    pub fn matches_wildcard(&self, host: &str) -> bool {
        self.patterns
            .iter()
            .any(|p| p.is_wildcard() && p.matches(host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exact_and_wildcard_domains() {
        assert_eq!(
            DomainPattern::parse("MyIDE.Ak.Localhost").unwrap(),
            DomainPattern::Exact("myide.ak.localhost".into())
        );
        assert_eq!(
            DomainPattern::parse("*.Preview.Local").unwrap(),
            DomainPattern::Wildcard("preview.local".into())
        );
        assert_eq!(
            DomainPattern::parse("*.localhost").unwrap(),
            DomainPattern::Wildcard("localhost".into())
        );
        assert_eq!(
            DomainPattern::parse("ide.local").unwrap().to_string(),
            "ide.local"
        );
        assert_eq!(
            DomainPattern::parse("*.ide.local").unwrap().to_string(),
            "*.ide.local"
        );
    }

    #[test]
    fn rejects_invalid_domain_patterns() {
        for bad in [
            "",
            " ",
            "*",
            "*.",
            "*.*.local",
            "a.*.local",
            "foo*.local",
            "https://ide.local",
            "ide.local:8443",
            "ide.local/path",
            ".ide.local",
            "ide.local.",
            "ide..local",
            "-bad.local",
            "bad-.local",
            "bad_underscore.local",
            "has space.local",
        ] {
            assert!(
                DomainPattern::parse(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn matches_exact_and_single_level_wildcards() {
        let exact = DomainPattern::parse("ide.local").unwrap();
        assert!(exact.matches("ide.local"));
        assert!(exact.matches("IDE.LOCAL"));
        assert!(!exact.matches("sub.ide.local"));

        let wild = DomainPattern::parse("*.ide.local").unwrap();
        assert!(wild.matches("sub.ide.local"));
        assert!(wild.matches("tenant-1.ide.local"));
        assert!(!wild.matches("ide.local"));
        assert!(!wild.matches("a.b.ide.local"));
        assert!(!wild.matches("other.local"));
    }

    #[test]
    fn formats_urls_and_splits_host_port() {
        assert_eq!(
            format_https_url("ide.local", 8443, "/"),
            "https://ide.local:8443/"
        );
        assert_eq!(
            format_https_url("ide.local", 443, "/app"),
            "https://ide.local/app"
        );
        assert_eq!(
            format_https_url("ide.local", 8443, "bad"),
            "https://ide.local:8443/"
        );
        assert_eq!(
            split_host_and_port("IDE.local:8443"),
            Some(("ide.local".into(), 8443))
        );
        assert_eq!(
            split_host_and_port("ide.local"),
            Some(("ide.local".into(), 443))
        );
        assert_eq!(split_host_and_port("ide.local:0"), None);
        assert_eq!(split_host_and_port("ide.local:abc"), None);
    }
}
