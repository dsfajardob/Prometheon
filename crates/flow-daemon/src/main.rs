#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{path::PathBuf, process::ExitCode};

use clap::Parser;
use flow_daemon::{DaemonConfig, start_daemon};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Debug, Parser)]
#[command(
    name = "flow-daemon",
    version,
    about = "Host-native orchestration daemon for Prometheon flows (HTTP/WS + SQLite WAL)"
)]
struct Cli {
    /// Isolated data directory for state.db, CAS blobs, worktrees, and run scratch/logs.
    #[arg(long, env = "FLOW_DATA_DIR", default_value = ".flow-data")]
    data_dir: PathBuf,

    /// Local bind host address.
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    /// Local bind port (pass 0 for an OS-assigned ephemeral port).
    #[arg(long, default_value_t = 3000)]
    port: u16,

    /// Maximum number of concurrent harness executions per run.
    #[arg(long, default_value_t = 4)]
    max_concurrency: usize,

    /// Optional directory containing built frontend static assets (SPA fallback).
    #[arg(long)]
    static_dir: Option<PathBuf>,

    /// Additional allowed browser origins (e.g., configured local dev server `http://127.0.0.1:5173`).
    #[arg(
        long = "allowed-origin",
        env = "FLOW_ALLOWED_ORIGINS",
        value_delimiter = ','
    )]
    allowed_origins: Vec<String>,
}

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("flow_daemon=info,flow_engine=info,flow_git_cas=info,flow_harnesses=info,tower_http=info")
    });

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer())
        .init();

    let cli = Cli::parse();
    let config = DaemonConfig {
        data_dir: cli.data_dir,
        host: cli.host,
        port: cli.port,
        max_concurrency: cli.max_concurrency.max(1),
        static_dir: cli.static_dir,
        allowed_origins: cli.allowed_origins,
    };

    let daemon = match start_daemon(config).await {
        Ok(running) => running,
        Err(err) => {
            tracing::error!(error = %err, "failed to start flow-daemon");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(url = %daemon.origin(), "Prometheon flow-daemon ready");

    match tokio::signal::ctrl_c().await {
        Ok(()) => {
            tracing::info!("received Ctrl-C signal, shutting down flow-daemon");
        }
        Err(err) => {
            tracing::error!(error = %err, "failed to listen for Ctrl-C signal");
        }
    }

    daemon.shutdown().await;
    tracing::info!("flow-daemon shutdown complete");
    ExitCode::SUCCESS
}
