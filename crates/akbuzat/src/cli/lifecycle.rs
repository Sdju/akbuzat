//! `lifecycle` CLI subcommands (`list`, `hold`, `renew`, `release`).

use crate::{
    cli::context::{read_stdin_json, ExecContext, Target},
    client::OperatorClient,
};
use akbuzat_core::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};

#[derive(Debug, Subcommand)]
pub enum LifecycleCommand {
    /// List active lifecycle leases for an application.
    List {
        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },

    /// Acquire a lifecycle hold lease, optionally supervising a command after `--`.
    Hold(LifecycleHoldArgs),

    /// Renew an active lifecycle lease.
    Renew {
        /// Lease identifier to renew.
        #[arg(value_name = "ID")]
        id: String,

        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },

    /// Release an active lifecycle lease.
    Release {
        /// Lease identifier to release.
        #[arg(value_name = "ID")]
        id: String,

        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct LifecycleHoldArgs {
    /// Target application ID (required for operators; defaults to caller app).
    #[arg(long, value_name = "APP")]
    pub app: Option<String>,

    /// Human-readable reason for holding the application (defaults to command name when `-- CMD` is used).
    #[arg(
        long,
        value_name = "REASON",
        required_unless_present_any = ["command", "stdin"]
    )]
    pub reason: Option<String>,

    /// Lease time-to-live in seconds (1–3600, default 60).
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub ttl: Option<u64>,

    /// Also inhibit host system sleep for the lifetime of this hold (requires `power.inhibit`).
    #[arg(long)]
    pub prevent_sleep: bool,

    /// Read additional JSON object parameters from stdin.
    #[arg(long)]
    pub stdin: bool,

    /// Optional command to run while automatically renewing the lease (pass after `--`).
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

pub(crate) async fn run(command: LifecycleCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        LifecycleCommand::List { app } => {
            let mut map = Map::new();
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("lifecycle.list", Value::Object(map)).await
        }
        LifecycleCommand::Hold(hold) => run_hold(hold, ctx).await,
        LifecycleCommand::Renew { id, app } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id));
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("lifecycle.renew", Value::Object(map)).await
        }
        LifecycleCommand::Release { id, app } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id));
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("lifecycle.release", Value::Object(map)).await
        }
    }
}

async fn run_hold(hold: LifecycleHoldArgs, ctx: ExecContext<'_>) -> Result<()> {
    let mut map = Map::new();
    if hold.stdin {
        let value = read_stdin_json().await?;
        let obj = value.as_object().ok_or("expected a JSON object on stdin")?;
        map.extend(obj.clone());
    }
    if let Some(app) = hold.app {
        map.insert("app".into(), json!(app));
    }
    if let Some(reason) = hold.reason {
        map.insert("reason".into(), json!(reason));
    }
    if let Some(ttl) = hold.ttl {
        map.insert("ttl".into(), json!(ttl));
    }
    if hold.prevent_sleep {
        map.insert("preventSleep".into(), json!(true));
    }
    let params = Value::Object(map);

    if !hold.command.is_empty() {
        return match ctx.target {
            Target::Local(config) => {
                OperatorClient::load(config)?
                    .hold(params, &hold.command)
                    .await
            }
            Target::Remote(_) => Err("remote hold unavailable".into()),
        };
    }

    ctx.call("lifecycle.hold", params).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_lifecycle_hold_with_supervised_command() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "lifecycle",
            "hold",
            "--app",
            "myide",
            "--ttl",
            "2",
            "--",
            "node",
            "-e",
            "process.exit(7)",
        ])
        .unwrap();
        let Command::RpcMethod(RpcCommand::Lifecycle {
            command: LifecycleCommand::Hold(hold),
        }) = cli.command
        else {
            panic!("expected lifecycle hold");
        };
        assert_eq!(hold.app.as_deref(), Some("myide"));
        assert_eq!(hold.ttl, Some(2));
        assert_eq!(hold.reason, None);
        assert_eq!(hold.command, vec!["node", "-e", "process.exit(7)"]);
    }

    #[test]
    fn rejects_lifecycle_hold_without_reason_command_or_stdin() {
        let err = Cli::try_parse_from(["akbuzat", "lifecycle", "hold", "--app", "myide"]);
        assert!(err.is_err());
    }
}
