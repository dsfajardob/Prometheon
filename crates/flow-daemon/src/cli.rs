//! The `prometheon` launcher's commands besides serving: `doctor`, `where`, `stop` and `backup`
//! (`update` and `uninstall` are in [`crate::install`]). A command that talks to a daemon reaches only the one running over
//! its own data folder, at the address that daemon recorded in the folder's lock owner file.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use flow_contracts::{
    CliProviderDetector, CreateBackupRequest, DiagnosticSeverity, DiagnosticsReport, OpenOutcome,
    OpenRequest, PlatformServices,
};
use flow_engine::diagnostics_rules::{PortProbe, PortState, ServerState};
use flow_harnesses::{HostCliProviderDetector, is_process_alive};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use crate::{
    diagnostics, emergency_stop,
    lock::{LOCK_OWNER_FILE_NAME, data_dir_in_use},
};

/// The default local port of the daemon (`--port` overrides it, `0` asks the OS for one).
pub const DEFAULT_PORT: u16 = 8421;
/// Set (to anything) to keep `start` from opening a browser, as `--no-open` does.
pub const NO_OPEN_ENV: &str = "FLOW_DISABLE_OS_OPEN";
/// The built UI's folder next to the installed binary.
pub const UI_DIR_NAME: &str = "ui";
/// How long one call to the local daemon may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// A backup is made inside its request, so it may take longer.
const BACKUP_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// The binary's folder, links resolved: a launcher reached through a link finds its `ui/`.
fn install_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// `--static-dir` when given, else the `ui/` folder next to the binary when it holds an
/// `index.html`.
#[must_use]
pub fn resolve_static_dir(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| {
        install_dir()
            .map(|dir| dir.join(UI_DIR_NAME))
            .filter(|ui| ui.join("index.html").is_file())
    })
}

/// Opens `origin` in the default browser through `platform`, unless `no_open` or
/// [`NO_OPEN_ENV`] says not to. Whether it opened: if not, the caller prints the address.
pub fn open_browser(platform: &dyn PlatformServices, origin: &str, no_open: bool) -> bool {
    if no_open || std::env::var_os(NO_OPEN_ENV).is_some() {
        return false;
    }
    let url = origin.to_owned();
    match platform.open(&OpenRequest::Url { url }) {
        OpenOutcome::Opened => true,
        OpenOutcome::Failed { reason } => {
            tracing::warn!("could not open the browser at {origin}: {reason}");
            false
        }
        OpenOutcome::Unsupported { .. } => false,
    }
}

/// `where`: the binary, the static UI and the data folder, one `name: path` line each.
#[must_use]
pub fn where_report(data_dir: &Path, static_dir: Option<PathBuf>) -> String {
    let binary = std::env::current_exe()
        .map_or_else(|_| "(unknown)".to_owned(), |exe| exe.display().to_string());
    let ui = match resolve_static_dir(static_dir) {
        Some(dir) => dir.display().to_string(),
        None => install_dir().map_or_else(
            || "(none)".to_owned(),
            |dir| format!("{} (not installed)", dir.join(UI_DIR_NAME).display()),
        ),
    };
    format!(
        "binary: {binary}\nstatic_ui: {ui}\ndata_dir: {}",
        data_dir.display()
    )
}

#[derive(Deserialize)]
struct Owner {
    pid: u32,
    origin: Option<String>,
}

/// The loopback address of the live daemon over `data_dir`, as its lock owner file records it.
fn live_daemon(data_dir: &Path) -> Option<SocketAddr> {
    let raw = std::fs::read_to_string(data_dir.join(LOCK_OWNER_FILE_NAME)).ok()?;
    let owner: Owner = serde_json::from_str(&raw).ok()?;
    let addr: SocketAddr = owner.origin?.strip_prefix("http://")?.parse().ok()?;
    (addr.ip().is_loopback() && is_process_alive(owner.pid)).then_some(addr)
}

/// How a call to the daemon ended without an answer.
enum Silence {
    Unreachable,
    TimedOut,
}

/// One HTTP/1.1 call to the daemon at `addr`, sent from its own origin: the status and body.
async fn call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
    limit: Duration,
) -> Result<(u16, String), Silence> {
    let exchange = async {
        let mut stream = tokio::net::TcpStream::connect(addr).await?;
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        Ok::<_, std::io::Error>(answer)
    };
    let answer = timeout(limit, exchange)
        .await
        .map_err(|_| Silence::TimedOut)?
        .map_err(|_| Silence::Unreachable)?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or(Silence::Unreachable)?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or(Silence::Unreachable)?;
    Ok((status, body.to_owned()))
}

/// Calls the daemon over `data_dir`; any answer but 2xx is an error in plain words.
async fn call_daemon(
    data_dir: &Path,
    method: &str,
    path: &str,
    body: &str,
    limit: Duration,
) -> Result<String, String> {
    let silent = || {
        format!(
            "No Prometheon daemon answers for '{}': start it with `prometheon start`.",
            data_dir.display()
        )
    };
    let addr = live_daemon(data_dir).ok_or_else(silent)?;
    match call(addr, method, path, body, limit).await {
        Ok((200..=299, body)) => Ok(body),
        Ok((status, body)) => {
            let reason = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or(body);
            Err(format!("The daemon refused ({status}): {reason}"))
        }
        Err(Silence::TimedOut) => Err(format!(
            "The daemon over '{}' did not answer within {} seconds; it may still be working on it.",
            data_dir.display(),
            limit.as_secs()
        )),
        Err(Silence::Unreachable) => Err(silent()),
    }
}

/// Whether another program holds `port` on `ip` or on the other loopback family.
fn port_taken(ip: IpAddr, port: u16) -> bool {
    let other = if ip.is_ipv4() {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    };
    std::net::TcpListener::bind((ip, port)).is_err()
        || std::net::TcpListener::bind((other, port))
            .is_err_and(|err| err.kind() == std::io::ErrorKind::AddrInUse)
}

/// `doctor`: Git, the installed CLIs and their sign-in, the port, the data folder and the daemon
/// over it, probed now. A daemon that is not running and a data folder not made yet are fine.
/// With a live daemon its own port is reported; else `host:port` is judged. Answers the text to
/// print and whether nothing is an error.
pub async fn doctor(data_dir: &Path, host: &str, port: u16, json: bool) -> (String, bool) {
    let git = diagnostics::probe_git().await;
    let registry = crate::definitions::build_harness_registry(Some(data_dir));
    let harnesses = HostCliProviderDetector::from_registry(Arc::clone(&registry))
        .detect()
        .await;
    let running = data_dir_in_use(data_dir);
    let live = live_daemon(data_dir).filter(|_| running);
    let server = match live {
        _ if !running => ServerState::NotRunning,
        Some(addr) => match call(addr, "GET", "/api/health", "", CALL_TIMEOUT).await {
            Ok((200, _)) => ServerState::Answers,
            Ok(_) | Err(_) => ServerState::Silent,
        },
        None => ServerState::Silent,
    };
    let ip = crate::security::loopback_bind_ip(host).unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let probe = match live {
        Some(addr) => Some(PortProbe {
            port: addr.port(),
            state: PortState::Ours,
        }),
        None => (port != 0).then(|| PortProbe {
            port,
            state: if port_taken(ip, port) {
                PortState::Taken
            } else {
                PortState::Free
            },
        }),
    };
    let ports: Vec<PortProbe> = probe.into_iter().collect();
    let roots = diagnostics::read_workspace_roots_readonly(data_dir).await;
    let ext_dir = data_dir.to_path_buf();
    let extensions =
        tokio::task::spawn_blocking(move || diagnostics::gather_extensions(&ext_dir, &roots))
            .await
            .unwrap_or_default();
    let report = diagnostics::report_with_extensions(
        git.as_deref(),
        &harnesses,
        registry.as_ref(),
        &ports,
        data_dir,
        Some(server),
        Some(&extensions),
    );
    let healthy = report.overall != DiagnosticSeverity::Error;
    let text = if json {
        serde_json::to_string_pretty(&report).unwrap_or_default()
    } else {
        doctor_text(&report)
    };
    (text, healthy)
}

fn doctor_text(report: &DiagnosticsReport) -> String {
    let mut lines = Vec::new();
    for check in &report.checks {
        let mark = match check.severity {
            DiagnosticSeverity::Ok => "ok",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Error => "error",
        };
        lines.push(format!("[{mark}] {}", check.summary));
        if let Some(fix) = &check.remediation {
            lines.push(format!("        {fix}"));
        }
    }
    lines.join("\n")
}

/// `stop`: shuts the daemon over `data_dir` down; with `agents`, stops what it has going
/// (sessions pause, agents end, triggers are held) and leaves it running.
///
/// # Errors
/// No live daemon answers for `data_dir`, or it refused.
pub async fn stop(data_dir: &Path, agents: bool) -> Result<String, String> {
    if agents {
        return emergency_stop::request_stop(data_dir).await;
    }
    call_daemon(data_dir, "POST", "/api/daemon/stop", "{}", CALL_TIMEOUT).await?;
    Ok(format!(
        "The Prometheon daemon over '{}' is stopping.",
        data_dir.display()
    ))
}

/// `backup`: a backup of `workspace` made by the daemon over `data_dir`, to `out` or the
/// workspace's backups folder.
///
/// # Errors
/// A relative path, no live daemon, or the daemon refused the backup.
pub async fn backup(
    data_dir: &Path,
    workspace: PathBuf,
    out: Option<PathBuf>,
) -> Result<String, String> {
    let absolute = |path: PathBuf| std::path::absolute(&path).map_err(|err| err.to_string());
    let request = CreateBackupRequest {
        project_id: None,
        workspace_root: Some(absolute(workspace)?),
        destination: out.map(absolute).transpose()?,
    };
    let body = serde_json::to_string(&request).map_err(|err| err.to_string())?;
    call_daemon(
        data_dir,
        "POST",
        "/api/storage/backup",
        &body,
        BACKUP_TIMEOUT,
    )
    .await
}
