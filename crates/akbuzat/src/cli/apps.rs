//! `apps` CLI subcommands (`list`, `get`, `start`, `stop`, `logs`, `add`, `remove`, `reload`).

use crate::cli::context::ExecContext;
use akbuzat_core::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};

#[derive(Debug, Args)]
pub struct AddAppArgs {
    /// Unique application identifier (DNS label).
    #[arg(value_name = "ID")]
    pub id: String,

    /// Execution backend: `process`, `docker`, `podman`, `compose`, or `static`.
    #[arg(long = "engine", default_value = "process", value_name = "ENGINE")]
    pub engine: String,

    /// Static site root directory (for `static` runtime; defaults to `--cwd`).
    #[arg(long, value_name = "DIR")]
    pub root: Option<String>,

    /// Enable SPA fallback to `/<index>` (for `static` runtime).
    #[arg(long)]
    pub spa: bool,

    /// Directory index / SPA fallback filename (for `static` runtime, default `index.html`).
    #[arg(long, value_name = "FILE")]
    pub index: Option<String>,

    /// Enable directory listing (`file_server browse`) for `static` runtime.
    #[arg(long)]
    pub browse: bool,

    /// OCI container image (required for `docker` and `podman` runtimes).
    #[arg(long, value_name = "IMAGE")]
    pub image: Option<String>,

    /// Exposed container/service port to map to 127.0.0.1:{port} for HTTP routing.
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,

    /// Volume bind mounts for `docker`/`podman` (repeatable, e.g. `./data:/data`).
    #[arg(short = 'v', long = "volume", value_name = "SPEC")]
    pub volumes: Vec<String>,

    /// Additional port mappings for `docker`/`podman` (repeatable).
    #[arg(short = 'p', long = "publish", value_name = "SPEC")]
    pub ports: Vec<String>,

    /// Container network name (`docker`/`podman`).
    #[arg(long, value_name = "NETWORK")]
    pub network: Option<String>,

    /// Image pull policy (`missing`, `always`, `never`).
    #[arg(long, value_name = "POLICY")]
    pub pull: Option<String>,

    /// Enable host-gateway access to `AKBUZAT_API` from inside the container.
    #[arg(long)]
    pub api_access: bool,

    /// Compose file path (repeatable, for `compose` runtime).
    #[arg(long = "compose-file", value_name = "PATH")]
    pub compose_files: Vec<String>,

    /// Compose project name override.
    #[arg(long, value_name = "PROJECT")]
    pub compose_project: Option<String>,

    /// Target Compose service name.
    #[arg(long, value_name = "SERVICE")]
    pub compose_service: Option<String>,

    /// Pass `--build` to `compose up`.
    #[arg(long)]
    pub compose_build: bool,

    /// Compose engine (`docker` or `podman`).
    #[arg(long, value_name = "ENGINE")]
    pub compose_engine: Option<String>,

    /// Environment variable `KEY=VALUE` (repeatable).
    #[arg(short = 'e', long = "env", value_name = "KEY=VAL")]
    pub env: Vec<String>,

    /// Dependent app ID to start first (repeatable).
    #[arg(long = "depends-on", value_name = "APP_ID")]
    pub depends_on: Vec<String>,

    /// Working directory (defaults to `.`).
    #[arg(long, default_value = ".", value_name = "DIR")]
    pub cwd: String,

    /// Transport mode (`tcp`, `unix`, `none`).
    #[arg(long, value_name = "TRANSPORT")]
    pub transport: Option<String>,

    /// Lifecycle mode (`manual` or `tabs`).
    #[arg(long, default_value = "manual", value_name = "MODE")]
    pub lifetime: String,

    /// Grace period in seconds before auto-stop.
    #[arg(long, default_value_t = 5, value_name = "SECONDS")]
    pub grace_seconds: u32,

    /// Readiness check mode (`http`, `tcp`, `none`).
    #[arg(long, value_name = "CHECK")]
    pub ready_check: Option<String>,

    /// HTTP readiness probe path (default `/healthz`).
    #[arg(long, value_name = "PATH")]
    pub ready_path: Option<String>,

    /// Startup timeout in seconds (default 20).
    #[arg(long, value_name = "SECONDS")]
    pub start_timeout: Option<u64>,

    /// Graceful stop timeout in seconds (default 5).
    #[arg(long, value_name = "SECONDS")]
    pub stop_timeout: Option<u64>,

    /// Custom primary domain.
    #[arg(long, value_name = "DOMAIN")]
    pub domain: Option<String>,

    /// Automatically start this app/container when Akbuzat daemon initializes.
    #[arg(long)]
    pub autostart: bool,

    /// Optional autostart priority for independent apps (lower starts earlier).
    #[arg(long, allow_hyphen_values = true, value_name = "N")]
    pub autostart_order: Option<i32>,

    /// Optional delay in seconds before starting during daemon boot.
    #[arg(long, value_name = "SECONDS")]
    pub autostart_delay: Option<u64>,

    /// Crash supervision restart policy (`no`, `on-failure`, `always`).
    #[arg(long, value_name = "POLICY")]
    pub restart: Option<String>,

    /// Base delay in seconds before auto-restarting after a crash.
    #[arg(long, value_name = "SECONDS")]
    pub restart_delay: Option<u64>,

    /// Maximum consecutive crash restarts before giving up.
    #[arg(long, value_name = "COUNT")]
    pub max_restarts: Option<u32>,

    /// Immediately start the app/container right after registering it.
    #[arg(long)]
    pub start: bool,

    /// Do not persist the change back to `akbuzat.toml`.
    #[arg(long)]
    pub no_persist: bool,

    /// Command arguments (`argv` for process runtime, or container `command` for docker/podman).
    #[arg(last = true, value_name = "ARG")]
    pub command: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum AppsCommand {
    /// List registered application IDs visible to the caller.
    List,

    /// Inspect the state, runtime configuration, and active leases of an application.
    Get {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Start the app and open its current URL in a window or the default browser.
    Open {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,

        /// Relative path inside the application (must start with `/`, defaults to `/`).
        #[arg(long, value_name = "PATH")]
        path: Option<String>,

        /// Force opening in a regular system browser tab (`mode = "tab"`).
        #[arg(long, conflicts_with = "mode")]
        browser: bool,

        /// Window mode override (`app` or `tab`).
        #[arg(long, value_name = "MODE")]
        mode: Option<String>,

        /// Browser family preference (`auto`, `system`, `chromium`, `chrome`, `brave`, `edge`, `vivaldi`).
        #[arg(long = "window-browser", value_name = "NAME")]
        window_browser: Option<String>,

        /// Window width in pixels (must be paired with `--height`).
        #[arg(long, value_name = "PX")]
        width: Option<u32>,

        /// Window height in pixels (must be paired with `--width`).
        #[arg(long, value_name = "PX")]
        height: Option<u32>,

        /// Browser profile name (`isolated` or a Chromium profile directory name).
        #[arg(long, value_name = "PROFILE")]
        profile: Option<String>,
    },

    /// Start an application (and its `depends_on` dependencies) if not already running.
    Start {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Stop a running application.
    Stop {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Show recent logs of an application or container, optionally following live output.
    Logs {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,

        /// Number of trailing log lines to fetch.
        #[arg(short = 'n', long, default_value_t = 100, value_name = "LINES")]
        lines: usize,

        /// Follow live log lines over WebSocket (`apps.logs.<id>`).
        #[arg(short = 'f', long)]
        follow: bool,
    },

    /// Inspect current CPU, memory, and process-count metrics for a managed application.
    Metrics {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,
    },

    /// Register a new process, Docker, Podman, Compose, or static/SPA application dynamically without restarting the daemon.
    Add(Box<AddAppArgs>),

    /// Stop and remove a registered application dynamically without restarting the daemon.
    Remove {
        /// Application identifier.
        #[arg(value_name = "ID")]
        id: String,

        /// Do not persist the removal to `akbuzat.toml`.
        #[arg(long)]
        no_persist: bool,
    },

    /// Hot-reload `akbuzat.toml` and Caddy routes without restarting the daemon.
    Reload,
}

fn parse_env_pairs(pairs: &[String]) -> Result<Map<String, Value>> {
    let mut map = Map::new();
    for item in pairs {
        let Some((k, v)) = item.split_once('=') else {
            return Err(format!("invalid --env entry '{item}': expected KEY=VALUE").into());
        };
        if k.trim().is_empty() {
            return Err(format!("invalid --env entry '{item}': empty key").into());
        }
        map.insert(k.to_owned(), json!(v));
    }
    Ok(map)
}

pub(crate) async fn run(command: AppsCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        AppsCommand::List => ctx.call("apps.list", json!({})).await,
        AppsCommand::Get { id } => ctx.call("apps.get", json!({ "id": id })).await,
        AppsCommand::Open {
            id,
            path,
            browser,
            mode,
            window_browser,
            width,
            height,
            profile,
        } => {
            let mut params = Map::new();
            params.insert("id".into(), json!(id));
            if let Some(path) = path {
                params.insert("path".into(), json!(path));
            }
            if browser {
                params.insert("mode".into(), json!("tab"));
            } else if let Some(mode) = mode {
                params.insert("mode".into(), json!(mode));
            }
            if let Some(window_browser) = window_browser {
                params.insert("browser".into(), json!(window_browser));
            }
            if let Some(width) = width {
                params.insert("width".into(), json!(width));
            }
            if let Some(height) = height {
                params.insert("height".into(), json!(height));
            }
            if let Some(profile) = profile {
                params.insert("profile".into(), json!(profile));
            }
            ctx.call("apps.open", Value::Object(params)).await
        }
        AppsCommand::Start { id } => ctx.call("apps.start", json!({ "id": id })).await,
        AppsCommand::Stop { id } => ctx.call("apps.stop", json!({ "id": id })).await,
        AppsCommand::Metrics { id } => ctx.call("apps.metrics", json!({ "id": id })).await,
        AppsCommand::Logs { id, lines, follow } => {
            ctx.call("apps.logs", json!({ "id": id, "tail": lines }))
                .await?;
            if follow {
                ctx.call(
                    "events.subscribe",
                    json!({ "topic": format!("apps.logs.{id}") }),
                )
                .await?;
            }
            Ok(())
        }
        AppsCommand::Add(args) => {
            let AddAppArgs {
                id,
                engine: runtime,
                root,
                spa,
                index,
                browse,
                image,
                port,
                volumes,
                ports,
                network,
                pull,
                api_access,
                compose_files,
                compose_project,
                compose_service,
                compose_build,
                compose_engine,
                env,
                depends_on,
                cwd,
                transport,
                lifetime,
                grace_seconds,
                ready_check,
                ready_path,
                start_timeout,
                stop_timeout,
                domain,
                autostart,
                autostart_order,
                autostart_delay,
                restart,
                restart_delay,
                max_restarts,
                start,
                no_persist,
                command,
            } = *args;
            let mut cfg = Map::new();
            cfg.insert("id".into(), json!(id));
            cfg.insert("runtime".into(), json!(runtime));
            cfg.insert("cwd".into(), json!(cwd));
            cfg.insert("lifetime".into(), json!(lifetime));
            cfg.insert("grace_seconds".into(), json!(grace_seconds));
            if autostart {
                cfg.insert("autostart".into(), json!(true));
            }
            if let Some(o) = autostart_order {
                cfg.insert("autostart_order".into(), json!(o));
            }
            if let Some(d) = autostart_delay {
                cfg.insert("autostart_delay_seconds".into(), json!(d));
            }
            if let Some(r) = restart {
                cfg.insert("restart".into(), json!(r));
            }
            if let Some(rd) = restart_delay {
                cfg.insert("restart_delay_seconds".into(), json!(rd));
            }
            if let Some(m) = max_restarts {
                cfg.insert("max_restarts".into(), json!(m));
            }
            if let Some(t) = transport {
                cfg.insert("transport".into(), json!(t));
            }
            if let Some(rc) = ready_check {
                cfg.insert("ready_check".into(), json!(rc));
            }
            if let Some(rp) = ready_path {
                cfg.insert("ready_path".into(), json!(rp));
            }
            if let Some(st) = start_timeout {
                cfg.insert("start_timeout_seconds".into(), json!(st));
            }
            if let Some(st) = stop_timeout {
                cfg.insert("stop_timeout_seconds".into(), json!(st));
            }
            if let Some(d) = domain {
                cfg.insert("domain".into(), json!(d));
            }
            if !depends_on.is_empty() {
                cfg.insert("depends_on".into(), json!(depends_on));
            }
            let env_map = parse_env_pairs(&env)?;
            if !env_map.is_empty() {
                cfg.insert("env".into(), Value::Object(env_map));
            }

            match runtime.as_str() {
                "docker" | "podman" => {
                    let img = image.ok_or("--image is required for docker/podman runtime")?;
                    let mut container = Map::new();
                    container.insert("image".into(), json!(img));
                    if let Some(p) = port {
                        container.insert("port".into(), json!(p));
                    }
                    if !command.is_empty() {
                        container.insert("command".into(), json!(command));
                    }
                    if !volumes.is_empty() {
                        container.insert("volumes".into(), json!(volumes));
                    }
                    if !ports.is_empty() {
                        container.insert("ports".into(), json!(ports));
                    }
                    if let Some(net) = network {
                        container.insert("network".into(), json!(net));
                    }
                    if let Some(p) = pull {
                        container.insert("pull".into(), json!(p));
                    }
                    if api_access {
                        container.insert("api_access".into(), json!(true));
                    }
                    cfg.insert("container".into(), Value::Object(container));
                }
                "compose" => {
                    let mut compose = Map::new();
                    if !compose_files.is_empty() {
                        compose.insert("files".into(), json!(compose_files));
                    }
                    if let Some(p) = compose_project {
                        compose.insert("project".into(), json!(p));
                    }
                    if let Some(s) = compose_service {
                        compose.insert("service".into(), json!(s));
                    }
                    if let Some(p) = port {
                        compose.insert("port".into(), json!(p));
                    }
                    if compose_build {
                        compose.insert("build".into(), json!(true));
                    }
                    if let Some(e) = compose_engine {
                        compose.insert("engine".into(), json!(e));
                    }
                    if api_access {
                        compose.insert("api_access".into(), json!(true));
                    }
                    cfg.insert("compose".into(), Value::Object(compose));
                }
                "static" => {
                    let mut static_site = Map::new();
                    if let Some(r) = root {
                        static_site.insert("root".into(), json!(r));
                    }
                    if spa {
                        static_site.insert("spa".into(), json!(true));
                    }
                    if let Some(idx) = index {
                        static_site.insert("index".into(), json!(idx));
                    }
                    if browse {
                        static_site.insert("browse".into(), json!(true));
                    }
                    if !static_site.is_empty() {
                        cfg.insert("static".into(), Value::Object(static_site));
                    }
                }
                _ => {
                    cfg.insert("argv".into(), json!(command));
                }
            }

            ctx.call(
                "apps.add",
                json!({
                    "config": Value::Object(cfg),
                    "persist": !no_persist,
                }),
            )
            .await?;
            if start {
                ctx.call("apps.start", json!({ "id": id })).await?;
            }
            Ok(())
        }
        AppsCommand::Remove { id, no_persist } => {
            ctx.call(
                "apps.remove",
                json!({
                    "id": id,
                    "persist": !no_persist,
                }),
            )
            .await
        }
        AppsCommand::Reload => ctx.call("config.reload", json!({})).await,
    }
}

#[cfg(test)]
mod tests {
    use crate::cli::{apps::AppsCommand, Cli, Command, RpcCommand};
    use clap::Parser;

    #[test]
    fn parses_container_add_logs_remove_and_reload() {
        let cli = Cli::try_parse_from([
            "akbuzat",
            "apps",
            "add",
            "grafana",
            "--engine",
            "docker",
            "--image",
            "grafana/grafana:latest",
            "--port",
            "3000",
            "--ready-path",
            "/api/health",
            "--start-timeout",
            "60",
            "--stop-timeout",
            "15",
            "-e",
            "GF_AUTH_ANONYMOUS_ENABLED=true",
            "-v",
            "./grafana:/var/lib/grafana",
            "--depends-on",
            "postgres",
            "--autostart",
            "--restart",
            "on-failure",
            "--start",
            "--api-access",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Apps {
                command: AppsCommand::Add(ref args)
            }) if args.id == "grafana"
                && args.engine == "docker"
                && args.image.as_deref() == Some("grafana/grafana:latest")
                && args.port == Some(3000)
                && args.autostart
                && args.restart.as_deref() == Some("on-failure")
                && args.start
                && args.api_access
        ));

        let cli =
            Cli::try_parse_from(["akbuzat", "apps", "logs", "grafana", "-n", "50", "-f"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Apps {
                command: AppsCommand::Logs {
                    ref id,
                    lines: 50,
                    follow: true,
                }
            }) if id == "grafana"
        ));

        let cli = Cli::try_parse_from(["akbuzat", "apps", "remove", "grafana"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Apps {
                command: AppsCommand::Remove {
                    ref id,
                    no_persist: false,
                }
            }) if id == "grafana"
        ));

        let cli = Cli::try_parse_from(["akbuzat", "apps", "reload"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Apps {
                command: AppsCommand::Reload,
            })
        ));

        let cli = Cli::try_parse_from([
            "akbuzat", "apps", "add", "myspa", "--engine", "static", "--root", "./dist", "--spa",
            "--index", "app.html", "--browse",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::RpcMethod(RpcCommand::Apps {
                command: AppsCommand::Add(ref args)
            }) if args.id == "myspa"
                && args.engine == "static"
                && args.root.as_deref() == Some("./dist")
                && args.spa
                && args.index.as_deref() == Some("app.html")
                && args.browse
        ));
    }
}
