//! Standalone binary for the Akbuzat opaque rendezvous hub.

use akbuzat_hub::Result;
use clap::{Parser, Subcommand};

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
    akbuzat_hub::serve(&addr).await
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

        let serve = Cli::try_parse_from(["akbuzat-hub", "serve", "127.0.0.1:4181"]).unwrap();
        assert!(matches!(
            serve.command,
            Some(Command::Serve { ref address }) if address == "127.0.0.1:4181"
        ));
    }
}
