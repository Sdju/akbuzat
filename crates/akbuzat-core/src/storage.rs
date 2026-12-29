//! Storage folder identifiers for `storage.getUserFolder`, `storage.getAppFolder`, and `storage.info`.

use serde::{Deserialize, Serialize};

/// Standard user directory names exposed via `storage.getUserFolder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserFolder {
    Downloads,
    Documents,
    Desktop,
}

impl UserFolder {
    pub const ALL: [Self; 3] = [Self::Downloads, Self::Documents, Self::Desktop];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "downloads" => Some(Self::Downloads),
            "documents" => Some(Self::Documents),
            "desktop" => Some(Self::Desktop),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Documents => "documents",
            Self::Desktop => "desktop",
        }
    }
}

impl AsRef<str> for UserFolder {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for UserFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Application-scoped persistent directory names exposed via `storage.getAppFolder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppFolder {
    Data,
    Config,
    Cache,
    Logs,
}

impl AppFolder {
    pub const ALL: [Self; 4] = [Self::Data, Self::Config, Self::Cache, Self::Logs];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "data" => Some(Self::Data),
            "config" => Some(Self::Config),
            "cache" => Some(Self::Cache),
            "logs" => Some(Self::Logs),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Config => "config",
            Self::Cache => "cache",
            Self::Logs => "logs",
        }
    }
}

impl AsRef<str> for AppFolder {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for AppFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_folder_names_and_rejects_unknown() {
        for folder in UserFolder::ALL {
            assert_eq!(UserFolder::parse(folder.as_str()), Some(folder));
        }
        for folder in AppFolder::ALL {
            assert_eq!(AppFolder::parse(folder.as_str()), Some(folder));
        }
        for bad in ["", "home", "Downloads", "DATA", "../data", "temp"] {
            assert_eq!(UserFolder::parse(bad), None);
            assert_eq!(AppFolder::parse(bad), None);
        }
    }
}
