//! Unified Akbuzat CLI entrypoint composing the daemon, hub, native host, and operator/remote clients.

mod cli;
mod client;

use akbuzat_core::Result;
use clap::Parser;

#[tokio::main]
async fn main() -> Result<()> {
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg.to_string_lossy().starts_with("chrome-extension://"))
    {
        return akbuzat_daemon::run_native_host(
            std::env::current_exe()?
                .parent()
                .ok_or("missing host directory")?,
        );
    }

    let parsed = cli::Cli::parse();
    cli::execute(parsed).await
}
