use crate::client::{OperatorClient, RuntimeConfig};
use akbuzat_core::Result;
use akbuzat_daemon::{approvals, config::Config, platform};
use clap::Subcommand;
use serde_json::{json, Value};
use std::{
    io::{self, IsTerminal},
    path::Path,
};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Compare requests with approved permissions.
    List,
    /// Approve all requested permissions or replace approvals with the selected scopes.
    Approve {
        id: String,
        permissions: Vec<String>,
    },
    /// Revoke all permissions or only the selected scopes.
    Revoke {
        id: String,
        permissions: Vec<String>,
    },
}

async fn call(dir: &Path, method: &str, params: Value) -> Result<Value> {
    if platform::is_locked(dir) {
        let client = OperatorClient::load(&RuntimeConfig {
            runtime: Some(dir.to_owned()),
            ..Default::default()
        })?;
        return client.call(method, params).await;
    }
    let config = Config::load(Path::new("akbuzat.toml"))?;
    config.validate()?;
    approvals::manage(dir, &config.apps, method, &params).map_err(|(_, msg)| msg.into())
}

pub async fn run(dir: &Path, action: Action) -> Result<()> {
    let rows = call(dir, "permissions.list", json!({})).await?;
    let (id, mut selected, grant) = match action {
        Action::List => {
            println!("{}", serde_json::to_string_pretty(&rows)?);
            return Ok(());
        }
        Action::Approve { id, permissions } => (id, permissions, true),
        Action::Revoke { id, permissions } => (id, permissions, false),
    };
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == id))
        .ok_or("unknown app")?;
    let mut params = json!({"id":id,"revision":row["revision"]});
    if grant {
        if selected.is_empty() {
            selected = serde_json::from_value(row["requested"].clone())?;
        }
        if selected.is_empty() {
            return Err("no requested permissions".into());
        }
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err("approval requires an interactive terminal".into());
        }
        eprintln!(
            "Review launch configuration and selected permissions:\n{}\n{}",
            serde_json::to_string_pretty(&row["launch"])?,
            serde_json::to_string(&selected)?
        );
        if selected.iter().any(|p| p == "admin") {
            eprintln!("WARNING: admin allows arbitrary command execution as the daemon user.");
            params["confirmAdmin"] = json!(id);
        }
        eprintln!("This stops the current instance. Type {id} to approve:");
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        if line.trim() != id {
            return Err("approval cancelled".into());
        }
    }
    if !selected.is_empty() {
        params["permissions"] = json!(selected);
    }
    call(
        dir,
        if grant {
            "permissions.grant"
        } else {
            "permissions.revoke"
        },
        params,
    )
    .await?;
    eprintln!("Saved. New permissions apply on the next launch.");
    Ok(())
}
