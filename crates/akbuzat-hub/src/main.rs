//! Standalone binary for the Akbuzat opaque rendezvous hub.

use akbuzat_hub::{HubConfig, Result, DEFAULT_MAX_CONNECTIONS};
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

    /// Optional registration token required for `/v1/listen/*` daemon connections.
    #[arg(long, env = "AKBUZAT_HUB_TOKEN", global = true, value_name = "TOKEN")]
    token: Option<String>,

    /// Optional base domain for isolated app subdomains (`*.<DOMAIN>`).
    #[arg(long, env = "AKBUZAT_HUB_DOMAIN", global = true, value_name = "DOMAIN")]
    domain: Option<String>,

    /// Maximum concurrent relay slots (waiting + paired sessions).
    #[arg(
        long,
        env = "AKBUZAT_HUB_MAX_CONNECTIONS",
        global = true,
        default_value_t = DEFAULT_MAX_CONNECTIONS,
        value_name = "COUNT"
    )]
    max_connections: usize,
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
    akbuzat_hub::serve_with_config(
        &addr,
        HubConfig {
            ui_dir: cli.ui_dir,
            token: cli.token,
            domain: cli.domain,
            max_connections: cli.max_connections,
        },
    )
    .await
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
        assert!(shorthand.token.is_none());
        assert_eq!(shorthand.max_connections, DEFAULT_MAX_CONNECTIONS);

        let serve = Cli::try_parse_from([
            "akbuzat-hub",
            "serve",
            "127.0.0.1:4181",
            "--ui-dir",
            "/app/ui",
            "--token",
            "secret-tok",
            "--max-connections",
            "512",
        ])
        .unwrap();
        assert!(matches!(
            serve.command,
            Some(Command::Serve { ref address }) if address == "127.0.0.1:4181"
        ));
        assert_eq!(serve.ui_dir, Some(PathBuf::from("/app/ui")));
        assert_eq!(serve.token.as_deref(), Some("secret-tok"));
        assert_eq!(serve.max_connections, 512);
    }
}
