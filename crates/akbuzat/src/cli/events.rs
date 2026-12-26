//! `events` CLI subcommands (`emit`, `subscribe`).

use crate::cli::context::{parse_json_value, read_stdin_json, ExecContext};
use akbuzat_core::Result;
use clap::Subcommand;
use serde_json::{json, Map, Value};

#[derive(Debug, Subcommand)]
pub enum EventsCommand {
    /// Emit an event on a topic.
    Emit {
        /// Event topic name (e.g. `demo.done`).
        #[arg(value_name = "TOPIC")]
        topic: String,

        /// Inline JSON payload for event `data`.
        #[arg(long, value_name = "JSON", value_parser = parse_json_value)]
        data: Option<Value>,

        /// Read JSON payload for event `data` from stdin.
        #[arg(long, conflicts_with = "data")]
        stdin: bool,
    },

    /// Subscribe to a live stream of events for a topic.
    Subscribe {
        /// Event topic name to subscribe to.
        #[arg(value_name = "TOPIC")]
        topic: String,

        /// Event source filter for remote subscriptions (e.g. `@operator` or an app ID).
        #[arg(long, value_name = "SOURCE")]
        source: Option<String>,
    },
}

pub(crate) async fn run(command: EventsCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        EventsCommand::Emit { topic, data, stdin } => {
            let mut map = Map::new();
            map.insert("topic".into(), json!(topic));
            if stdin {
                map.insert("data".into(), read_stdin_json().await?);
            } else if let Some(data) = data {
                map.insert("data".into(), data);
            }
            ctx.call("events.emit", Value::Object(map)).await
        }
        EventsCommand::Subscribe { topic, source } => {
            let mut map = Map::new();
            map.insert("topic".into(), json!(topic));
            if let Some(source) = source {
                map.insert("source".into(), json!(source));
            }
            ctx.call("events.subscribe", Value::Object(map)).await
        }
    }
}
