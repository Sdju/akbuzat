//! `windows` CLI subcommand (`open`).

use crate::cli::context::ExecContext;
use akbuzat_core::Result;
use clap::Subcommand;
use serde_json::{json, Map, Value};

#[derive(Debug, Subcommand)]
pub enum WindowsCommand {
    /// Open an application window (or fall back to the default browser tab).
    Open {
        /// Target application identifier (required for operator; optional for an app opening itself).
        #[arg(long, value_name = "APP")]
        app: Option<String>,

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
}

pub(crate) async fn run(command: WindowsCommand, ctx: ExecContext<'_>) -> Result<()> {
    match command {
        WindowsCommand::Open {
            app,
            path,
            browser,
            mode,
            window_browser,
            width,
            height,
            profile,
        } => {
            let mut params = Map::new();
            if let Some(app) = app {
                params.insert("app".into(), json!(app));
            }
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
            ctx.call("windows.open", Value::Object(params)).await
        }
    }
}
