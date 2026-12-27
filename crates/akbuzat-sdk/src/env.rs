//! Environment parsing, operator `client.json` auto-discovery, and app endpoint helpers.

use crate::error::{SdkError, SdkResult};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Parsed snapshot of `AKBUZAT_*` environment variables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AkbuzatEnv {
    pub api_url: Option<String>,
    pub token: Option<String>,
    pub app_id: Option<String>,
    pub instance_id: Option<String>,
    pub service_token: Option<String>,
    pub app_url: Option<String>,
    pub app_domains: Vec<String>,
    pub port: Option<u16>,
    pub runtime_dir: Option<PathBuf>,
    pub is_managed: bool,
}

impl AkbuzatEnv {
    /// Reads `AKBUZAT_*` variables from the current process environment.
    pub fn from_process() -> Self {
        let map: HashMap<String, String> = std::env::vars().collect();
        Self::from_map(&map)
    }

    /// Reads `AKBUZAT_*` variables from a provided key-value map.
    pub fn from_map(vars: &HashMap<String, String>) -> Self {
        let get = |k: &str| {
            vars.get(k)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let api_url = get("AKBUZAT_API");
        let token = get("AKBUZAT_TOKEN");
        let app_id = get("AKBUZAT_APP_ID");
        let instance_id = get("AKBUZAT_INSTANCE_ID");
        let service_token = get("AKBUZAT_SERVICE_TOKEN");
        let app_url = get("AKBUZAT_APP_URL");
        let runtime_dir = get("AKBUZAT_RUNTIME").map(PathBuf::from);
        let app_domains = get("AKBUZAT_APP_DOMAINS")
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let port = get("AKBUZAT_PORT").and_then(|p| p.parse::<u16>().ok());
        let is_managed = api_url.is_some() && token.is_some() && app_id.is_some();

        Self {
            api_url,
            token,
            app_id,
            instance_id,
            service_token,
            app_url,
            app_domains,
            port,
            runtime_dir,
            is_managed,
        }
    }
}

/// Resolved connection credentials for an [`crate::AkbuzatClient`].
#[derive(Debug, Clone)]
pub struct Credentials {
    pub api_url: String,
    pub token: String,
    pub app_id: Option<String>,
    pub env: AkbuzatEnv,
}

#[derive(Deserialize)]
struct ClientJson {
    url: String,
    token: String,
}

impl Credentials {
    /// Creates credentials directly from an API URL and bearer token.
    pub fn direct(api_url: impl Into<String>, token: impl Into<String>) -> SdkResult<Self> {
        let api_url = api_url.into();
        let token = token.into();
        if api_url.trim().is_empty() || token.trim().is_empty() {
            return Err(SdkError::Config(
                "both api_url and token must be non-empty".into(),
            ));
        }
        Ok(Self {
            api_url,
            token,
            app_id: None,
            env: AkbuzatEnv::default(),
        })
    }

    /// Resolves credentials from the current process environment (`AKBUZAT_API`/`AKBUZAT_TOKEN`
    /// or `AKBUZAT_RUNTIME/client.json`).
    pub fn from_env() -> SdkResult<Self> {
        Self::from_env_snapshot(AkbuzatEnv::from_process())
    }

    /// Resolves credentials from a parsed [`AkbuzatEnv`] snapshot.
    pub fn from_env_snapshot(env: AkbuzatEnv) -> SdkResult<Self> {
        if env.api_url.is_some() || env.token.is_some() {
            let api_url = env.api_url.clone().ok_or_else(|| {
                SdkError::Config("AKBUZAT_API is required when AKBUZAT_TOKEN is set".into())
            })?;
            let token = env.token.clone().ok_or_else(|| {
                SdkError::Config("AKBUZAT_TOKEN is required when AKBUZAT_API is set".into())
            })?;
            return Ok(Self {
                api_url,
                token,
                app_id: env.app_id.clone(),
                env,
            });
        }
        if let Some(dir) = env.runtime_dir.clone() {
            let mut creds = Self::from_runtime_dir(&dir)?;
            creds.app_id = env.app_id.clone();
            creds.env = env;
            return Ok(creds);
        }
        Err(SdkError::Config(
            "missing Akbuzat credentials: set AKBUZAT_API/AKBUZAT_TOKEN or AKBUZAT_RUNTIME".into(),
        ))
    }

    /// Reads operator credentials from `<runtime_dir>/client.json`.
    pub fn from_runtime_dir(dir: &Path) -> SdkResult<Self> {
        let path = dir.join("client.json");
        let bytes = std::fs::read(&path).map_err(|err| {
            SdkError::Config(format!(
                "failed to read operator credentials from {}: {err}",
                path.display()
            ))
        })?;
        let parsed: ClientJson = serde_json::from_slice(&bytes).map_err(|err| {
            SdkError::Config(format!("invalid JSON in {}: {err}", path.display()))
        })?;
        if parsed.url.trim().is_empty() || parsed.token.trim().is_empty() {
            return Err(SdkError::Config(format!(
                "missing url or token in {}",
                path.display()
            )));
        }
        Ok(Self {
            api_url: parsed.url,
            token: parsed.token,
            app_id: None,
            env: AkbuzatEnv::default(),
        })
    }

    /// Attaches an explicit application ID (used for `tray.on_action` etc.).
    pub fn with_app_id(mut self, app_id: impl Into<String>) -> Self {
        self.app_id = Some(app_id.into());
        self
    }
}

/// Parsed endpoint passed to an Akbuzat-managed app (`{port}` or `{socket}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEndpoint {
    Tcp { host: String, port: u16 },
    Unix { socket_path: PathBuf },
}

/// Returns `true` when the current process appears to be managed by Akbuzat.
pub fn is_running_in_akbuzat() -> bool {
    AkbuzatEnv::from_process().is_managed
}

/// Parses a `{port}` or `{socket}` argument passed by Akbuzat, falling back to `AKBUZAT_PORT`
/// or `default_port` for standalone development.
pub fn parse_app_endpoint(arg: Option<&str>, default_port: u16) -> SdkResult<AppEndpoint> {
    if let Some(raw) = arg.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.chars().all(|c| c.is_ascii_digit()) {
            let port = raw
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| SdkError::Config(format!("invalid port number: {raw}")))?;
            return Ok(AppEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port,
            });
        }
        return Ok(AppEndpoint::Unix {
            socket_path: PathBuf::from(raw),
        });
    }
    if let Some(port) = AkbuzatEnv::from_process().port {
        return Ok(AppEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port,
        });
    }
    Ok(AppEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: default_port,
    })
}
