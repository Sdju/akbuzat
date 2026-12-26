//! Daemon configuration parsed from `akbuzat.toml`.

use akbuzat_core::{id::valid_id, tray::TraySpec, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub apps: Vec<AppConfig>,
    #[serde(default)]
    pub services: HashMap<String, ServiceConfig>,
    #[serde(default)]
    pub tray: TrayConfig,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TrayConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

fn default_true() -> bool {
    true
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        Ok(toml::from_str(&fs::read_to_string(path)?)?)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    pub id: String,
    pub argv: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub transport: Option<Transport>,
    pub cwd: PathBuf,
    pub lifetime: Lifetime,
    pub grace_seconds: u32,
    #[serde(default)]
    pub tray: Option<TraySpec>,
}

impl AppConfig {
    pub fn resolved_transport(&self) -> Transport {
        self.transport.unwrap_or_else(|| {
            if self.argv.iter().any(|arg| arg.contains("{socket}")) {
                Transport::Unix
            } else {
                Transport::Tcp
            }
        })
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Lifetime {
    Tabs,
    Manual,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Tcp,
    Unix,
}

#[derive(Deserialize)]
pub struct ServiceConfig {
    pub methods: Vec<String>,
    #[serde(flatten)]
    pub backend: ServiceBackend,
}

#[derive(Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum ServiceBackend {
    Stdio { argv: Vec<String> },
    Http { app: String, path: String },
}

impl ServiceConfig {
    pub fn validate(&self, name: &str, app_exists: impl Fn(&str) -> bool) -> Result<()> {
        if !valid_id(name) || self.methods.is_empty() {
            return Err("invalid service".into());
        }
        match &self.backend {
            ServiceBackend::Stdio { argv } if !argv.is_empty() => Ok(()),
            ServiceBackend::Http { app, path } if app_exists(app) && path.starts_with('/') => {
                Ok(())
            }
            _ => Err(format!("invalid service backend {name}").into()),
        }
    }
}
