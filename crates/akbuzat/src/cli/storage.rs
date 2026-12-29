use super::context::{ExecContext, Target};
use akbuzat_core::Result;
use clap::ValueEnum;
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum UserFolderArg {
    Downloads,
    Documents,
    Desktop,
}

impl UserFolderArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Documents => "documents",
            Self::Desktop => "desktop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AppFolderArg {
    Data,
    Config,
    Cache,
    Logs,
}

impl AppFolderArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Config => "config",
            Self::Cache => "cache",
            Self::Logs => "logs",
        }
    }
}

#[derive(Debug, clap::Subcommand)]
pub enum StorageCommand {
    /// Inspect managed storage folders and runtime filesystem context.
    Info,
    /// Resolve a standard host user folder (`downloads`, `documents`, `desktop`).
    UserFolder {
        #[arg(value_enum)]
        name: UserFolderArg,
    },
    /// Resolve and ensure an application persistent folder (`data`, `config`, `cache`, `logs`).
    AppFolder {
        #[arg(value_enum)]
        name: AppFolderArg,
    },
}

pub(super) async fn run(command: StorageCommand, ctx: ExecContext<'_>) -> Result<()> {
    if matches!(ctx.target, Target::Remote(_)) {
        return Err("storage requires a local application token".into());
    }
    match command {
        StorageCommand::Info => ctx.call("storage.info", json!({})).await,
        StorageCommand::UserFolder { name } => {
            ctx.call("storage.getUserFolder", json!({ "name": name.as_str() }))
                .await
        }
        StorageCommand::AppFolder { name } => {
            ctx.call("storage.getAppFolder", json!({ "name": name.as_str() }))
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_storage_subcommands_and_rejects_unknown_folders() {
        let cli = Cli::try_parse_from(["akbuzat", "storage", "info"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Storage {
                command: StorageCommand::Info
            })
        ));

        let cli = Cli::try_parse_from(["akbuzat", "storage", "user-folder", "downloads"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Storage {
                command: StorageCommand::UserFolder {
                    name: UserFolderArg::Downloads
                }
            })
        ));

        let cli = Cli::try_parse_from(["akbuzat", "storage", "app-folder", "logs"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Storage {
                command: StorageCommand::AppFolder {
                    name: AppFolderArg::Logs
                }
            })
        ));

        assert!(Cli::try_parse_from(["akbuzat", "storage", "user-folder", "music"]).is_err());
        assert!(Cli::try_parse_from(["akbuzat", "storage", "app-folder", "tmp"]).is_err());
    }
}
