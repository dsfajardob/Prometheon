#![forbid(unsafe_code)]
#![warn(clippy::large_futures)]

use std::{path::PathBuf, process::ExitCode, sync::Arc};

use clap::{Parser, Subcommand};
use flow_contracts::RunTriggerRequest;
use flow_daemon::{
    DaemonConfig, cli, install,
    languages_routes::language_check,
    plugin_check::{CheckFailure, run_plugin_check},
    start_daemon_with_platform,
    triggers_routes::request_trigger_run,
};
use flow_harnesses::{native_platform_services, platform_data_dir};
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
    #[arg(long, default_value = "127.0.0.1", global = true)]
    host: String,

    /// Local bind port (pass 0 for an OS-assigned ephemeral port).
    #[arg(long, default_value_t = cli::DEFAULT_PORT, global = true)]
    port: u16,

    /// Directory of the built UI, served on the same port as /api (unknown paths answer its
    /// index.html). Defaults to `ui/` next to this binary when it is there.
    #[arg(long, global = true)]
    static_dir: Option<PathBuf>,

    /// Do not open the browser when the daemon is ready (`FLOW_DISABLE_OS_OPEN` does the same).
    #[arg(long, global = true)]
    no_open: bool,

    /// Additional allowed browser origins (e.g., configured local dev server `http://127.0.0.1:5173`).
    #[arg(
        long = "allowed-origin",
        env = "FLOW_ALLOWED_ORIGINS",
        value_delimiter = ',',
        global = true
    )]
    allowed_origins: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serve the UI and /api on one port and open the browser (the default command).
    Start,
    /// Check Git, the CLIs and their sign-in, the port and the data folder now.
    Doctor {
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Replace this binary from a release archive already on this computer; never downloads.
    Update {
        /// The downloaded release archive (a .tar.gz holding the binary and `ui/`).
        archive: PathBuf,
    },
    /// Back up a workspace through the daemon running over --data-dir.
    Backup {
        /// The workspace folder.
        workspace: PathBuf,
        /// Where to write the archive (default: the workspace's backups folder).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Shut down the daemon running over --data-dir.
    Stop {
        /// Instead stop everything it has going (sessions pause, agents end, triggers are held
        /// back) and leave it running.
        #[arg(long)]
        agents: bool,
    },
    /// Print where the binary, the static UI and the data folder are.
    Where,
    /// Remove this binary and its UI, asking first; data is kept unless --remove-data.
    Uninstall {
        /// Confirm without asking (needed when no terminal can answer).
        #[arg(long)]
        yes: bool,
        /// Also delete the data folder (definitions, settings, the list of workspaces).
        #[arg(long)]
        remove_data: bool,
    },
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
    /// Plugin authoring tools; they start no daemon.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    /// Theme pack authoring and recovery tools; they start no daemon.
    Theme {
        #[command(subcommand)]
        command: ThemeCommand,
    },
    /// Language pack tools; they start no daemon.
    Language {
        #[command(subcommand)]
        command: LanguageCommand,
    },
}

#[derive(Debug, Subcommand)]
enum ThemeCommand {
    /// Check a theme pack folder or single-file pack offline as install would.
    /// Exits 0 on pass, 1 when refused, 2 on bad usage.
    Check {
        /// The theme pack folder (holding prometheon-theme.json) or single-file pack.
        path: PathBuf,
        /// Also fail on any unknown or ignored entry.
        #[arg(long)]
        strict: bool,
        /// Check against another core's theme-contract.json.
        #[arg(long)]
        contract: Option<PathBuf>,
        /// Also write the compiled stylesheet (theme.css) and runtime (runtime.json) here.
        #[arg(long)]
        emit: Option<PathBuf>,
    },
    /// Package a theme pack folder into a single-file pack (<id>.prometheon-theme-pack.json).
    /// Exits 0 on success, 1 when refused, 2 on bad usage.
    Pack {
        /// The theme pack folder (holding prometheon-theme.json).
        folder: PathBuf,
        /// Where to write the single-file pack (default: <id>.prometheon-theme-pack.json).
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
    },
    /// Reset the saved theme back to the built-in look (`base`) and turn raw CSS off.
    Reset,
}

#[derive(Debug, Subcommand)]
enum LanguageCommand {
    /// Check a language pack offline, as install would, against this core's English. Binds no
    /// port and never reads --data-dir. Exits 1 when refused (or, with --strict, incomplete),
    /// 2 on bad usage.
    Check {
        /// The pack folder (holding prometheon-language.json) or a single-file pack.
        pack: PathBuf,
        /// Also fail on any missing, unknown or mismatched key.
        #[arg(long)]
        strict: bool,
        /// Check against this English catalog instead (the en.json of another core version).
        #[arg(long)]
        english: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum PluginCommand {
    /// Check a plugin folder offline as install would: compatibility and the trust review.
    /// Exits 1 naming the refused field, 2 on bad usage.
    Check {
        /// The plugin folder (holding prometheon-plugin.json).
        folder: PathBuf,
        /// Also start its server in a temporary workspace: initialize, tools/list and each
        /// declared action once, under the host's limits.
        #[arg(long)]
        smoke: bool,
    },
}

/// `plugin check`: binds no port and never reads `--data-dir`. Ctrl-C drops the check, which
/// ends the plugin's process tree and removes the temporary folder, and exits 130.
async fn plugin_check(command: &PluginCommand) -> ExitCode {
    let PluginCommand::Check { folder, smoke } = command;
    let checked = tokio::select! {
        checked = run_plugin_check(folder, *smoke) => checked,
        // Only a real Ctrl-C ends the check; a handler that cannot be installed lets it run on.
        Ok(()) = tokio::signal::ctrl_c() => return ExitCode::from(130),
    };
    match checked {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(CheckFailure::Refused(report)) => {
            eprintln!("{report}");
            ExitCode::from(1)
        }
        Err(CheckFailure::Usage(reason)) => {
            eprintln!("{reason}");
            ExitCode::from(2)
        }
    }
}

fn finish_theme_cli(answer: Result<String, cli::ThemeCliFailure>) -> ExitCode {
    match answer {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(cli::ThemeCliFailure::Refused(report)) => {
            eprintln!("{report}");
            ExitCode::from(1)
        }
        Err(cli::ThemeCliFailure::Usage(reason)) => {
            eprintln!("{reason}");
            ExitCode::from(2)
        }
    }
}

/// Prints a command's answer on stdout, or its reason on stderr and fails.
fn finish(answer: Result<String, String>) -> ExitCode {
    match answer {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(Command::Plugin { command }) = &cli.command {
        return plugin_check(command).await;
    }
    if let Some(Command::Theme { command }) = &cli.command {
        match command {
            ThemeCommand::Check {
                path,
                strict,
                contract,
                emit,
            } => {
                return finish_theme_cli(cli::theme_check(
                    path,
                    *strict,
                    contract.as_deref(),
                    emit.as_deref(),
                ));
            }
            ThemeCommand::Pack { folder, output } => {
                return finish_theme_cli(cli::theme_pack(folder, output.as_deref()));
            }
            ThemeCommand::Reset => {}
        }
    }
    if let Some(Command::Language { command }) = &cli.command {
        let LanguageCommand::Check {
            pack,
            strict,
            english,
        } = command;
        let (report, code) = language_check(pack, *strict, english.as_deref());
        if code == 0 {
            println!("{report}");
        } else {
            eprintln!("{report}");
        }
        return ExitCode::from(code);
    }
    // This computer's services, chosen once: the data folder, the daemon and the browser.
    let platform = native_platform_services();
    let os_data_dir = || platform_data_dir(platform.as_ref(), |name| std::env::var_os(name));
    let Some(data_dir) = cli.data_dir.clone().or_else(os_data_dir) else {
        eprintln!(
            "No data folder: pass --data-dir or set FLOW_DATA_DIR (the OS data home is unknown)."
        );
        return ExitCode::FAILURE;
    };
    let request = match cli.command {
        Some(Command::Update { archive }) => Some(install::update(&archive, &data_dir).await),
        Some(Command::Stop { agents }) => Some(cli::stop(&data_dir, agents).await),
        Some(Command::Backup { workspace, out }) => {
            Some(cli::backup(&data_dir, workspace, out).await)
        }
        Some(Command::Where) => Some(Ok(cli::where_report(&data_dir, cli.static_dir.clone()))),
        Some(Command::Uninstall { yes, remove_data }) => {
            Some(install::uninstall(&data_dir, remove_data, yes))
        }
        Some(Command::Doctor { json }) => {
            let (report, healthy) = cli::doctor(&data_dir, &cli.host, cli.port, json).await;
            println!("{report}");
            return if healthy {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        Some(Command::TriggerRun { id, key, input }) => {
            let req = RunTriggerRequest {
                idempotency_key: key,
                input,
            };
            Some(request_trigger_run(&data_dir, &id, &req).await)
        }
        Some(Command::Theme {
            command: ThemeCommand::Reset,
        }) => Some(cli::theme_reset(&data_dir).await),
        Some(
            Command::Theme { .. }
            | Command::Plugin { .. }
            | Command::Language { .. }
            | Command::Start,
        )
        | None => None,
    };
    if let Some(answer) = request {
        return finish(answer);
    }
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("flow_daemon=info,flow_engine=info,flow_git_cas=info,flow_harnesses=info,tower_http=info")
    });

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer())
        .init();

    let static_dir = cli::resolve_static_dir(cli.static_dir);
    // A `--static-dir` without an `index.html` serves no UI, so no browser opens on it.
    let serves_ui = static_dir
        .as_ref()
        .is_some_and(|dir| dir.join("index.html").is_file());
    let config = DaemonConfig {
        data_dir,
        host: cli.host,
        port: cli.port,
        static_dir,
        allowed_origins: cli.allowed_origins,
        git_config_global: None,
        plugin_clone_dir: std::env::temp_dir(),
    };

    let daemon = match start_daemon_with_platform(config, Arc::clone(&platform)).await {
        Ok(running) => running,
        Err(err) => {
            // One line on stderr: for a lock conflict it names the process holding the folder.
            eprintln!("flow-daemon: {err}");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(url = %daemon.origin(), "Prometheon flow-daemon ready");
    // Taken before the browser opens, so a `stop` from then on is never refused.
    let stop = daemon.stop_requested();
    let sigterm = install_terminate_signal();
    let opened = serves_ui && cli::open_browser(platform.as_ref(), &daemon.origin(), cli.no_open);
    if !opened {
        println!("Prometheon is running at {}", daemon.origin());
    }

    tokio::select! {
        signal = tokio::signal::ctrl_c() => match signal {
            Ok(()) => tracing::info!("received Ctrl-C signal, shutting down flow-daemon"),
            Err(err) => tracing::error!(error = %err, "failed to listen for Ctrl-C signal"),
        },
        () = wait_terminate_signal(sigterm) => {
            tracing::info!("received SIGTERM signal, shutting down flow-daemon");
        }
        () = stop => tracing::info!("asked to stop, shutting down flow-daemon"),
    }

    daemon.shutdown().await;
    tracing::info!("flow-daemon shutdown complete");
    ExitCode::SUCCESS
}

#[cfg(unix)]
fn install_terminate_signal() -> Option<tokio::signal::unix::Signal> {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(signal) => Some(signal),
        Err(err) => {
            tracing::error!(error = %err, "failed to listen for SIGTERM signal");
            None
        }
    }
}

#[cfg(not(unix))]
const fn install_terminate_signal() -> Option<()> {
    None
}

#[cfg(unix)]
async fn wait_terminate_signal(signal: Option<tokio::signal::unix::Signal>) {
    match signal {
        Some(mut sig) => {
            sig.recv().await;
        }
        None => std::future::pending().await,
    }
}

#[cfg(not(unix))]
async fn wait_terminate_signal(_signal: Option<()>) {
    std::future::pending().await;
}
