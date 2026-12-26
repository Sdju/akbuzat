//! `apps` CLI subcommands (`list`, `get`, `start`, `stop`).

use crate::cli::context::ExecContext;
use akbuzat_core::Result;
use clap::Subcommand;
use serde_json::json;

#[derive(Debug, Subcommand)]
pub enum AppsCommand {
    /// List registered application IDs visible to the caller.
    List,

    /// Inspect the state and active leases of an application.
    Get {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Start an application if it is not already running.
    Start {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Stop a running application.
    Stop {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },
}

pub(crate) async fn run(command: AppsCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        AppsCommand::List => ctx.call("apps.list", json!({})).await,
        AppsCommand::Get { id } => ctx.call("apps.get", json!({ "id": id })).await,
        AppsCommand::Start { id } => ctx.call("apps.start", json!({ "id": id })).await,
        AppsCommand::Stop { id } => ctx.call("apps.stop", json!({ "id": id })).await,
    }
}
