//! `power` CLI subcommands (`list`, `inhibit`, `renew`, `release`).

use crate::cli::context::ExecContext;
use akbuzat_core::Result;
use clap::Subcommand;
use serde_json::{json, Map, Value};

#[derive(Debug, Subcommand)]
pub enum PowerCommand {
    /// List active sleep inhibition leases for an application.
    List {
        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },

    /// Acquire a system sleep inhibition lease.
    Inhibit {
        /// Human-readable reason for preventing system sleep.
        #[arg(long, value_name = "REASON")]
        reason: String,

        /// Lease time-to-live in seconds (1–3600, default 300).
        #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=3600))]
        ttl: Option<u64>,

        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },

    /// Renew an active sleep inhibition lease.
    Renew {
        /// Lease identifier to renew.
        #[arg(value_name = "ID")]
        id: String,

        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },

    /// Release an active sleep inhibition lease.
    Release {
        /// Lease identifier to release.
        #[arg(value_name = "ID")]
        id: String,

        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },
}

pub(crate) async fn run(command: PowerCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        PowerCommand::List { app } => {
            let mut map = Map::new();
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("power.list", Value::Object(map)).await
        }
        PowerCommand::Inhibit { reason, ttl, app } => {
            let mut map = Map::new();
            map.insert("reason".into(), json!(reason));
            if let Some(ttl) = ttl {
                map.insert("ttl".into(), json!(ttl));
            }
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("power.inhibit", Value::Object(map)).await
        }
        PowerCommand::Renew { id, app } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id));
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("power.renew", Value::Object(map)).await
        }
        PowerCommand::Release { id, app } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id));
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("power.release", Value::Object(map)).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_power_inhibit_arguments() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "power",
            "inhibit",
            "--app",
            "demo",
            "--reason",
            "Model training",
            "--ttl",
            "600",
        ])
        .unwrap();
        let Command::RpcMethod(RpcCommand::Power {
            command: PowerCommand::Inhibit { reason, ttl, app },
        }) = cli.command
        else {
            panic!("expected power inhibit");
        };
        assert_eq!(app.as_deref(), Some("demo"));
        assert_eq!(reason, "Model training");
        assert_eq!(ttl, Some(600));
    }
}
