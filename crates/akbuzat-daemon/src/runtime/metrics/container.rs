//! Container runtime (`docker`, `podman`, `compose`) metrics collector.

use super::{default_interval_ms, now_ms, round_one_decimal, MetricsTarget};
use crate::config::AppRuntime;
use akbuzat_core::metrics::{AppMetrics, MetricsSource};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, time::timeout};

const STATS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default, PartialEq)]
struct ParsedStats {
    cpu_percent: Option<f64>,
    memory_bytes: Option<u64>,
    process_count: Option<u32>,
}

pub(crate) async fn sample_container(target: &MetricsTarget) -> AppMetrics {
    let (engine, source) = match target.runtime {
        AppRuntime::Docker => ("docker", MetricsSource::Docker),
        AppRuntime::Podman => ("podman", MetricsSource::Podman),
        AppRuntime::Compose => match target.compose_engine.as_deref() {
            Some("podman") => ("podman", MetricsSource::Podman),
            _ => ("docker", MetricsSource::Docker),
        },
        _ => {
            return AppMetrics::unavailable(
                &target.app_id,
                target.running,
                target.runtime.as_str(),
                MetricsSource::None,
                None,
                "unsupported_runtime",
            )
        }
    };

    let container_ids = match target.runtime {
        AppRuntime::Docker | AppRuntime::Podman => match &target.container_name {
            Some(name) if !name.is_empty() => vec![name.clone()],
            _ => {
                return AppMetrics::unavailable(
                    &target.app_id,
                    true,
                    target.runtime.as_str(),
                    source,
                    None,
                    "container_not_found",
                );
            }
        },
        AppRuntime::Compose => {
            let Some(project) = target.compose_project.as_deref() else {
                return AppMetrics::unavailable(
                    &target.app_id,
                    true,
                    target.runtime.as_str(),
                    source,
                    None,
                    "container_not_found",
                );
            };
            match list_compose_containers(
                engine,
                project,
                &target.compose_files,
                &target.compose_profiles,
                &target.cwd,
            )
            .await
            {
                Some(ids) if !ids.is_empty() => ids,
                Some(_) => {
                    return AppMetrics::unavailable(
                        &target.app_id,
                        true,
                        target.runtime.as_str(),
                        source,
                        Some(0),
                        "container_not_found",
                    );
                }
                None => {
                    return AppMetrics::unavailable(
                        &target.app_id,
                        true,
                        target.runtime.as_str(),
                        source,
                        None,
                        "runtime_unavailable",
                    );
                }
            }
        }
        _ => unreachable!(),
    };

    let mut cmd = Command::new(engine);
    cmd.args(["stats", "--no-stream", "--format", "json"])
        .args(&container_ids)
        .stdin(Stdio::null())
        .stderr(Stdio::null());

    let Ok(Ok(out)) = timeout(STATS_TIMEOUT, cmd.output()).await else {
        return AppMetrics::unavailable(
            &target.app_id,
            true,
            target.runtime.as_str(),
            source,
            None,
            "runtime_unavailable",
        );
    };
    if !out.status.success() {
        return AppMetrics::unavailable(
            &target.app_id,
            true,
            target.runtime.as_str(),
            source,
            None,
            "runtime_unavailable",
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(parsed) = parse_stats_json(&stdout) else {
        return AppMetrics::unavailable(
            &target.app_id,
            true,
            target.runtime.as_str(),
            source,
            None,
            "runtime_unavailable",
        );
    };

    AppMetrics {
        id: target.app_id.clone(),
        running: true,
        runtime: target.runtime.as_str().to_owned(),
        available: true,
        source,
        sampled_at_ms: Some(now_ms()),
        interval_ms: default_interval_ms(),
        cpu_percent: parsed.cpu_percent.map(round_one_decimal),
        memory_bytes: parsed.memory_bytes,
        process_count: parsed.process_count,
        reason: None,
    }
}

fn build_compose_ps_command(
    engine: &str,
    project: &str,
    files: &[PathBuf],
    profiles: &[String],
    cwd: &Path,
) -> Command {
    let mut cmd = Command::new(engine);
    cmd.args(["compose", "-p", project]);
    for file in files {
        cmd.arg("-f").arg(file);
    }
    for profile in profiles {
        cmd.args(["--profile", profile]);
    }
    cmd.args(["ps", "-q"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

async fn list_compose_containers(
    engine: &str,
    project: &str,
    files: &[PathBuf],
    profiles: &[String],
    cwd: &Path,
) -> Option<Vec<String>> {
    let mut cmd = build_compose_ps_command(engine, project, files, profiles, cwd);
    let out = timeout(STATS_TIMEOUT, cmd.output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    let ids = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    Some(ids)
}

fn parse_stats_json(raw: &str) -> Option<ParsedStats> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let items: Vec<Value> = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed).ok()?
    } else {
        let mut rows = Vec::new();
        for line in trimmed.lines().map(str::trim).filter(|l| !l.is_empty()) {
            rows.push(serde_json::from_str::<Value>(line).ok()?);
        }
        rows
    };
    if items.is_empty() {
        return None;
    }

    let mut cpu_sum = 0.0f64;
    let mut cpu_any = false;
    let mut mem_sum = 0u64;
    let mut mem_any = false;
    let mut pids_sum = 0u32;
    let mut pids_any = false;

    for item in &items {
        if let Some(cpu) = item
            .get("CPUPerc")
            .or_else(|| item.get("cpu_percent"))
            .and_then(parse_percent)
        {
            cpu_sum += cpu;
            cpu_any = true;
        }
        if let Some(mem) = item
            .get("MemUsage")
            .or_else(|| item.get("mem_usage"))
            .and_then(parse_mem_usage)
        {
            mem_sum = mem_sum.saturating_add(mem);
            mem_any = true;
        }
        if let Some(pids) = item
            .get("PIDs")
            .or_else(|| item.get("pids"))
            .and_then(parse_u32_field)
        {
            pids_sum = pids_sum.saturating_add(pids);
            pids_any = true;
        }
    }

    if !cpu_any && !mem_any && !pids_any {
        return None;
    }

    Some(ParsedStats {
        cpu_percent: cpu_any.then_some(cpu_sum),
        memory_bytes: mem_any.then_some(mem_sum),
        process_count: pids_any.then_some(pids_sum),
    })
}

fn parse_percent(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(n.max(0.0));
    }
    let s = v.as_str()?.trim().trim_end_matches('%').trim();
    let n = s.parse::<f64>().ok()?;
    n.is_finite().then_some(n.max(0.0))
}

fn parse_u32_field(v: &Value) -> Option<u32> {
    if let Some(n) = v.as_u64() {
        return u32::try_from(n).ok();
    }
    v.as_str()?.trim().parse::<u32>().ok()
}

fn parse_mem_usage(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    let s = v.as_str()?;
    let used = s.split('/').next()?.trim();
    parse_byte_size(used)
}

pub(crate) fn parse_byte_size(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split_idx = trimmed
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(trimmed.len());
    let num_str = trimmed[..split_idx].trim();
    let unit = trimmed[split_idx..].trim();
    let val = num_str.parse::<f64>().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let mult: f64 = match unit.to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "kb" => 1_000.0,
        "kib" => 1024.0,
        "mb" => 1_000_000.0,
        "mib" => 1024.0 * 1024.0,
        "gb" => 1_000_000_000.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "tb" => 1_000_000_000_000.0,
        "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((val * mult).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_ndjson_and_sums_compose_rows() {
        let raw = r#"
{"Container":"web","CPUPerc":"12.34%","MemUsage":"10MiB / 16GiB","PIDs":"3"}
{"Container":"worker","CPUPerc":"5.16%","MemUsage":"20MiB / 16GiB","PIDs":"2"}
"#;
        let stats = parse_stats_json(raw).expect("valid docker stats");
        assert!((stats.cpu_percent.unwrap() - 17.5).abs() < 1e-6);
        assert_eq!(stats.memory_bytes, Some(30 * 1024 * 1024));
        assert_eq!(stats.process_count, Some(5));
    }

    #[test]
    fn parses_podman_json_array() {
        let raw = r#"[{"cpu_percent":"4.50%","mem_usage":"1.5GB / 16GB","pids":"7"}]"#;
        let stats = parse_stats_json(raw).expect("valid podman stats");
        assert!((stats.cpu_percent.unwrap() - 4.5).abs() < 1e-6);
        assert_eq!(stats.memory_bytes, Some(1_500_000_000));
        assert_eq!(stats.process_count, Some(7));
    }

    #[test]
    fn compose_ps_command_forwards_files_profiles_and_cwd() {
        let cmd = build_compose_ps_command(
            "docker",
            "proj",
            &[PathBuf::from("compose.yml"), PathBuf::from("override.yml")],
            &["dev".into()],
            Path::new("/srv/app"),
        );
        let std_cmd = cmd.as_std();
        assert_eq!(std_cmd.get_program(), "docker");
        assert_eq!(std_cmd.get_current_dir(), Some(Path::new("/srv/app")));
        let args: Vec<_> = std_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "compose",
                "-p",
                "proj",
                "-f",
                "compose.yml",
                "-f",
                "override.yml",
                "--profile",
                "dev",
                "ps",
                "-q",
            ]
        );
    }
}
