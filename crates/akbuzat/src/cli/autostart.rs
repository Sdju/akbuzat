//! `autostart` CLI subcommands (`status`, `run`, `enable`, `disable`, `policy`, `wait`).

use crate::cli::context::{print_output, ExecContext};
use akbuzat_core::Result;
use clap::Subcommand;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

#[derive(Debug, Subcommand)]
pub enum AutostartCommand {
    /// Inspect built-in autostart state, boot phases, and supervised apps/containers.
    #[command(alias = "list")]
    Status,

    /// Start all autostart-enabled apps/containers (and their dependencies) that are not running.
    Run,

    /// Enable autostart on daemon initialization for an existing app/container.
    Enable {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,

        /// Optional tie-breaker priority for independent apps (lower starts earlier).
        #[arg(long, allow_hyphen_values = true, value_name = "N")]
        order: Option<i32>,

        /// Optional delay in seconds before starting during boot.
        #[arg(long, value_name = "SECONDS")]
        delay: Option<u64>,

        /// Crash supervision restart policy (`no`, `on-failure`, `always`).
        #[arg(long, value_name = "POLICY")]
        restart: Option<String>,

        /// Base delay in seconds before auto-restarting after a crash.
        #[arg(long, value_name = "SECONDS")]
        restart_delay: Option<u64>,

        /// Maximum consecutive crash restarts before giving up.
        #[arg(long, value_name = "COUNT")]
        max_restarts: Option<u32>,

        /// Do not persist changes to `akbuzat.toml`.
        #[arg(long)]
        no_persist: bool,
    },

    /// Disable autostart on daemon initialization for an app/container.
    Disable {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,

        /// Do not persist changes to `akbuzat.toml`.
        #[arg(long)]
        no_persist: bool,
    },

    /// Update crash supervision (`restart`) policy for an app/container without changing autostart flag.
    Policy {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,

        /// Crash supervision restart policy (`no`, `on-failure`, `always`).
        #[arg(long, value_name = "POLICY")]
        restart: String,

        /// Base delay in seconds before auto-restarting after a crash.
        #[arg(long, value_name = "SECONDS")]
        restart_delay: Option<u64>,

        /// Maximum consecutive crash restarts before giving up.
        #[arg(long, value_name = "COUNT", conflicts_with = "unlimited_restarts")]
        max_restarts: Option<u32>,

        /// Remove any `max_restarts` limit (allow unlimited crash restarts).
        #[arg(long)]
        unlimited_restarts: bool,

        /// Do not persist changes to `akbuzat.toml`.
        #[arg(long)]
        no_persist: bool,
    },

    /// Wait until the current autostart boot pass finishes; exits non-zero if any app failed.
    Wait {
        /// Maximum seconds to wait for boot completion.
        #[arg(long, default_value_t = 120, value_name = "SECONDS")]
        timeout: u64,
    },
}

pub(crate) async fn run(command: AutostartCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        AutostartCommand::Status => ctx.call("autostart.status", json!({})).await,
        AutostartCommand::Run => ctx.call("autostart.run", json!({ "force": true })).await,
        AutostartCommand::Enable {
            id,
            order,
            delay,
            restart,
            restart_delay,
            max_restarts,
            no_persist,
        } => {
            let mut params = Map::new();
            params.insert("id".into(), json!(id));
            params.insert("enabled".into(), json!(true));
            params.insert("persist".into(), json!(!no_persist));
            if let Some(o) = order {
                params.insert("order".into(), json!(o));
            }
            if let Some(d) = delay {
                params.insert("delaySeconds".into(), json!(d));
            }
            if let Some(r) = restart {
                params.insert("restart".into(), json!(r));
            }
            if let Some(rd) = restart_delay {
                params.insert("restartDelaySeconds".into(), json!(rd));
            }
            if let Some(m) = max_restarts {
                params.insert("maxRestarts".into(), json!(m));
            }
            ctx.call("autostart.set", Value::Object(params)).await
        }
        AutostartCommand::Disable { id, no_persist } => {
            ctx.call(
                "autostart.set",
                json!({
                    "id": id,
                    "enabled": false,
                    "persist": !no_persist,
                }),
            )
            .await
        }
        AutostartCommand::Policy {
            id,
            restart,
            restart_delay,
            max_restarts,
            unlimited_restarts,
            no_persist,
        } => {
            let mut params = Map::new();
            params.insert("id".into(), json!(id));
            params.insert("restart".into(), json!(restart));
            params.insert("persist".into(), json!(!no_persist));
            if let Some(rd) = restart_delay {
                params.insert("restartDelaySeconds".into(), json!(rd));
            }
            if unlimited_restarts {
                params.insert("maxRestarts".into(), Value::Null);
            } else if let Some(m) = max_restarts {
                params.insert("maxRestarts".into(), json!(m));
            }
            ctx.call("autostart.set", Value::Object(params)).await
        }
        AutostartCommand::Wait { timeout } => {
            let deadline = Instant::now() + Duration::from_secs(timeout);
            loop {
                let status = ctx.call_value("autostart.status", json!({})).await?;
                if status["running"] == false {
                    print_output(&status, ctx.output())?;
                    let failed: Vec<&str> = status["apps"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter(|a| {
                                    matches!(a["phase"].as_str(), Some("failed" | "skipped"))
                                })
                                .filter_map(|a| a["id"].as_str())
                                .collect()
                        })
                        .unwrap_or_default();
                    if !failed.is_empty() {
                        return Err(format!("autostart failed for: {}", failed.join(", ")).into());
                    }
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    print_output(&status, ctx.output())?;
                    return Err(format!("timed out waiting for autostart after {timeout}s").into());
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::cli::{autostart::AutostartCommand, Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_autostart_subcommands() {
        let cli = Cli::try_parse_from(["akbuzat", "autostart", "status"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Autostart {
                command: AutostartCommand::Status
            })
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "autostart",
            "enable",
            "postgres",
            "--order",
            "-10",
            "--delay",
            "2",
            "--restart",
            "on-failure",
            "--restart-delay",
            "3",
            "--max-restarts",
            "5",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Autostart {
                command: AutostartCommand::Enable {
                    ref id,
                    order: Some(-10),
                    delay: Some(2),
                    restart: Some(ref r),
                    restart_delay: Some(3),
                    max_restarts: Some(5),
                    no_persist: false,
                }
            }) if id == "postgres" && r == "on-failure"
        ));

        let cli = Cli::try_parse_from(["akbuzat", "autostart", "disable", "postgres"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Autostart {
                command: AutostartCommand::Disable {
                    ref id,
                    no_persist: false,
                }
            }) if id == "postgres"
        ));

        let cli = Cli::try_parse_from(["akbuzat", "autostart", "wait", "--timeout", "30"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Autostart {
                command: AutostartCommand::Wait { timeout: 30 }
            })
        ));
    }
}
