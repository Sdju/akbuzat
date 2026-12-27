use super::context::{ExecContext, Target};
use akbuzat_core::{
    rpc::{valid_secret_value, SECRET_MAX_BYTES},
    Result,
};
use serde_json::json;
use tokio::io::AsyncReadExt;

#[derive(Debug, clap::Subcommand)]
pub enum SecretCommand {
    Available,
    Get {
        name: String,
    },
    /// Read the exact UTF-8 value from stdin, including trailing newlines.
    Set {
        name: String,
    },
    Delete {
        name: String,
    },
}

pub(super) fn check_local(ctx: ExecContext<'_>) -> Result<()> {
    if matches!(ctx.target, Target::Remote(_)) {
        return Err("secrets require a local application token".into());
    }
    Ok(())
}

pub(super) async fn run(command: SecretCommand, ctx: ExecContext<'_>) -> Result<()> {
    check_local(ctx)?;
    match command {
        SecretCommand::Available => ctx.call("secrets.available", json!({})).await,
        SecretCommand::Get { name } => ctx.call("secrets.get", json!({"name":name})).await,
        SecretCommand::Delete { name } => ctx.call("secrets.delete", json!({"name":name})).await,
        SecretCommand::Set { name } => {
            use std::io::IsTerminal;
            if std::io::stdin().is_terminal() {
                return Err("pipe the secret to stdin".into());
            }
            let mut value = String::new();
            tokio::io::stdin()
                .take((SECRET_MAX_BYTES + 1) as u64)
                .read_to_string(&mut value)
                .await?;
            if !valid_secret_value(&value) {
                return Err("invalid secret value".into());
            }
            ctx.call("secrets.set", json!({"name":name,"value":value}))
                .await
        }
    }
}
