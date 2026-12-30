use super::context::{ExecContext, Target};
use akbuzat_core::Result;
use serde_json::json;

#[derive(Debug, clap::Subcommand)]
pub enum LaunchCommand {
    /// Inspect launch context for the current application (or `--app` as operator).
    Info {
        /// Application ID (operator only).
        #[arg(long)]
        app: Option<String>,
    },
    /// Check whether a custom URL scheme is registered for the application.
    IsProtocolRegistered {
        /// Custom URL scheme name (e.g. `projector`).
        scheme: String,
        /// Application ID (operator only).
        #[arg(long)]
        app: Option<String>,
    },
    /// Register a custom URL scheme handler for an application (operator only).
    RegisterProtocol {
        /// Application ID.
        id: String,
        /// Custom URL scheme name (e.g. `projector`).
        scheme: String,
    },
    /// Unregister a custom URL scheme handler owned by this runtime (operator only).
    UnregisterProtocol {
        /// Application ID.
        id: String,
        /// Custom URL scheme name (e.g. `projector`).
        scheme: String,
    },
    /// Dispatch a URL, file paths, or arguments to an application, starting it if stopped.
    Dispatch {
        /// Application ID.
        id: String,
        /// Custom URL to deliver (e.g. `projector://open?path=/tmp/demo`).
        #[arg(long)]
        url: Option<String>,
        /// Absolute host file paths to deliver (repeatable).
        #[arg(long = "file")]
        files: Vec<String>,
        /// Extra untrusted arguments to deliver (repeatable).
        #[arg(long = "arg", allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

pub(super) async fn run(command: LaunchCommand, ctx: ExecContext<'_>) -> Result<()> {
    if matches!(ctx.target, Target::Remote(_)) {
        return Err("launch commands require a local daemon connection".into());
    }
    match command {
        LaunchCommand::Info { app } => {
            let params = match app {
                Some(app) => json!({ "app": app }),
                None => json!({}),
            };
            ctx.call("launch.info", params).await
        }
        LaunchCommand::IsProtocolRegistered { scheme, app } => {
            let mut params = json!({ "scheme": scheme });
            if let Some(app) = app {
                params["app"] = json!(app);
            }
            ctx.call("launch.isProtocolRegistered", params).await
        }
        LaunchCommand::RegisterProtocol { id, scheme } => {
            ctx.call(
                "launch.registerProtocol",
                json!({ "id": id, "scheme": scheme }),
            )
            .await
        }
        LaunchCommand::UnregisterProtocol { id, scheme } => {
            ctx.call(
                "launch.unregisterProtocol",
                json!({ "id": id, "scheme": scheme }),
            )
            .await
        }
        LaunchCommand::Dispatch {
            id,
            url,
            files,
            args,
        } => {
            let mut params = json!({ "id": id });
            if let Some(url) = url {
                params["url"] = json!(url);
            }
            if !files.is_empty() {
                params["files"] = json!(files);
            }
            if !args.is_empty() {
                params["args"] = json!(args);
            }
            ctx.call("launch.dispatch", params).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_launch_subcommands() {
        let cli = Cli::try_parse_from(["akbuzat", "launch", "info", "--app", "demo"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Launch {
                command: LaunchCommand::Info { app: Some(ref app) }
            }) if app == "demo"
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "launch",
            "is-protocol-registered",
            "projector",
            "--app",
            "demo",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Launch {
                command: LaunchCommand::IsProtocolRegistered {
                    ref scheme,
                    app: Some(ref app)
                }
            }) if scheme == "projector" && app == "demo"
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "launch",
            "register-protocol",
            "demo",
            "projector",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Launch {
                command: LaunchCommand::RegisterProtocol { ref id, ref scheme }
            }) if id == "demo" && scheme == "projector"
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "launch",
            "unregister-protocol",
            "demo",
            "projector",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Launch {
                command: LaunchCommand::UnregisterProtocol { ref id, ref scheme }
            }) if id == "demo" && scheme == "projector"
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "launch",
            "dispatch",
            "demo",
            "--url",
            "projector://open?path=/tmp/a",
            "--file",
            "/tmp/a.txt",
            "--arg",
            "--focus",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Launch {
                command: LaunchCommand::Dispatch {
                    ref id,
                    url: Some(ref url),
                    ref files,
                    ref args,
                }
            }) if id == "demo"
                && url == "projector://open?path=/tmp/a"
                && files == &vec!["/tmp/a.txt".to_string()]
                && args == &vec!["--focus".to_string()]
        ));
    }
}
