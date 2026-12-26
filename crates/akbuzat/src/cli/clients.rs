//! `clients` CLI subcommands (`list`, `pair`, `revoke`, `qr`) for local and remote invocation.

use crate::{
    cli::context::{resolve_runtime_dir, ExecContext, OutputMode},
    client::RuntimeConfig,
};
use akbuzat_core::Result;
use akbuzat_tunnel::GrantStore;
use clap::{Args, Subcommand};
use serde_json::json;

#[derive(Debug, Subcommand)]
pub enum ClientsCommand {
    /// List locally paired remote clients and their granted permissions.
    List,

    /// Pair a remote client public key with a Hub URL and permission scopes.
    Pair {
        /// Unique client identifier (e.g. `phone`).
        #[arg(value_name = "ID")]
        id: String,

        /// Hub WebSocket base URL (e.g. `ws://127.0.0.1:4181` or `wss://hub.example.com`).
        #[arg(value_name = "HUB")]
        hub: String,

        /// Client's hex-encoded Curve25519 public key (from `akbuzat remote init`).
        #[arg(value_name = "PUBLIC_KEY")]
        public_key: String,

        /// Permission scopes granted to this client (e.g. `apps.get.myide`).
        #[arg(value_name = "PERMISSION")]
        permissions: Vec<String>,
    },

    /// Revoke a paired remote client.
    Revoke {
        /// Client identifier to revoke.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Fetch a paired client's pairing invitation as a QR code via the running daemon.
    Qr(ClientsQrArgs),
}

#[derive(Debug, Subcommand)]
pub enum RemoteClientsCommand {
    /// Request the client list over the remote tunnel.
    List,

    /// Request client revocation over the remote tunnel.
    Revoke {
        /// Client identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Request a client QR invitation over the remote tunnel.
    Qr(ClientsQrArgs),
}

#[derive(Debug, Args)]
pub struct ClientsQrArgs {
    /// Client identifier to generate a QR invitation for.
    #[arg(value_name = "ID")]
    pub id: String,

    /// Write raw PNG image bytes to stdout instead of a JSON Data URL object.
    #[arg(long, conflicts_with = "json")]
    pub png: bool,
}

pub(crate) async fn run_local(
    command: ClientsCommand,
    config: &RuntimeConfig,
    compact: bool,
) -> Result<()> {
    match command {
        ClientsCommand::List => {
            let dir = resolve_runtime_dir(config)?;
            let store = GrantStore::new(dir.join("clients"));
            std::fs::create_dir_all(store.dir())?;
            let entries = store.list()?;
            if compact {
                let summaries: Vec<_> = entries
                    .into_iter()
                    .map(|(name, grant)| grant.summary(name))
                    .collect();
                println!("{}", serde_json::to_string(&summaries)?);
            } else {
                for (name, grant) in entries {
                    println!("{name} {:?}", grant.permissions);
                }
            }
            Ok(())
        }
        ClientsCommand::Pair {
            id,
            hub,
            public_key,
            permissions,
        } => {
            let dir = resolve_runtime_dir(config)?;
            let store = GrantStore::new(dir.join("clients"));
            let grant = store.pair(&id, &hub, &public_key, permissions)?;
            println!("{}", serde_json::to_string(&grant.invitation())?);
            Ok(())
        }
        ClientsCommand::Revoke { id } => {
            let dir = resolve_runtime_dir(config)?;
            let store = GrantStore::new(dir.join("clients"));
            store.revoke(&id)
        }
        ClientsCommand::Qr(ClientsQrArgs { id, png }) => {
            let output = if png {
                OutputMode::Png
            } else {
                OutputMode::json(compact)
            };
            ExecContext::local(config, compact)
                .call_with_output("clients.qr", json!({ "id": id }), output)
                .await
        }
    }
}

pub(crate) async fn run_remote(command: RemoteClientsCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        RemoteClientsCommand::List => ctx.call("clients.list", json!({})).await,
        RemoteClientsCommand::Revoke { id } => {
            ctx.call("clients.revoke", json!({ "id": id })).await
        }
        RemoteClientsCommand::Qr(ClientsQrArgs { id, png }) => {
            let output = if png { OutputMode::Png } else { ctx.output() };
            ctx.call_with_output("clients.qr", json!({ "id": id }), output)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_clients_pair_and_qr() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "clients",
            "pair",
            "phone",
            "ws://127.0.0.1:4181",
            "deadbeef",
            "apps.get.myide",
            "services.echo.copy",
        ])
        .unwrap();
        let Command::Clients {
            command:
                ClientsCommand::Pair {
                    id,
                    hub,
                    public_key,
                    permissions,
                },
        } = cli.command
        else {
            panic!("expected clients pair");
        };
        assert_eq!(id, "phone");
        assert_eq!(hub, "ws://127.0.0.1:4181");
        assert_eq!(public_key, "deadbeef");
        assert_eq!(permissions, vec!["apps.get.myide", "services.echo.copy"]);

        let err = Cli::try_parse_from(["akbuzat", "clients", "qr", "phone", "--png", "--json"]);
        assert!(err.is_err());
    }
}
