//! `services` CLI subcommands (`list`, `call`, `cancel`) and dynamic parameter parsing.

use crate::cli::context::{
    parse_json_param, parse_string_param, read_stdin_json, ExecContext, OutputMode,
};
use akbuzat_core::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};

#[derive(Debug, Subcommand)]
pub enum ServicesCommand {
    /// List registered service methods accessible to the caller.
    List,

    /// Call a registered service method.
    Call(ServicesCallArgs),

    /// Cancel an in-flight service operation by operation ID.
    Cancel {
        /// Operation identifier passed via `--operation`.
        #[arg(value_name = "ID")]
        id: String,
    },
}

#[derive(Debug, Args)]
#[command(after_long_help = "Service parameters can be provided via:\n  \
        - Dynamic flags:         --value hello  or  --value=hello\n  \
        - String key/value:      -p value=hello\n  \
        - Typed JSON key/value:  -P count=5 -P enabled=true\n  \
        - Stdin JSON object:     echo '{\"count\":5}' | akbuzat services call echo.copy --stdin")]
pub struct ServicesCallArgs {
    /// Service method in `SERVICE.METHOD` format (e.g. `echo.copy`).
    #[arg(value_name = "METHOD")]
    pub method: String,

    /// Operation identifier for cancellation via `services cancel`.
    #[arg(long, value_name = "OPERATION")]
    pub operation: Option<String>,

    /// Read the service `params` JSON object from stdin.
    #[arg(long)]
    pub stdin: bool,

    /// Pass a string service parameter as `KEY=VALUE` (repeatable).
    #[arg(
        short = 'p',
        long = "param",
        value_name = "KEY=VALUE",
        value_parser = parse_string_param
    )]
    pub params: Vec<(String, String)>,

    /// Pass a typed JSON service parameter as `KEY=JSON` (repeatable).
    #[arg(
        short = 'P',
        long = "param-json",
        value_name = "KEY=JSON",
        value_parser = parse_json_param
    )]
    pub json_params: Vec<(String, Value)>,

    /// Dynamic service parameters as `--KEY VALUE` or `--KEY=VALUE`.
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "--KEY VALUE"
    )]
    pub extra: Vec<String>,
}

pub(crate) async fn run(command: ServicesCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        ServicesCommand::List => ctx.call("services.list", json!({})).await,
        ServicesCommand::Cancel { id } => ctx.call("services.cancel", json!({ "id": id })).await,
        ServicesCommand::Call(call) => {
            let (params, extra_compact) = build_call_params(call).await?;
            let output = OutputMode::json(ctx.compact || extra_compact);
            ctx.call_with_output("services.call", params, output).await
        }
    }
}

async fn build_call_params(call: ServicesCallArgs) -> Result<(Value, bool)> {
    let parsed_extra = parse_extra_args(&call.extra)?;
    let use_stdin = call.stdin || parsed_extra.stdin;
    let operation = parsed_extra.operation.or(call.operation);

    let mut service_params = if use_stdin {
        let value = read_stdin_json().await?;
        value
            .as_object()
            .ok_or("expected a JSON object on stdin")?
            .clone()
    } else {
        Map::new()
    };

    for (key, value) in call.params {
        service_params.insert(key, Value::String(value));
    }
    for (key, value) in call.json_params {
        service_params.insert(key, value);
    }
    for (key, value) in parsed_extra.params {
        service_params.insert(key, Value::String(value));
    }

    let mut rpc_params = Map::new();
    rpc_params.insert("method".into(), Value::String(call.method));
    if let Some(operation) = operation {
        rpc_params.insert("operation".into(), Value::String(operation));
    }
    if use_stdin || !service_params.is_empty() {
        rpc_params.insert("params".into(), Value::Object(service_params));
    }

    Ok((Value::Object(rpc_params), parsed_extra.compact))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedExtraArgs {
    operation: Option<String>,
    stdin: bool,
    compact: bool,
    params: Vec<(String, String)>,
}

fn parse_extra_args(extra: &[String]) -> Result<ParsedExtraArgs> {
    let mut parsed = ParsedExtraArgs::default();
    let mut iter = extra.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => parsed.compact = true,
            "--stdin" => parsed.stdin = true,
            "--operation" => {
                let val = iter.next().ok_or("missing value for option --operation")?;
                parsed.operation = Some(val.clone());
            }
            _ => {
                let Some(rest) = arg.strip_prefix("--") else {
                    return Err(format!("unexpected argument: {arg}").into());
                };
                if rest.is_empty() {
                    return Err("unexpected '--' argument".into());
                }
                let (key, val) = if let Some((k, v)) = rest.split_once('=') {
                    (k, v.to_owned())
                } else {
                    let v = iter
                        .next()
                        .ok_or_else(|| format!("missing value for option --{rest}"))?;
                    (rest, v.clone())
                };
                if key.is_empty() {
                    return Err(format!("invalid option: {arg}").into());
                }
                if key == "operation" {
                    parsed.operation = Some(val);
                } else {
                    parsed.params.push((key.to_owned(), val));
                }
            }
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_services_call_with_dynamic_and_typed_params() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "services",
            "call",
            "echo.copy",
            "-p",
            "name=alice",
            "-P",
            "count=5",
            "--value",
            "hello",
            "--json",
        ])
        .unwrap();
        let Command::RpcMethod(RpcCommand::Services {
            command: ServicesCommand::Call(call),
        }) = cli.command
        else {
            panic!("expected services call");
        };
        assert_eq!(call.method, "echo.copy");
        assert_eq!(call.params, vec![("name".into(), "alice".into())]);
        assert_eq!(call.json_params, vec![("count".into(), json!(5))]);
        assert_eq!(call.extra, vec!["--value", "hello", "--json"]);
    }

    #[test]
    fn parses_extra_service_flags_and_equals_syntax() {
        let raw: Vec<String> = [
            "--value",
            "hello",
            "--mode=fast",
            "--operation",
            "job1",
            "--json",
            "--stdin",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_extra_args(&raw).unwrap();
        assert_eq!(parsed.operation.as_deref(), Some("job1"));
        assert!(parsed.compact);
        assert!(parsed.stdin);
        assert_eq!(
            parsed.params,
            vec![
                ("value".into(), "hello".into()),
                ("mode".into(), "fast".into()),
            ]
        );
    }

    #[test]
    fn rejects_invalid_extra_service_args() {
        assert!(parse_extra_args(&["positional".into()]).is_err());
        assert!(parse_extra_args(&["--value".into()]).is_err());
        assert!(parse_extra_args(&["--=bad".into()]).is_err());
    }
}
