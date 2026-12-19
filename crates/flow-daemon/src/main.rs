#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use flow_contracts::RunTriggerRequest;
use flow_daemon::{
    DaemonConfig, emergency_stop::request_stop, start_daemon, storage_compat::default_data_dir,
    triggers_routes::request_trigger_run,
};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Debug, Parser)]
#[command(
    name = "flow-daemon",
    version,
    about = "Host-native orchestration daemon for Prometheon flows (HTTP/WS + SQLite WAL)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// App data folder (definitions, settings, state.db). Defaults to Prometheon in the OS data
    /// home (Application Support, %APPDATA% or the XDG data home).
    #[arg(long, env = "FLOW_DATA_DIR", global = true)]
    data_dir: Option<PathBuf>,

    /// Local bind host address: loopback only (127.0.0.1, ::1 or localhost); any other is refused.
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    /// Local bind port (pass 0 for an OS-assigned ephemeral port).
    #[arg(long, default_value_t = 3000)]
    port: u16,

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

#[derive(Debug, Subcommand)]
enum Command {
    /// Stop everything the daemon running over --data-dir has going: sessions pause and
    /// triggers are held back.
    Stop,
    /// Fire a trigger now through the daemon running over --data-dir, as a local call.
    TriggerRun {
        /// The trigger's id.
        id: String,
        /// Your key for this call: running it again with the same key starts nothing new.
        #[arg(long)]
        key: Option<String>,
        /// Text for the trigger's `{call}` placeholder.
        #[arg(long)]
        input: Option<String>,
    },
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
    let Some(data_dir) = cli.data_dir.or_else(default_data_dir) else {
        eprintln!(
            "No data folder: pass --data-dir or set FLOW_DATA_DIR (the OS data home is unknown)."
        );
        return ExitCode::FAILURE;
    };
    let request = match cli.command {
        Some(Command::Stop) => Some(request_stop(&data_dir).await),
        Some(Command::TriggerRun { id, key, input }) => {
            let req = RunTriggerRequest {
                idempotency_key: key,
                input,
            };
            Some(request_trigger_run(&data_dir, &id, &req).await)
        }
        None => None,
    };
    if let Some(answer) = request {
        return match answer {
            Ok(report) => {
                println!("{report}");
                ExitCode::SUCCESS
            }
            Err(reason) => {
                eprintln!("{reason}");
                ExitCode::FAILURE
            }
        };
    }
    let config = DaemonConfig {
        data_dir,
        host: cli.host,
        port: cli.port,
        static_dir: cli.static_dir,
        allowed_origins: cli.allowed_origins,
        git_config_global: None,
    };

    let daemon = match start_daemon(config).await {
        Ok(running) => running,
        Err(err) => {
            // One line on stderr: for a lock conflict it names the process holding the folder.
            eprintln!("flow-daemon: {err}");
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
