//! Standalone binary for the Akbuzat daemon and native messaging host.

use akbuzat_core::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Standalone Akbuzat daemon supervisor and Chromium Native Messaging host.
#[derive(Debug, Parser)]
#[command(
    name = "akbuzat-daemon",
    version,
    about,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Runtime directory (shorthand for `serve <DIRECTORY>`).
    #[arg(required = true, value_name = "DIRECTORY")]
    directory: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the Akbuzat daemon in a runtime directory.
    Serve {
        /// Runtime directory for daemon state, sockets, and certificates.
        #[arg(value_name = "DIRECTORY")]
        directory: PathBuf,
    },

    /// Run the Chromium Native Messaging host bridge.
    Native {
        /// Runtime directory of the running daemon.
        #[arg(value_name = "DIRECTORY")]
        directory: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Native { directory }) => {
            let dir = directory.canonicalize()?;
            akbuzat_daemon::run_native_host(&dir)
        }
        Some(Command::Serve { directory }) => akbuzat_daemon::serve(&directory).await,
        None => {
            let directory = cli.directory.ok_or("missing runtime directory")?;
            akbuzat_daemon::serve(&directory).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn verify_daemon_cli() {
        Cli::command().debug_assert();
        let shorthand = Cli::try_parse_from(["akbuzat-daemon", "/tmp/ak"]).unwrap();
        assert!(shorthand.command.is_none());
        assert_eq!(shorthand.directory, Some(PathBuf::from("/tmp/ak")));

        let serve = Cli::try_parse_from(["akbuzat-daemon", "serve", "/tmp/ak"]).unwrap();
        assert!(matches!(
            serve.command,
            Some(Command::Serve { ref directory }) if directory == &PathBuf::from("/tmp/ak")
        ));

        let native = Cli::try_parse_from(["akbuzat-daemon", "native", "/tmp/ak"]).unwrap();
        assert!(matches!(
            native.command,
            Some(Command::Native { ref directory }) if directory == &PathBuf::from("/tmp/ak")
        ));
    }
}
