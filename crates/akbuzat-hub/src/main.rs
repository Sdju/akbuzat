//! Standalone binary for the Akbuzat opaque rendezvous hub.

use akbuzat_hub::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Standalone Akbuzat opaque WebSocket rendezvous hub.
#[derive(Debug, Parser)]
#[command(
    name = "akbuzat-hub",
    version,
    about,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Listen address in `HOST:PORT` format (shorthand for `serve <ADDRESS>`).
    #[arg(required = true, value_name = "ADDRESS")]
    address: Option<String>,

    /// Optional directory with built web assets (serves `remote.html` at `/`).
    #[arg(long, env = "AKBUZAT_HUB_UI_DIR", global = true, value_name = "DIR")]
    ui_dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the WebSocket rendezvous relay on a TCP listen address.
    Serve {
        /// Listen address in `HOST:PORT` format (e.g. `127.0.0.1:4181`).
        #[arg(value_name = "ADDRESS")]
        address: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let addr = match cli.command {
        Some(Command::Serve { address }) => address,
        None => cli.address.ok_or("missing listen address")?,
    };
    akbuzat_hub::serve_with_ui(&addr, cli.ui_dir).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn verify_hub_cli() {
        Cli::command().debug_assert();
        let shorthand = Cli::try_parse_from(["akbuzat-hub", "127.0.0.1:4181"]).unwrap();
        assert!(shorthand.command.is_none());
        assert_eq!(shorthand.address.as_deref(), Some("127.0.0.1:4181"));
        assert!(shorthand.ui_dir.is_none());

        let serve = Cli::try_parse_from([
            "akbuzat-hub",
            "serve",
            "127.0.0.1:4181",
            "--ui-dir",
            "/app/ui",
        ])
        .unwrap();
        assert!(matches!(
            serve.command,
            Some(Command::Serve { ref address }) if address == "127.0.0.1:4181"
        ));
        assert_eq!(serve.ui_dir, Some(PathBuf::from("/app/ui")));
    }
}
