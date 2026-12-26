//! Shared CLI execution context, RPC transport routing, stdin/JSON helpers, and output formatting.

use crate::client::{OperatorClient, RuntimeConfig};
use akbuzat_core::{qr::decode_png_data_url, rpc::request_envelope, Result};
use akbuzat_tunnel::{client as remote_client, store::validate_runtime_directory};
use serde_json::Value;
use std::{io::Write, path::PathBuf};
use tokio::io::AsyncReadExt;

const STDIN_LIMIT: usize = 1_048_576;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutputMode {
    PrettyJson,
    CompactJson,
    Png,
}

impl OutputMode {
    pub(crate) fn json(compact: bool) -> Self {
        if compact {
            Self::CompactJson
        } else {
            Self::PrettyJson
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Target<'a> {
    Local(&'a RuntimeConfig),
    Remote(&'a RuntimeConfig),
}

#[derive(Clone, Copy)]
pub(crate) struct ExecContext<'a> {
    pub(crate) target: Target<'a>,
    pub(crate) compact: bool,
}

impl<'a> ExecContext<'a> {
    pub(crate) fn local(config: &'a RuntimeConfig, compact: bool) -> Self {
        Self {
            target: Target::Local(config),
            compact,
        }
    }

    pub(crate) fn remote(config: &'a RuntimeConfig, compact: bool) -> Self {
        Self {
            target: Target::Remote(config),
            compact,
        }
    }

    pub(crate) fn output(self) -> OutputMode {
        OutputMode::json(self.compact)
    }

    pub(crate) async fn call(self, method: &str, params: Value) -> Result<()> {
        self.call_with_output(method, params, self.output()).await
    }

    pub(crate) async fn call_value(self, method: &str, params: Value) -> Result<Value> {
        match self.target {
            Target::Local(config) => {
                let client = OperatorClient::load(config)?;
                client.call(method, params).await
            }
            Target::Remote(config) => {
                let dir = resolve_runtime_dir(config)?;
                let envelope = request_envelope(method, params);
                remote_client::request(&dir, envelope).await
            }
        }
    }

    pub(crate) async fn call_with_output(
        self,
        method: &str,
        params: Value,
        output: OutputMode,
    ) -> Result<()> {
        let result = match self.target {
            Target::Local(config) => {
                let client = OperatorClient::load(config)?;
                if method == "events.subscribe" {
                    return client.stream(Some(request_envelope(method, params))).await;
                }
                client.call(method, params).await?
            }
            Target::Remote(config) => {
                let dir = resolve_runtime_dir(config)?;
                let envelope = request_envelope(method, params);
                if method == "events.subscribe" {
                    return remote_client::subscribe(&dir, envelope, |msg| println!("{msg}")).await;
                }
                remote_client::request(&dir, envelope).await?
            }
        };

        print_output(&result, output)
    }
}

pub(crate) fn resolve_runtime_dir(config: &RuntimeConfig) -> Result<PathBuf> {
    let raw = config
        .runtime
        .as_deref()
        .ok_or("set AKBUZAT_RUNTIME or pass --runtime")?;
    validate_runtime_directory(raw)
}

pub(crate) fn print_output(result: &Value, output: OutputMode) -> Result<()> {
    match output {
        OutputMode::Png => {
            let data_url = result["dataUrl"].as_str().ok_or("invalid QR response")?;
            let bytes = decode_png_data_url(data_url)?;
            std::io::stdout().lock().write_all(&bytes)?;
        }
        OutputMode::CompactJson => println!("{result}"),
        OutputMode::PrettyJson => println!("{result:#}"),
    }
    Ok(())
}

pub(crate) async fn read_stdin_json() -> Result<Value> {
    let mut buf = Vec::new();
    tokio::io::stdin()
        .take((STDIN_LIMIT + 1) as u64)
        .read_to_end(&mut buf)
        .await?;
    if buf.len() > STDIN_LIMIT {
        return Err("input too large".into());
    }
    Ok(serde_json::from_slice(&buf)?)
}

pub(crate) fn parse_string_param(raw: &str) -> std::result::Result<(String, String), String> {
    let (key, value) = raw
        .split_once('=')
        .ok_or_else(|| format!("expected KEY=VALUE, got '{raw}'"))?;
    if key.is_empty() {
        return Err("parameter key cannot be empty".into());
    }
    Ok((key.to_owned(), value.to_owned()))
}

pub(crate) fn parse_json_param(raw: &str) -> std::result::Result<(String, Value), String> {
    let (key, value) = raw
        .split_once('=')
        .ok_or_else(|| format!("expected KEY=JSON, got '{raw}'"))?;
    if key.is_empty() {
        return Err("parameter key cannot be empty".into());
    }
    let parsed: Value =
        serde_json::from_str(value).map_err(|e| format!("invalid JSON for '{key}': {e}"))?;
    Ok((key.to_owned(), parsed))
}

pub(crate) fn parse_json_value(raw: &str) -> std::result::Result<Value, String> {
    serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))
}

pub(crate) fn parse_json_object(raw: &str) -> std::result::Result<Value, String> {
    let value: Value = serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    if !value.is_object() {
        return Err("expected a JSON object".into());
    }
    Ok(value)
}
