use super::context::{ExecContext, Target};
use akbuzat_core::Result;
use serde_json::json;

#[derive(Debug, clap::Subcommand)]
pub enum SystemCommand {
    /// Inspect host operating system, locale, and graphical session information.
    Info,
    /// Inspect availability of host system capabilities for the current session and caller.
    Capabilities,
}

pub(super) async fn run(command: SystemCommand, ctx: ExecContext<'_>) -> Result<()> {
    if matches!(ctx.target, Target::Remote(_)) {
        return Err("system requires a local daemon token".into());
    }
    match command {
        SystemCommand::Info => ctx.call("system.info", json!({})).await,
        SystemCommand::Capabilities => ctx.call("system.capabilities", json!({})).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_system_subcommands() {
        let cli = Cli::try_parse_from(["akbuzat", "system", "info"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::System {
                command: SystemCommand::Info
            })
        ));

        let cli = Cli::try_parse_from(["akbuzat", "system", "capabilities"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::System {
                command: SystemCommand::Capabilities
            })
        ));
    }
}
