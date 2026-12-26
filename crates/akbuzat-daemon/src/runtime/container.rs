//! Docker, Podman, and Compose container runtime orchestration and orphan reconciliation.

use crate::{
    config::{AppConfig, AppRuntime, ComposeConfig, ContainerConfig, PullPolicy},
    runtime::endpoint::Endpoint,
};
use akbuzat_core::{domain::AppDomains, Result};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, time::timeout};

pub const LABEL_MANAGED: &str = "akbuzat.managed";
pub const LABEL_APP: &str = "akbuzat.app";
pub const LABEL_RUNTIME: &str = "akbuzat.runtime";

/// Deterministic short tag identifying a specific Akbuzat runtime directory.
pub fn runtime_tag(dir: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    dir.to_string_lossy().hash(&mut hasher);
    format!("{:08x}", (hasher.finish() & 0xffff_ffff) as u32)
}

/// Deterministic container name scoped to this runtime directory and app ID.
pub fn container_name(runtime_tag: &str, app_id: &str) -> String {
    let clean: String = app_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("akbuzat-{runtime_tag}-{clean}")
}

/// Deterministic compose project name scoped to this runtime directory and app ID.
pub fn compose_project(runtime_tag: &str, app_id: &str, compose: &ComposeConfig) -> String {
    if let Some(project) = &compose.project {
        if !project.trim().is_empty() {
            return project.clone();
        }
    }
    let clean: String = app_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("akbuzat-{runtime_tag}-{clean}")
}

/// Returns the host-reachable API URL for containers (`host.docker.internal` or `host.containers.internal`).
pub fn container_api_url(runtime: AppRuntime, engine: Option<&str>, bridge_port: u16) -> String {
    let host = match runtime {
        AppRuntime::Podman => "host.containers.internal",
        AppRuntime::Compose if engine == Some("podman") => "host.containers.internal",
        _ => "host.docker.internal",
    };
    format!("http://{host}:{bridge_port}/api/v1/rpc")
}

/// Builds the OCI (`docker` or `podman`) foreground `run` command for a managed container app.
#[allow(clippy::too_many_arguments)]
pub fn build_oci_run_command(
    app: &AppConfig,
    container: &ContainerConfig,
    endpoint: &Endpoint,
    domains: Option<&AppDomains>,
    runtime_tag: &str,
    credential: &str,
    service_token: &str,
    bridge_port: Option<u16>,
) -> Result<(Command, String)> {
    let engine = match app.runtime {
        AppRuntime::Docker => "docker",
        AppRuntime::Podman => "podman",
        _ => return Err("not an OCI container runtime".into()),
    };
    let name = container_name(runtime_tag, &app.id);
    let mut cmd = Command::new(engine);
    cmd.args([
        "run",
        "--rm",
        "--init",
        "--name",
        &name,
        "--label",
        &format!("{LABEL_MANAGED}=true"),
        "--label",
        &format!("{LABEL_APP}={}", app.id),
        "--label",
        &format!("{LABEL_RUNTIME}={runtime_tag}"),
    ]);

    match container.pull {
        PullPolicy::Missing => {
            cmd.args(["--pull", "missing"]);
        }
        PullPolicy::Always => {
            cmd.args(["--pull", "always"]);
        }
        PullPolicy::Never => {
            cmd.args(["--pull", "never"]);
        }
    }

    if let (Some(host_port), Some(container_port)) = (endpoint.tcp_port(), container.port) {
        cmd.args(["-p", &format!("127.0.0.1:{host_port}:{container_port}")]);
    }
    for mapping in &container.ports {
        cmd.args(["-p", &endpoint.expand(mapping)]);
    }
    for volume in &container.volumes {
        cmd.args(["-v", volume]);
    }
    if let Some(network) = &container.network {
        cmd.args(["--network", network]);
    }
    if container.api_access {
        if app.runtime == AppRuntime::Docker {
            cmd.args(["--add-host", "host.docker.internal:host-gateway"]);
        }
        if let Some(port) = bridge_port {
            let api_url = container_api_url(app.runtime, None, port);
            cmd.args(["-e", &format!("AKBUZAT_API={api_url}")]);
        }
    }

    // Standard Akbuzat environment variables
    cmd.args(["-e", &format!("AKBUZAT_APP_ID={}", app.id)]);
    cmd.args(["-e", &format!("AKBUZAT_INSTANCE_ID={}", app.id)]);
    cmd.args(["-e", &format!("AKBUZAT_TOKEN={credential}")]);
    cmd.args(["-e", &format!("AKBUZAT_SERVICE_TOKEN={service_token}")]);
    if let Some(d) = domains {
        cmd.args([
            "-e",
            &format!("AKBUZAT_APP_DOMAINS={}", d.pattern_strings().join(",")),
        ]);
        if let Some(url) = d.primary_url("/") {
            cmd.args([
                "-e",
                &format!("AKBUZAT_APP_URL={}", url.trim_end_matches('/')),
            ]);
        }
    }
    for (k, v) in &app.env {
        cmd.args(["-e", &format!("{k}={}", endpoint.expand(v))]);
    }
    for arg in &container.extra_args {
        cmd.arg(endpoint.expand(arg));
    }
    cmd.arg(&container.image);
    for arg in &container.command {
        cmd.arg(endpoint.expand(arg));
    }

    cmd.current_dir(&app.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok((cmd, name))
}

/// Builds the `docker compose` / `podman compose` foreground `up` command.
#[allow(clippy::too_many_arguments)]
pub fn build_compose_up_command(
    app: &AppConfig,
    compose: &ComposeConfig,
    endpoint: &Endpoint,
    domains: Option<&AppDomains>,
    runtime_tag: &str,
    credential: &str,
    service_token: &str,
    bridge_port: Option<u16>,
) -> Result<(Command, String)> {
    let engine = compose.engine.as_deref().unwrap_or("docker");
    let project = compose_project(runtime_tag, &app.id, compose);
    let mut cmd = Command::new(engine);
    cmd.args(["compose", "-p", &project]);
    for file in &compose.files {
        cmd.arg("-f").arg(file);
    }
    for profile in &compose.profiles {
        cmd.args(["--profile", profile]);
    }
    cmd.args(["up", "--remove-orphans", "--no-color"]);
    if compose.build {
        cmd.arg("--build");
    }
    if let Some(service) = &compose.service {
        cmd.arg(service);
    }

    if let Some(host_port) = endpoint.tcp_port() {
        cmd.env("AKBUZAT_PORT", host_port.to_string());
    }
    if compose.api_access {
        if let Some(port) = bridge_port {
            cmd.env(
                "AKBUZAT_API",
                container_api_url(AppRuntime::Compose, Some(engine), port),
            );
        }
    }
    cmd.env("AKBUZAT_APP_ID", &app.id)
        .env("AKBUZAT_INSTANCE_ID", &app.id)
        .env("AKBUZAT_TOKEN", credential)
        .env("AKBUZAT_SERVICE_TOKEN", service_token)
        .env_remove("AKBUZAT_RUNTIME");
    if let Some(d) = domains {
        cmd.env("AKBUZAT_APP_DOMAINS", d.pattern_strings().join(","));
        if let Some(url) = d.primary_url("/") {
            cmd.env("AKBUZAT_APP_URL", url.trim_end_matches('/'));
        }
    }
    for (k, v) in &app.env {
        cmd.env(k, endpoint.expand(v));
    }

    cmd.current_dir(&app.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok((cmd, project))
}

/// Removes any stale container with the exact same name before starting a new one.
pub async fn remove_stale_oci_container(runtime: AppRuntime, name: &str) {
    let engine = match runtime {
        AppRuntime::Docker => "docker",
        AppRuntime::Podman => "podman",
        _ => return,
    };
    let _ = timeout(
        Duration::from_secs(5),
        Command::new(engine)
            .args(["rm", "-f", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;
}

/// Gracefully stops and removes a managed OCI container, preventing orphans if the CLI exits early.
pub async fn stop_oci_container(runtime: AppRuntime, name: &str, stop_timeout_seconds: u64) {
    let engine = match runtime {
        AppRuntime::Docker => "docker",
        AppRuntime::Podman => "podman",
        _ => return,
    };
    let wait_budget = Duration::from_secs(stop_timeout_seconds.saturating_add(5));
    let _ = timeout(
        wait_budget,
        Command::new(engine)
            .args(["stop", "-t", &stop_timeout_seconds.to_string(), name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;
    remove_stale_oci_container(runtime, name).await;
}

/// Gracefully tears down a managed Compose stack (`docker compose down --timeout <N>`).
pub async fn stop_compose_stack(
    app: &AppConfig,
    compose: &ComposeConfig,
    project: &str,
    stop_timeout_seconds: u64,
) {
    let engine = compose.engine.as_deref().unwrap_or("docker");
    let mut cmd = Command::new(engine);
    cmd.args(["compose", "-p", project]);
    for file in &compose.files {
        cmd.arg("-f").arg(file);
    }
    for profile in &compose.profiles {
        cmd.args(["--profile", profile]);
    }
    cmd.args(["down", "--timeout", &stop_timeout_seconds.to_string()]);
    cmd.current_dir(&app.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let wait_budget = Duration::from_secs(stop_timeout_seconds.saturating_add(10));
    let _ = timeout(wait_budget, cmd.status()).await;
}

/// Best-effort reconciliation on daemon startup/shutdown: stops and removes any leftover
/// OCI containers labeled for this `runtime_tag`.
pub async fn reconcile_orphans(runtime_tag: &str) {
    for engine in ["docker", "podman"] {
        let output = timeout(
            Duration::from_secs(5),
            Command::new(engine)
                .args([
                    "ps",
                    "-aq",
                    "--filter",
                    &format!("label={LABEL_MANAGED}=true"),
                    "--filter",
                    &format!("label={LABEL_RUNTIME}={runtime_tag}"),
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output(),
        )
        .await;
        let Ok(Ok(out)) = output else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let ids: Vec<&str> = std::str::from_utf8(&out.stdout)
            .unwrap_or("")
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if ids.is_empty() {
            continue;
        }
        eprintln!(
            "reconciling {} orphaned {engine} container(s) for runtime {runtime_tag}",
            ids.len()
        );
        let mut rm = Command::new(engine);
        rm.args(["rm", "-f"]).args(&ids);
        rm.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = timeout(Duration::from_secs(10), rm.status()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, Lifetime, Transport};
    use std::path::PathBuf;

    fn sample_docker_app() -> AppConfig {
        toml::from_str(
            r#"
            id = "redis-web"
            runtime = "docker"
            lifetime = "manual"
            grace_seconds = 5
            ready_check = "tcp"
            start_timeout_seconds = 60
            stop_timeout_seconds = 15

            [env]
            FOO = "bar"

            [container]
            image = "nginx:alpine"
            port = 80
            volumes = ["./data:/data"]
            api_access = true
            "#,
        )
        .unwrap()
    }

    #[test]
    fn builds_docker_run_command_with_labels_ports_and_api_access() {
        let app = sample_docker_app();
        let container = app.container.as_ref().unwrap();
        let endpoint = Endpoint::new_for_app(&app, Path::new("/tmp"), 0).unwrap();
        let host_port = endpoint.tcp_port().unwrap();
        let tag = runtime_tag(Path::new("/tmp/ak-test"));
        let (cmd, name) = build_oci_run_command(
            &app,
            container,
            &endpoint,
            None,
            &tag,
            "tok",
            "svctok",
            Some(41234),
        )
        .unwrap();
        assert!(name.starts_with(&format!("akbuzat-{tag}-redis-web")));
        let std_cmd = cmd.as_std();
        assert_eq!(std_cmd.get_program(), "docker");
        let args: Vec<String> = std_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--rm".to_owned()));
        assert!(args.contains(&"--init".to_owned()));
        assert!(args.contains(&format!("{LABEL_MANAGED}=true")));
        assert!(args.contains(&format!("127.0.0.1:{host_port}:80")));
        assert!(args.contains(&"host.docker.internal:host-gateway".to_owned()));
        assert!(
            args.contains(&"AKBUZAT_API=http://host.docker.internal:41234/api/v1/rpc".to_owned())
        );
        assert!(args.contains(&"FOO=bar".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("nginx:alpine"));
    }

    #[test]
    fn builds_compose_command_with_project_and_port() {
        let app: AppConfig = toml::from_str(
            r#"
            id = "stack"
            runtime = "compose"
            lifetime = "manual"
            grace_seconds = 5

            [compose]
            files = ["docker-compose.yml"]
            service = "web"
            port = 8080
            build = true
            api_access = true
            "#,
        )
        .unwrap();
        assert_eq!(app.resolved_transport(), Transport::Tcp);
        let compose = app.compose.as_ref().unwrap();
        let endpoint = Endpoint::new_for_app(&app, Path::new("/tmp"), 0).unwrap();
        let (cmd, project) = build_compose_up_command(
            &app,
            compose,
            &endpoint,
            None,
            "deadbeef",
            "tok",
            "svctok",
            Some(45555),
        )
        .unwrap();
        assert_eq!(project, "akbuzat-deadbeef-stack");
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"compose".to_owned()));
        assert!(args.contains(&"--build".to_owned()));
        assert!(args.contains(&"web".to_owned()));
        assert_eq!(app.cwd, PathBuf::from("."));
        assert_eq!(app.lifetime, Lifetime::Manual);
    }
}
