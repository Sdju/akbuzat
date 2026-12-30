//! Declarative Akbuzat CLI composition and top-level dispatch.

mod apps;
mod autostart;
mod clients;
mod context;
mod daemon;
mod dialogs;
mod events;
mod launch;
mod lifecycle;
mod meta;
mod permissions;
mod power;
mod remote;
mod secrets;
mod services;
mod shell;
mod storage;
mod system;
mod tray;
mod windows;

use crate::{
    cli::{
        apps::AppsCommand,
        autostart::AutostartCommand,
        clients::ClientsCommand,
        context::ExecContext,
        daemon::DaemonCommand,
        events::EventsCommand,
        lifecycle::LifecycleCommand,
        meta::{ApiCommand, CallArgs, HubCommand, SelfCommand},
        remote::RemoteCommand,
        services::ServicesCommand,
        tray::TrayCommand,
    },
    client::{OperatorClient, RuntimeConfig},
};
use akbuzat_core::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum DesktopCommand {
    /// Install or update an enabled launcher.
    Install { id: String },
    /// Remove a launcher owned by this runtime.
    Uninstall { id: String },
}

/// Unified Akbuzat CLI for running the daemon, hub, native host, and operator/remote commands.
#[derive(Debug, Parser)]
#[command(
    name = "akbuzat",
    version,
    about,
    propagate_version = true,
    after_long_help = "Examples:\n  \
        akbuzat daemon start ~/.local/share/akbuzat\n  \
        akbuzat daemon logs -f ~/.local/share/akbuzat\n  \
        akbuzat trust ~/.local/share/akbuzat\n  \
        akbuzat apps list --json\n  \
        akbuzat lifecycle hold --app myide --reason Build -- cargo build\n  \
        akbuzat services call echo.copy --value hello\n  \
        akbuzat remote apps list"
)]
pub struct Cli {
    /// Print compact single-line JSON output.
    #[arg(long, global = true, help_heading = "Global Options")]
    pub json: bool,

    /// Runtime directory containing `client.json`, remote identity, or client grants.
    #[arg(
        long,
        env = "AKBUZAT_RUNTIME",
        global = true,
        value_name = "DIR",
        help_heading = "Global Options"
    )]
    pub runtime: Option<PathBuf>,

    /// Explicit JSON-RPC endpoint URL (overrides `client.json`).
    #[arg(
        long,
        env = "AKBUZAT_API",
        global = true,
        value_name = "URL",
        help_heading = "Global Options"
    )]
    pub api: Option<String>,

    /// Explicit Bearer authentication token (overrides `client.json`).
    #[arg(
        long,
        env = "AKBUZAT_TOKEN",
        global = true,
        value_name = "TOKEN",
        hide_env_values = true,
        help_heading = "Global Options"
    )]
    pub token: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Review and manage local application approvals.
    Permissions {
        #[command(subcommand)]
        action: permissions::Action,
    },
    /// Print the local operator token for web login (sensitive output).
    OperatorToken,
    /// Run the local Akbuzat daemon in the foreground.
    Serve {
        /// Runtime directory for daemon state, sockets, and certificates.
        #[arg(value_name = "DIRECTORY")]
        directory: PathBuf,

        /// Skip running built-in autostart apps/containers on initialization.
        #[arg(long)]
        no_autostart: bool,
    },

    /// Start, stop, restart, inspect, and view logs of the background Akbuzat daemon.
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },

    /// Install the runtime directory's Caddy local Root CA into system/browser trust stores.
    Trust {
        /// Persistent runtime directory containing (or to initialize) Caddy's local CA.
        /// Falls back to `--runtime` / `AKBUZAT_RUNTIME`.
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,
    },

    /// Remove the runtime directory's Caddy local Root CA from system/browser trust stores.
    Untrust {
        /// Runtime directory containing Caddy's local CA.
        /// Falls back to `--runtime` / `AKBUZAT_RUNTIME`.
        #[arg(value_name = "DIRECTORY")]
        directory: Option<PathBuf>,
    },

    /// Run the Chromium Native Messaging host bridge for a daemon runtime directory.
    Native {
        /// Runtime directory of the running daemon.
        #[arg(value_name = "DIRECTORY")]
        directory: PathBuf,
    },

    /// Run and manage the Akbuzat opaque WebSocket rendezvous hub.
    Hub {
        #[command(subcommand)]
        command: HubCommand,
    },

    /// Open an interactive line-delimited JSON-RPC 2.0 STDIO bridge to the local daemon.
    Rpc,

    /// Pair, list, revoke, and export QR invitations for remote Hub clients.
    Clients {
        #[command(subcommand)]
        command: ClientsCommand,
    },

    /// Manage remote identity and execute commands over an encrypted Noise KK Hub tunnel.
    Remote {
        #[command(subcommand)]
        command: RemoteCommand,
    },

    #[command(flatten)]
    RpcMethod(RpcCommand),
}

/// Shared JSON-RPC 2.0 command groups available both locally and via `akbuzat remote`.
#[derive(Debug, Subcommand)]
pub enum RpcCommand {
    /// Inspect available JSON-RPC API methods and schema.
    Api {
        #[command(subcommand)]
        command: ApiCommand,
    },

    /// Inspect current caller identity and effective permissions.
    #[command(name = "self")]
    Self_ {
        #[command(subcommand)]
        command: SelfCommand,
    },

    /// List, inspect, start, and stop managed applications.
    Apps {
        #[command(subcommand)]
        command: AppsCommand,
    },

    /// Manage launchers in the local user's application menu.
    Desktop {
        #[command(subcommand)]
        command: DesktopCommand,
    },

    /// Manage built-in autostart boot order and crash supervision policies.
    Autostart {
        #[command(subcommand)]
        command: AutostartCommand,
    },

    /// Manage application lifecycle holds (leases).
    Lifecycle {
        #[command(subcommand)]
        command: LifecycleCommand,
    },

    /// List, invoke, and cancel registered services.
    Services {
        #[command(subcommand)]
        command: ServicesCommand,
    },

    /// Emit and subscribe to daemon events.
    Events {
        #[command(subcommand)]
        command: EventsCommand,
    },

    /// Manage the calling application's secrets.
    Secrets {
        #[command(subcommand)]
        command: secrets::SecretCommand,
    },
    /// Show or close a notification for the calling application.
    Notifications {
        #[command(subcommand)]
        command: NotificationCommand,
    },
    /// Inspect global shortcuts or manage the calling application's bindings.
    Shortcuts {
        #[command(subcommand)]
        command: ShortcutCommand,
    },

    /// Inspect and resolve managed user and application storage folders.
    Storage {
        #[command(subcommand)]
        command: storage::StorageCommand,
    },

    /// Inspect host system information and session capabilities.
    System {
        #[command(subcommand)]
        command: system::SystemCommand,
    },

    /// Open native host file and directory picker dialogs.
    Dialogs {
        #[command(subcommand)]
        command: dialogs::DialogsCommand,
    },

    /// Open external URLs and allowed host files, reveal items, or move items to trash.
    Shell {
        #[command(subcommand)]
        command: shell::ShellCommand,
    },

    /// Inspect launch context, register custom URL schemes, or dispatch launch requests.
    Launch {
        #[command(subcommand)]
        command: launch::LaunchCommand,
    },

    /// Manage system tray icons and menus for applications.
    Tray {
        #[command(subcommand)]
        command: TrayCommand,
    },

    /// Manage system sleep inhibition leases.
    Power {
        #[command(subcommand)]
        command: power::PowerCommand,
    },

    /// Open application windows in app mode or default browser tab.
    Windows {
        #[command(subcommand)]
        command: windows::WindowsCommand,
    },

    /// Call any JSON-RPC method directly by full name.
    Call(CallArgs),
}

#[derive(Debug, Subcommand)]
pub enum NotificationCommand {
    Show {
        id: String,
        title: String,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        path: Option<String>,
    },
    Close {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ShortcutCommand {
    /// Inspect global shortcut backend capabilities and feature support.
    Capabilities,
    List,
    Register {
        id: String,
        keys: String,
        /// Trigger mode: `trigger` (default) or `hold` (press and release phases).
        #[arg(long)]
        mode: Option<String>,
    },
    Unregister {
        id: String,
    },
}

pub async fn execute(cli: Cli) -> Result<()> {
    let config = RuntimeConfig {
        runtime: cli.runtime,
        api: cli.api,
        token: cli.token,
    };

    match cli.command {
        Command::Permissions {
            action: permissions::Action::Query { name },
        } => {
            let result = OperatorClient::load(&config)?
                .call("permissions.query", serde_json::json!({ "name": name }))
                .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
        Command::Permissions {
            action: permissions::Action::Request { name, reason },
        } => {
            let mut params = serde_json::json!({ "name": name });
            if let Some(reason) = reason {
                params["reason"] = serde_json::json!(reason);
            }
            let result = OperatorClient::load(&config)?
                .call("permissions.request", params)
                .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
        Command::Permissions { .. } | Command::OperatorToken
            if config.token.is_some()
                || config.api.is_some()
                || std::env::var_os("AKBUZAT_APP_ID").is_some() =>
        {
            Err("use an operator terminal without app credentials".into())
        }
        Command::Permissions { action } => {
            permissions::run(&resolve_runtime_dir(None, config.runtime)?, action).await
        }
        Command::OperatorToken => {
            let credentials =
                akbuzat_credentials::Operator::load(&resolve_runtime_dir(None, config.runtime)?)?;
            if cli.json {
                println!("{}", serde_json::to_string(&credentials)?);
            } else {
                println!("{}", credentials.token);
            }
            Ok(())
        }
        Command::Serve {
            directory,
            no_autostart,
        } => {
            akbuzat_daemon::serve_with_options(
                &directory,
                akbuzat_daemon::ServeOptions { no_autostart },
            )
            .await
        }
        Command::Daemon { command } => daemon::run(command, config.runtime, cli.json).await,
        Command::Trust { directory } => {
            let dir = resolve_runtime_dir(directory, config.runtime)?;
            akbuzat_daemon::trust_ca(&dir).await
        }
        Command::Untrust { directory } => {
            let dir = resolve_runtime_dir(directory, config.runtime)?;
            akbuzat_daemon::untrust_ca(&dir).await
        }
        Command::Native { directory } => {
            let dir = directory.canonicalize()?;
            akbuzat_daemon::run_native_host(&dir)
        }
        Command::Hub { command } => meta::run_hub(command).await,
        Command::Rpc => OperatorClient::load(&config)?.stream(None).await,
        Command::Clients { command } => clients::run_local(command, &config, cli.json).await,
        Command::Remote { command } => remote::run(command, &config, cli.json).await,
        Command::RpcMethod(command) => {
            run_rpc(command, ExecContext::local(&config, cli.json)).await
        }
    }
}

pub(crate) fn resolve_runtime_dir(
    positional: Option<PathBuf>,
    global: Option<PathBuf>,
) -> Result<PathBuf> {
    positional
        .or(global)
        .ok_or_else(|| "pass a runtime DIRECTORY, set AKBUZAT_RUNTIME, or use --runtime".into())
}

pub(crate) async fn run_rpc(command: RpcCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        RpcCommand::Api { command } => meta::run_api(command, ctx).await,
        RpcCommand::Self_ { command } => meta::run_self(command, ctx).await,
        RpcCommand::Apps { command } => apps::run(command, ctx).await,
        RpcCommand::Desktop { command } => {
            let (method, id) = match command {
                DesktopCommand::Install { id } => ("desktop.install", id),
                DesktopCommand::Uninstall { id } => ("desktop.uninstall", id),
            };
            ctx.call(method, serde_json::json!({"id": id})).await
        }
        RpcCommand::Autostart { command } => autostart::run(command, ctx).await,
        RpcCommand::Lifecycle { command } => lifecycle::run(command, ctx).await,
        RpcCommand::Power { command } => power::run(command, ctx).await,
        RpcCommand::Services { command } => services::run(command, ctx).await,
        RpcCommand::Events { command } => events::run(command, ctx).await,
        RpcCommand::Secrets { command } => secrets::run(command, ctx).await,
        RpcCommand::Notifications { command } => {
            use serde_json::json;
            match command {
                NotificationCommand::Show {
                    id,
                    title,
                    body,
                    path,
                } => {
                    let action = path.map(|path| json!({"type":"open_url","path":path}));
                    ctx.call("notifications.show", json!({"id":id,"title":title,"body":body.unwrap_or_default(),"action":action})).await
                }
                NotificationCommand::Close { id } => {
                    ctx.call("notifications.close", json!({"id":id})).await
                }
            }
        }
        RpcCommand::Shortcuts { command } => {
            use serde_json::json;
            match command {
                ShortcutCommand::Capabilities => {
                    ctx.call("shortcuts.capabilities", json!({})).await
                }
                ShortcutCommand::List => ctx.call("shortcuts.list", json!({})).await,
                ShortcutCommand::Register { id, keys, mode } => {
                    let mut params = json!({ "id": id, "keys": keys });
                    if let Some(mode) = mode {
                        params["mode"] = json!(mode);
                    }
                    ctx.call("shortcuts.register", params).await
                }
                ShortcutCommand::Unregister { id } => {
                    ctx.call("shortcuts.unregister", json!({ "id": id })).await
                }
            }
        }
        RpcCommand::Storage { command } => storage::run(command, ctx).await,
        RpcCommand::System { command } => system::run(command, ctx).await,
        RpcCommand::Dialogs { command } => dialogs::run(command, ctx).await,
        RpcCommand::Shell { command } => shell::run(command, ctx).await,
        RpcCommand::Launch { command } => launch::run(command, ctx).await,
        RpcCommand::Tray { command } => tray::run(command, ctx).await,
        RpcCommand::Windows { command } => windows::run(command, ctx).await,
        RpcCommand::Call(args) => meta::run_call(args, ctx).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn verify_clap_definition() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_core_commands_and_global_flags() {
        let cli = Cli::try_parse_from(["akbuzat", "apps", "list", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Apps {
                command: AppsCommand::List
            })
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "--runtime",
            "/tmp/ak",
            "remote",
            "apps",
            "get",
            "myide",
        ])
        .unwrap();
        assert_eq!(cli.runtime, Some(PathBuf::from("/tmp/ak")));
        assert!(matches!(
            cli.command,
            Command::Remote {
                command: RemoteCommand::RpcMethod(RpcCommand::Apps {
                    command: AppsCommand::Get { ref id }
                })
            } if id == "myide"
        ));

        let cli = Cli::try_parse_from(["akbuzat", "trust", "/var/lib/akbuzat"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Trust {
                directory: Some(ref dir)
            } if dir == &PathBuf::from("/var/lib/akbuzat")
        ));

        let cli =
            Cli::try_parse_from(["akbuzat", "--runtime", "/var/lib/akbuzat", "untrust"]).unwrap();
        assert_eq!(cli.runtime, Some(PathBuf::from("/var/lib/akbuzat")));
        assert!(matches!(cli.command, Command::Untrust { directory: None }));
    }
}
