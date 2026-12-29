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
    /// Query the state of one of this application's own permissions.
    Query { name: String },
    /// Request one of this application's own permissions from the local operator.
    Request {
        name: String,
        #[arg(long)]
        reason: Option<String>,
    },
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
    /// Deny all pending dynamic requests or only the selected scopes.
    Deny {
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
    let (id, mut selected, mode) = match action {
        Action::List => {
            println!("{}", serde_json::to_string_pretty(&rows)?);
            return Ok(());
        }
        Action::Query { .. } | Action::Request { .. } => {
            return Err("query and request require application credentials".into());
        }
        Action::Approve { id, permissions } => (id, permissions, "grant"),
        Action::Revoke { id, permissions } => (id, permissions, "revoke"),
        Action::Deny { id, permissions } => (id, permissions, "deny"),
    };
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == id))
        .ok_or("unknown app")?;
    let mut params = json!({"id": id, "revision": row["revision"]});
    if mode == "grant" {
        if selected.is_empty() {
            selected = serde_json::from_value(row["requested"].clone())?;
            if let Some(pending) = row["pendingRequests"].as_array() {
                for req in pending {
                    if let Some(name) = req["name"].as_str() {
                        if !selected.iter().any(|s| s == name) {
                            selected.push(name.to_owned());
                        }
                    }
                }
            }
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
        let touches_admin = selected.iter().any(|p| p == "admin")
            || row["effective"]
                .as_array()
                .is_some_and(|a| a.iter().any(|p| p == "admin"));
        if selected.iter().any(|p| p == "admin") {
            eprintln!("WARNING: admin allows arbitrary command execution as the daemon user.");
            params["confirmAdmin"] = json!(id);
        }
        if touches_admin {
            eprintln!("This stops the current instance. Type {id} to approve:");
        } else {
            eprintln!("Type {id} to approve:");
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        if line.trim() != id {
            return Err("approval cancelled".into());
        }
    }
    if !selected.is_empty() {
        params["permissions"] = json!(selected);
    }
    let method = match mode {
        "grant" => "permissions.grant",
        "revoke" => "permissions.revoke",
        "deny" => "permissions.deny",
        _ => unreachable!(),
    };
    let result = call(dir, method, params).await?;
    if mode == "deny" {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        eprintln!("Saved.");
    }
    Ok(())
}
