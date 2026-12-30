//! Resource metrics collection for managed processes and containers.

mod container;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(test)]
mod tests;

use crate::config::AppRuntime;
use akbuzat_core::metrics::{
    AppMetrics, MetricsSource, DEFAULT_METRICS_CACHE_TTL_MS, DEFAULT_METRICS_INTERVAL_MS,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WARMUP_CACHE_TTL_MS: u64 = 250;

/// Snapshot of a managed application's runtime handles needed to collect metrics.
#[derive(Debug, Clone)]
pub struct MetricsTarget {
    pub app_id: String,
    pub runtime: AppRuntime,
    pub running: bool,
    pub instance_id: Option<String>,
    pub root_pid: Option<u32>,
    pub container_name: Option<String>,
    pub compose_project: Option<String>,
    pub compose_engine: Option<String>,
    pub compose_files: Vec<PathBuf>,
    pub compose_profiles: Vec<String>,
    pub cwd: PathBuf,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Default)]
pub(crate) struct ProcBaseline {
    pub(crate) root_pid: u32,
    pub(crate) root_starttime: u64,
    pub(crate) sampled_at: Option<Instant>,
    pub(crate) cpu_ticks: HashMap<(u32, u64), (u64, u64)>,
}

#[derive(Debug, Clone)]
struct CachedAppMetrics {
    instance_id: Option<String>,
    sampled_at: Instant,
    metrics: AppMetrics,
    #[cfg(target_os = "linux")]
    proc_baseline: Option<ProcBaseline>,
}

/// Stateful per-app metrics collector with short TTL caching and CPU delta baselines.
#[derive(Default)]
pub struct MetricsCollector {
    state: Mutex<HashMap<String, CachedAppMetrics>>,
}

impl MetricsCollector {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn invalidate(&self, app_id: &str) {
        self.state.lock().unwrap().remove(app_id);
    }

    pub async fn sample(&self, target: MetricsTarget) -> AppMetrics {
        if target.runtime == AppRuntime::Static {
            self.invalidate(&target.app_id);
            return AppMetrics::unavailable(
                target.app_id,
                true,
                target.runtime.as_str(),
                MetricsSource::None,
                None,
                "static_app",
            );
        }
        if !target.running {
            self.invalidate(&target.app_id);
            return AppMetrics::unavailable(
                target.app_id,
                false,
                target.runtime.as_str(),
                MetricsSource::None,
                Some(0),
                "stopped",
            );
        }

        let prev = {
            let guard = self.state.lock().unwrap();
            guard.get(&target.app_id).cloned()
        };

        let same_instance = prev
            .as_ref()
            .is_some_and(|c| c.instance_id == target.instance_id && target.instance_id.is_some());

        if same_instance {
            if let Some(cached) = &prev {
                let ttl = if cached.metrics.cpu_percent.is_some() {
                    Duration::from_millis(DEFAULT_METRICS_CACHE_TTL_MS)
                } else {
                    Duration::from_millis(WARMUP_CACHE_TTL_MS)
                };
                if cached.sampled_at.elapsed() < ttl {
                    return cached.metrics.clone();
                }
            }
        }

        #[cfg(target_os = "linux")]
        let prev_baseline = if same_instance {
            prev.and_then(|c| c.proc_baseline)
        } else {
            None
        };

        #[cfg(target_os = "linux")]
        let (metrics, next_baseline) = match target.runtime {
            AppRuntime::Process => sample_process(&target, prev_baseline).await,
            AppRuntime::Docker | AppRuntime::Podman | AppRuntime::Compose => {
                (container::sample_container(&target).await, None)
            }
            AppRuntime::Static => unreachable!(),
        };

        #[cfg(not(target_os = "linux"))]
        let metrics = match target.runtime {
            AppRuntime::Process => sample_process(&target).await,
            AppRuntime::Docker | AppRuntime::Podman | AppRuntime::Compose => {
                container::sample_container(&target).await
            }
            AppRuntime::Static => unreachable!(),
        };

        let entry = CachedAppMetrics {
            instance_id: target.instance_id,
            sampled_at: Instant::now(),
            metrics: metrics.clone(),
            #[cfg(target_os = "linux")]
            proc_baseline: next_baseline,
        };
        self.state.lock().unwrap().insert(target.app_id, entry);
        metrics
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(target_os = "linux")]
async fn sample_process(
    target: &MetricsTarget,
    prev_baseline: Option<ProcBaseline>,
) -> (AppMetrics, Option<ProcBaseline>) {
    let Some(root_pid) = target.root_pid else {
        return (
            AppMetrics::unavailable(
                &target.app_id,
                true,
                target.runtime.as_str(),
                MetricsSource::Procfs,
                None,
                "pid_unavailable",
            ),
            None,
        );
    };
    let app_id = target.app_id.clone();
    let runtime = target.runtime.as_str().to_owned();
    tokio::task::spawn_blocking(move || {
        linux::sample_process_tree(&app_id, &runtime, root_pid, prev_baseline)
    })
    .await
    .unwrap_or_else(|_| {
        (
            AppMetrics::unavailable(
                &target.app_id,
                true,
                target.runtime.as_str(),
                MetricsSource::Procfs,
                None,
                "collector_failed",
            ),
            None,
        )
    })
}

#[cfg(not(target_os = "linux"))]
async fn sample_process(target: &MetricsTarget) -> AppMetrics {
    AppMetrics::unavailable(
        &target.app_id,
        true,
        target.runtime.as_str(),
        MetricsSource::None,
        None,
        "unsupported_os",
    )
}

pub(crate) fn round_one_decimal(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

pub(crate) fn default_interval_ms() -> u64 {
    DEFAULT_METRICS_INTERVAL_MS
}
