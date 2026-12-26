//! `tray` CLI subcommands (`list`, `get`, `set`, `clear`).

use crate::cli::context::{parse_json_value, read_stdin_json, ExecContext};
use akbuzat_core::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};

#[derive(Debug, Subcommand)]
pub enum TrayCommand {
    /// List active application tray entries and backend status.
    List,

    /// Inspect effective tray state for an application.
    Get {
        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },

    /// Set or update the dynamic tray icon and menu for an application.
    Set(TraySetArgs),

    /// Clear dynamic tray state for an application (reverting to static config if any).
    Clear {
        /// Target application ID (required for operators; defaults to caller app).
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct TraySetArgs {
    /// Target application ID (required for operators; defaults to caller app).
    #[arg(long, value_name = "APP")]
    pub app: Option<String>,

    /// Short title displayed for the tray item.
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Tooltip text shown on hover.
    #[arg(long, value_name = "TEXT")]
    pub tooltip: Option<String>,

    /// Icon file path or theme icon name.
    #[arg(long, value_name = "ICON")]
    pub icon: Option<String>,

    /// Tray status (`active`, `passive`, or `attention`).
    #[arg(long, value_name = "STATUS")]
    pub status: Option<String>,

    /// JSON object describing the primary click action.
    #[arg(long, value_name = "JSON", value_parser = parse_json_value)]
    pub click: Option<Value>,

    /// JSON array of context menu items.
    #[arg(long, value_name = "JSON", value_parser = parse_json_value)]
    pub items: Option<Value>,

    /// Read full or base tray JSON object from stdin.
    #[arg(long)]
    pub stdin: bool,
}

pub(crate) async fn run(command: TrayCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        TrayCommand::List => ctx.call("tray.list", json!({})).await,
        TrayCommand::Get { app } => {
            let mut map = Map::new();
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("tray.get", Value::Object(map)).await
        }
        TrayCommand::Set(args) => run_set(args, ctx).await,
        TrayCommand::Clear { app } => {
            let mut map = Map::new();
            if let Some(app) = app {
                map.insert("app".into(), json!(app));
            }
            ctx.call("tray.clear", Value::Object(map)).await
        }
    }
}

async fn run_set(args: TraySetArgs, ctx: ExecContext<'_>) -> Result<()> {
    let mut map = Map::new();
    if args.stdin {
        let value = read_stdin_json().await?;
        let obj = value.as_object().ok_or("expected a JSON object on stdin")?;
        map.extend(obj.clone());
    }
    if let Some(app) = args.app {
        map.insert("app".into(), json!(app));
    }
    if let Some(title) = args.title {
        map.insert("title".into(), json!(title));
    }
    if let Some(tooltip) = args.tooltip {
        map.insert("tooltip".into(), json!(tooltip));
    }
    if let Some(icon) = args.icon {
        map.insert("icon".into(), json!(icon));
    }
    if let Some(status) = args.status {
        map.insert("status".into(), json!(status));
    }
    if let Some(click) = args.click {
        map.insert("click".into(), click);
    }
    if let Some(items) = args.items {
        map.insert("items".into(), items);
    }
    ctx.call("tray.set", Value::Object(map)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_tray_subcommands() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "tray",
            "set",
            "--app",
            "myide",
            "--title",
            "My IDE",
            "--tooltip",
            "Running",
            "--status",
            "attention",
        ])
        .unwrap();
        let Command::RpcMethod(RpcCommand::Tray {
            command: TrayCommand::Set(args),
        }) = cli.command
        else {
            panic!("expected tray set");
        };
        assert_eq!(args.app.as_deref(), Some("myide"));
        assert_eq!(args.title.as_deref(), Some("My IDE"));
        assert_eq!(args.tooltip.as_deref(), Some("Running"));
        assert_eq!(args.status.as_deref(), Some("attention"));

        let list = Cli::try_parse_from(["akbuzat", "tray", "list", "--json"]).unwrap();
        assert!(matches!(
            list.command,
            Command::RpcMethod(RpcCommand::Tray {
                command: TrayCommand::List
            })
        ));
    }
}
