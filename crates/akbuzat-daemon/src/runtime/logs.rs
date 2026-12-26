//! Per-application ring buffer and live event streaming for stdout/stderr logs.

use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    sync::broadcast,
};

const MAX_LOG_LINES: usize = 2000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub seq: u64,
    pub ts_ms: u64,
    pub stream: &'static str,
    pub line: String,
}

#[derive(Default)]
struct BufferInner {
    next_seq: u64,
    lines: VecDeque<LogEntry>,
}

#[derive(Clone, Default)]
pub struct LogBuffer {
    inner: Arc<Mutex<BufferInner>>,
}

impl LogBuffer {
    pub fn push(&self, stream: &'static str, line: String) -> LogEntry {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut inner = self.inner.lock().unwrap();
        inner.next_seq += 1;
        let entry = LogEntry {
            seq: inner.next_seq,
            ts_ms,
            stream,
            line,
        };
        if inner.lines.len() >= MAX_LOG_LINES {
            inner.lines.pop_front();
        }
        inner.lines.push_back(entry.clone());
        entry
    }

    pub fn tail(&self, limit: usize) -> Vec<LogEntry> {
        let inner = self.inner.lock().unwrap();
        let count = limit.min(inner.lines.len());
        let skip = inner.lines.len().saturating_sub(count);
        inner.lines.iter().skip(skip).cloned().collect()
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.lines.clear();
    }
}

pub fn log_topic(app_id: &str) -> String {
    format!("apps.logs.{app_id}")
}

/// Spawns a background task reading lines from `reader`, appending to `buffer`,
/// and publishing them as `apps.logs.<app_id>` events when an event bus is attached.
pub fn spawn_stream_reader<R>(
    reader: R,
    stream: &'static str,
    app_id: String,
    buffer: LogBuffer,
    events: Option<broadcast::Sender<Value>>,
) where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        let topic = log_topic(&app_id);
        while let Ok(Some(line)) = lines.next_line().await {
            let entry = buffer.push(stream, line);
            if let Some(tx) = &events {
                let _ = tx.send(json!({
                    "topic": topic,
                    "source": app_id,
                    "data": entry,
                }));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_tails_and_caps() {
        let buf = LogBuffer::default();
        for i in 0..25 {
            buf.push("stdout", format!("line {i}"));
        }
        let last5 = buf.tail(5);
        assert_eq!(last5.len(), 5);
        assert_eq!(last5[0].line, "line 20");
        assert_eq!(last5[4].line, "line 24");
        assert_eq!(last5[4].seq, 25);
    }
}
