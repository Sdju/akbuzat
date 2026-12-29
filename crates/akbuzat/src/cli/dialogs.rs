use super::context::{ExecContext, Target};
use akbuzat_core::{dialog::FileFilter, Result};
use serde_json::{json, Map, Value};

#[derive(Debug, clap::Subcommand)]
pub enum DialogsCommand {
    /// Open a native folder picker dialog on the host desktop.
    PickDirectory {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        default_path: Option<String>,
    },
    /// Open a native file picker dialog on the host desktop.
    OpenFiles {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        default_path: Option<String>,
        #[arg(long)]
        multiple: bool,
        /// Repeatable file filter in `Name=ext1,ext2` format (e.g. `--filter "Images=png,jpg"`).
        #[arg(long = "filter", value_name = "NAME=EXTS")]
        filters: Vec<String>,
    },
    /// Open a native save-file dialog on the host desktop.
    SaveFile {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        default_path: Option<String>,
        #[arg(long)]
        default_name: Option<String>,
        /// Repeatable file filter in `Name=ext1,ext2` format (e.g. `--filter "PDF=pdf"`).
        #[arg(long = "filter", value_name = "NAME=EXTS")]
        filters: Vec<String>,
    },
}

fn parse_filters(raw: &[String]) -> Result<Vec<FileFilter>> {
    let mut out = Vec::with_capacity(raw.len());
    for spec in raw {
        let (name, exts_raw) = spec.split_once('=').ok_or_else(|| {
            format!("invalid --filter `{spec}`: expected `Name=ext1,ext2` format")
        })?;
        let extensions: Vec<String> = exts_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let filter = FileFilter {
            name: name.trim().to_owned(),
            extensions,
        };
        if !filter.valid() {
            return Err(format!("invalid --filter `{spec}`").into());
        }
        out.push(filter);
    }
    Ok(out)
}

pub(super) async fn run(command: DialogsCommand, ctx: ExecContext<'_>) -> Result<()> {
    if matches!(ctx.target, Target::Remote(_)) {
        return Err("dialogs require a local application token".into());
    }
    match command {
        DialogsCommand::PickDirectory {
            title,
            default_path,
        } => {
            let mut params = Map::new();
            if let Some(title) = title {
                params.insert("title".into(), json!(title));
            }
            if let Some(default_path) = default_path {
                params.insert("defaultPath".into(), json!(default_path));
            }
            ctx.call("dialogs.pickDirectory", Value::Object(params))
                .await
        }
        DialogsCommand::OpenFiles {
            title,
            default_path,
            multiple,
            filters,
        } => {
            let parsed_filters = parse_filters(&filters)?;
            let mut params = Map::new();
            if let Some(title) = title {
                params.insert("title".into(), json!(title));
            }
            if let Some(default_path) = default_path {
                params.insert("defaultPath".into(), json!(default_path));
            }
            if multiple {
                params.insert("multiple".into(), json!(true));
            }
            if !parsed_filters.is_empty() {
                params.insert("filters".into(), json!(parsed_filters));
            }
            ctx.call("dialogs.openFiles", Value::Object(params)).await
        }
        DialogsCommand::SaveFile {
            title,
            default_path,
            default_name,
            filters,
        } => {
            let parsed_filters = parse_filters(&filters)?;
            let mut params = Map::new();
            if let Some(title) = title {
                params.insert("title".into(), json!(title));
            }
            if let Some(default_path) = default_path {
                params.insert("defaultPath".into(), json!(default_path));
            }
            if let Some(default_name) = default_name {
                params.insert("defaultName".into(), json!(default_name));
            }
            if !parsed_filters.is_empty() {
                params.insert("filters".into(), json!(parsed_filters));
            }
            ctx.call("dialogs.saveFile", Value::Object(params)).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_dialog_subcommands_and_filters() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "dialogs",
            "pick-directory",
            "--title",
            "Project",
            "--default-path",
            "/tmp",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Dialogs {
                command: DialogsCommand::PickDirectory { .. }
            })
        ));

        let cli = Cli::try_parse_from([
            "akbuzat",
            "dialogs",
            "open-files",
            "--multiple",
            "--filter",
            "Images=png,jpg",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Dialogs {
                command: DialogsCommand::OpenFiles {
                    multiple: true,
                    ..
                }
            })
        ));

        let parsed = parse_filters(&["Images=png, jpg".into(), "PDF=pdf".into()]).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "Images");
        assert_eq!(parsed[0].extensions, vec!["png", "jpg"]);
        assert!(parse_filters(&["missing-equals".into()]).is_err());
        assert!(parse_filters(&["Bad=*.png".into()]).is_err());
    }
}
