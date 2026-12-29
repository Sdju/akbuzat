use super::context::{ExecContext, Target};
use akbuzat_core::Result;
use serde_json::json;

#[derive(Debug, clap::Subcommand)]
pub enum ShellCommand {
    /// Open an external URL in the host default handler.
    OpenExternal {
        /// External URL to open (e.g. `https://example.com`).
        url: String,
    },
    /// Open an allowed host file or directory in the default application.
    OpenPath {
        /// Absolute host path inside an allowed directory.
        path: String,
    },
    /// Reveal an allowed host file or directory in the system file manager.
    ShowItemInFolder {
        /// Absolute host path inside an allowed directory.
        path: String,
    },
    /// Move an allowed host file or directory to the system trash.
    TrashItem {
        /// Absolute host path inside an allowed directory.
        path: String,
    },
}

pub(super) async fn run(command: ShellCommand, ctx: ExecContext<'_>) -> Result<()> {
    if matches!(ctx.target, Target::Remote(_)) {
        return Err("shell actions require a local application token".into());
    }
    match command {
        ShellCommand::OpenExternal { url } => {
            ctx.call("shell.openExternal", json!({ "url": url })).await
        }
        ShellCommand::OpenPath { path } => {
            ctx.call("shell.openPath", json!({ "path": path })).await
        }
        ShellCommand::ShowItemInFolder { path } => {
            ctx.call("shell.showItemInFolder", json!({ "path": path }))
                .await
        }
        ShellCommand::TrashItem { path } => {
            ctx.call("shell.trashItem", json!({ "path": path })).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_shell_subcommands() {
        let cli = Cli::try_parse_from(["akbuzat", "shell", "open-external", "https://example.com"])
            .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Shell {
                command: ShellCommand::OpenExternal { ref url }
            }) if url == "https://example.com"
        ));

        let cli =
            Cli::try_parse_from(["akbuzat", "shell", "open-path", "/tmp/report.pdf"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Shell {
                command: ShellCommand::OpenPath { ref path }
            }) if path == "/tmp/report.pdf"
        ));

        let cli =
            Cli::try_parse_from(["akbuzat", "shell", "show-item-in-folder", "/tmp/report.pdf"])
                .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Shell {
                command: ShellCommand::ShowItemInFolder { ref path }
            }) if path == "/tmp/report.pdf"
        ));

        let cli = Cli::try_parse_from(["akbuzat", "shell", "trash-item", "/tmp/old.pdf"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Shell {
                command: ShellCommand::TrashItem { ref path }
            }) if path == "/tmp/old.pdf"
        ));
    }
}
