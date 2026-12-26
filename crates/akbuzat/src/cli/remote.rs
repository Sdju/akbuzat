//! `remote` CLI subcommands (`init`, `trust`, remote `clients`, and flattened RPC commands).

use crate::{
    cli::{
        clients::{self, RemoteClientsCommand},
        context::{resolve_runtime_dir, ExecContext},
        run_rpc, RpcCommand,
    },
    client::RuntimeConfig,
};
use akbuzat_core::{crypto::encode_hex_key, peer::Peer, Result};
use akbuzat_tunnel::store::{init_remote_identity, trust_remote_peer};
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub enum RemoteCommand {
    /// Generate a new Noise keypair in the runtime directory and print its hex public key.
    Init,

    /// Read a pairing invitation JSON from stdin and save it as the trusted host peer.
    Trust,

    /// Remote client RPC methods (normally restricted on the daemon).
    Clients {
        #[command(subcommand)]
        command: RemoteClientsCommand,
    },

    #[command(flatten)]
    RpcMethod(RpcCommand),
}

pub(crate) async fn run(
    command: RemoteCommand,
    config: &RuntimeConfig,
    compact: bool,
) -> Result<()> {
    match command {
        RemoteCommand::Init => {
            let dir = resolve_runtime_dir(config)?;
            let public = init_remote_identity(&dir)?;
            println!("{}", encode_hex_key(&public));
            Ok(())
        }
        RemoteCommand::Trust => {
            let dir = resolve_runtime_dir(config)?;
            let peer: Peer = serde_json::from_reader(std::io::stdin().lock())?;
            trust_remote_peer(&dir, &peer)
        }
        RemoteCommand::Clients { command } => {
            clients::run_remote(command, ExecContext::remote(config, compact)).await
        }
        RemoteCommand::RpcMethod(command) => {
            run_rpc(command, ExecContext::remote(config, compact)).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{clients::ClientsQrArgs, events::EventsCommand, Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_remote_clients_qr_and_events_subscribe() {
        let cli = Cli::try_parse_from(["akbuzat", "remote", "clients", "qr", "phone"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Remote {
                command: RemoteCommand::Clients {
                    command: RemoteClientsCommand::Qr(ClientsQrArgs { ref id, png: false })
                }
            } if id == "phone"
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "remote",
            "events",
            "subscribe",
            "demo.done",
            "--source",
            "myide",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Remote {
                command: RemoteCommand::RpcMethod(RpcCommand::Events {
                    command: EventsCommand::Subscribe { ref topic, ref source }
                })
            } if topic == "demo.done" && source.as_deref() == Some("myide")
        ));
    }
}
