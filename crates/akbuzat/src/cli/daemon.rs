//! `daemon` CLI subcommands (`start`, `stop`, `restart`, `status`, `logs`).

use crate::cli::resolve_runtime_dir;
use akbuzat_core::Result;
use akbuzat_daemon::control::{self, DaemonStatus};
use clap::Subcommand;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    /// Start the Akbuzat daemon in the background (logs written to `<dir>/daemon.log`).
    Start {
        /// Runtime directory (falls back to `--runtime` / `AKBUZAT_RUNTIME`).
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,

        /// Skip running built-in autostart apps/containers on initialization.
        #[arg(long)]
        no_autostart: bool,
    },

    /// Stop a running Akbuzat daemon cleanly.
    Stop {
        /// Runtime directory (falls back to `--runtime` / `AKBUZAT_RUNTIME`).
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,
    },

    /// Restart the Akbuzat daemon in the background.
    Restart {
        /// Runtime directory (falls back to `--runtime` / `AKBUZAT_RUNTIME`).
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,

        /// Skip running built-in autostart apps/containers on initialization.
        #[arg(long)]
        no_autostart: bool,
    },

    /// Show whether the Akbuzat daemon is running in a runtime directory.
    Status {
        /// Runtime directory (falls back to `--runtime` / `AKBUZAT_RUNTIME`).
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,
    },

    /// Show or follow logs from `<dir>/daemon.log`.
    Logs {
        /// Runtime directory (falls back to `--runtime` / `AKBUZAT_RUNTIME`).
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,

        /// Number of trailing lines to print.
        #[arg(short = 'n', long, default_value_t = 100, value_name = "LINES")]
        lines: usize,

        /// Stream new log lines as they are written (Ctrl+C to exit).
        #[arg(short = 'f', long)]
        follow: bool,
    },
}

pub(crate) async fn run(
    command: DaemonCommand,
    global_runtime: Option<PathBuf>,
    json_output: bool,
) -> Result<()> {
    match command {
        DaemonCommand::Start {
            directory,
            no_autostart,
        } => {
            let dir = resolve_runtime_dir(directory, global_runtime)?;
            let st = control::start_with_options(&dir, no_autostart).await?;
            print_status(&st, json_output)
        }
        DaemonCommand::Stop { directory } => {
            let dir = resolve_runtime_dir(directory, global_runtime)?;
            let st = control::stop(&dir).await?;
            print_status(&st, json_output)
        }
        DaemonCommand::Restart {
            directory,
            no_autostart,
        } => {
            let dir = resolve_runtime_dir(directory, global_runtime)?;
            let st = control::restart_with_options(&dir, no_autostart).await?;
            print_status(&st, json_output)
        }
        DaemonCommand::Status { directory } => {
            let dir = resolve_runtime_dir(directory, global_runtime)?;
            let st = control::status(&dir)?;
            print_status(&st, json_output)
        }
        DaemonCommand::Logs {
            directory,
            lines,
            follow,
        } => {
            let dir = resolve_runtime_dir(directory, global_runtime)?;
            control::logs(&dir, lines, follow).await
        }
    }
}

fn print_status(st: &DaemonStatus, json_output: bool) -> Result<()> {
    if json_output {
        println!("{}", serde_json::to_string(st)?);
        return Ok(());
    }
    if st.running {
        let pid = st
            .pid
            .map(|p| p.to_string())
            .unwrap_or_else(|| "unknown".into());
        println!("running (pid {pid})");
        println!("runtime: {}", st.runtime.display());
        println!("log:     {}", st.log.display());
        if let Some(url) = &st.api_url {
            println!("api:     {url}");
        }
    } else {
        println!("stopped");
        println!("runtime: {}", st.runtime.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_daemon_subcommands() {
        let cli = Cli::try_parse_from(["akbuzat", "daemon", "start", "/tmp/ak"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Daemon {
                command: DaemonCommand::Start {
                    directory: Some(ref dir),
                    no_autostart: false,
                }
            } if dir == &PathBuf::from("/tmp/ak")
        ));

        let cli = Cli::try_parse_from(["akbuzat", "daemon", "start", "--no-autostart", "/tmp/ak"])
            .unwrap();
        assert!(matches!(
            cli.command,
            Command::Daemon {
                command: DaemonCommand::Start {
                    directory: Some(ref dir),
                    no_autostart: true,
                }
            } if dir == &PathBuf::from("/tmp/ak")
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "--runtime",
            "/tmp/ak",
            "daemon",
            "logs",
            "-n",
            "50",
            "-f",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Daemon {
                command: DaemonCommand::Logs {
                    directory: None,
                    lines: 50,
                    follow: true,
                }
            }
        ));

        let cli = Cli::try_parse_from(["akbuzat", "daemon", "restart", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Daemon {
                command: DaemonCommand::Restart {
                    directory: None,
                    no_autostart: false,
                }
            }
        ));
    }
}
