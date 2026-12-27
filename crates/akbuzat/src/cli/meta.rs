//! Compact CLI subcommands: `hub`, `api`, `self`, and raw `call`.

use crate::cli::context::{parse_json_object, read_stdin_json, ExecContext};
use akbuzat_core::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum HubCommand {
    /// Start the WebSocket rendezvous relay on a TCP listen address.
    Serve {
        /// Listen address in `HOST:PORT` format (e.g. `127.0.0.1:4181`).
        #[arg(value_name = "ADDRESS")]
        address: String,

        /// Optional directory with built web assets (serves `remote.html` at `/`).
        #[arg(long, env = "AKBUZAT_HUB_UI_DIR", value_name = "DIR")]
        ui_dir: Option<PathBuf>,

        /// Optional registration token required for `/v1/listen/*` daemon connections.
        #[arg(long, env = "AKBUZAT_HUB_TOKEN", value_name = "TOKEN")]
        token: Option<String>,

        /// Optional base domain for isolated app subdomains (`*.<DOMAIN>`).
        #[arg(long, env = "AKBUZAT_HUB_DOMAIN", value_name = "DOMAIN")]
        domain: Option<String>,

        /// Maximum concurrent relay slots (waiting + paired sessions).
        #[arg(
            long,
            env = "AKBUZAT_HUB_MAX_CONNECTIONS",
            default_value_t = akbuzat_hub::DEFAULT_MAX_CONNECTIONS,
            value_name = "COUNT"
        )]
        max_connections: usize,
    },
}

#[derive(Debug, Subcommand)]
pub enum ApiCommand {
    /// List all supported JSON-RPC method names.
    Methods,

    /// Describe parameters for a specific JSON-RPC method.
    Describe {
        /// Full method name (e.g. `lifecycle.hold`).
        #[arg(value_name = "METHOD")]
        method: String,
    },

    /// Return the full JSON-RPC v1 schema document.
    Schema,
}

#[derive(Debug, Subcommand)]
pub enum SelfCommand {
    /// Show the current caller's app ID, admin status, and permissions.
    Get,
}

#[derive(Debug, Args)]
pub struct CallArgs {
    /// Full JSON-RPC method name (e.g. `apps.get`, `services.list`).
    #[arg(value_name = "METHOD")]
    pub method: String,

    /// Inline JSON object of method parameters.
    #[arg(long, value_name = "JSON", value_parser = parse_json_object)]
    pub params: Option<Value>,

    /// Read JSON object of method parameters from stdin.
    #[arg(long, conflicts_with = "params")]
    pub stdin: bool,
}

pub(crate) async fn run_hub(command: HubCommand) -> Result<()> {
    match command {
        HubCommand::Serve {
            address,
            ui_dir,
            token,
            domain,
            max_connections,
        } => {
            akbuzat_hub::serve_with_config(
                &address,
                akbuzat_hub::HubConfig {
                    ui_dir,
                    token,
                    domain,
                    max_connections,
                },
            )
            .await
        }
    }
}

pub(crate) async fn run_api(command: ApiCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        ApiCommand::Methods => ctx.call("api.methods", json!({})).await,
        ApiCommand::Describe { method } => {
            ctx.call("api.describe", json!({ "method": method })).await
        }
        ApiCommand::Schema => ctx.call("api.schema", json!({})).await,
    }
}

pub(crate) async fn run_self(command: SelfCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        SelfCommand::Get => ctx.call("self.get", json!({})).await,
    }
}

pub(crate) async fn run_call(args: CallArgs, ctx: ExecContext<'_>) -> Result<()> {
    if args.method.starts_with("secrets.") {
        super::secrets::check_local(ctx)?;
        if args.method == "secrets.set" && !args.stdin {
            return Err("use secrets set NAME or call secrets.set --stdin".into());
        }
    }
    let params = if args.stdin {
        let value = read_stdin_json().await?;
        if !value.is_object() {
            return Err("expected a JSON object on stdin".into());
        }
        value
    } else {
        args.params.unwrap_or_else(|| json!({}))
    };
    ctx.call(&args.method, params).await
}
