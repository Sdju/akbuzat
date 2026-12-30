//! Shared managed application resource metrics types.

use serde::{Deserialize, Serialize};

/// Default sampling interval in milliseconds.
pub const DEFAULT_METRICS_INTERVAL_MS: u64 = 2_000;

/// Minimum age in milliseconds before an on-demand request triggers a fresh sample.
pub const DEFAULT_METRICS_CACHE_TTL_MS: u64 = 1_000;

/// Source backend used to collect application metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricsSource {
    Procfs,
    Docker,
    Podman,
    None,
}

/// Resource usage snapshot for a managed application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppMetrics {
    pub id: String,
    pub running: bool,
    pub runtime: String,
    pub available: bool,
    pub source: MetricsSource,
    pub sampled_at_ms: Option<u64>,
    pub interval_ms: u64,
    pub cpu_percent: Option<f64>,
    pub memory_bytes: Option<u64>,
    pub process_count: Option<u32>,
    pub reason: Option<String>,
}

impl AppMetrics {
    /// Builds an unavailable snapshot (e.g. for static, stopped, or unsupported runtimes).
    pub fn unavailable(
        id: impl Into<String>,
        running: bool,
        runtime: impl Into<String>,
        source: MetricsSource,
        process_count: Option<u32>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            running,
            runtime: runtime.into(),
            available: false,
            source,
            sampled_at_ms: None,
            interval_ms: DEFAULT_METRICS_INTERVAL_MS,
            cpu_percent: None,
            memory_bytes: None,
            process_count,
            reason: Some(reason.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_metrics_in_camel_case() {
        let metrics = AppMetrics {
            id: "demo".into(),
            running: true,
            runtime: "process".into(),
            available: true,
            source: MetricsSource::Procfs,
            sampled_at_ms: Some(1_767_123_456_789),
            interval_ms: DEFAULT_METRICS_INTERVAL_MS,
            cpu_percent: Some(12.5),
            memory_bytes: Some(4096),
            process_count: Some(2),
            reason: None,
        };
        let value = serde_json::to_value(&metrics).unwrap();
        assert_eq!(value["id"], "demo");
        assert_eq!(value["running"], true);
        assert_eq!(value["source"], "procfs");
        assert_eq!(value["sampledAtMs"], 1_767_123_456_789u64);
        assert_eq!(value["intervalMs"], 2000u64);
        assert_eq!(value["cpuPercent"], 12.5);
        assert_eq!(value["memoryBytes"], 4096u64);
        assert_eq!(value["processCount"], 2u32);
        assert!(value["reason"].is_null());
        let decoded: AppMetrics = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, metrics);
    }
}
