//! Validation of DNS-label identifiers for applications, services, and clients.

pub const RESERVED_APP_IDS: &[&str] = &["api", "ui"];

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 63
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub fn is_valid_app_id(id: &str) -> bool {
    valid_id(id) && !RESERVED_APP_IDS.contains(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_labels() {
        assert!(valid_id("demo--ide"));
        assert!(is_valid_app_id("demo--ide"));
        assert!(!is_valid_app_id("api"));
        assert!(!is_valid_app_id("ui"));
        for id in [
            "",
            "-a",
            "a-",
            "A",
            "a.b",
            "a/b",
            "a\n",
            "*",
            &"x".repeat(64),
        ] {
            assert!(!valid_id(id));
        }
    }
}
