//! The `prometheon` launcher's commands besides serving: `doctor`, `where`, `stop`, `backup`,
//! `update` and `uninstall`. A command that talks to a daemon reaches only the one running over
//! its own data folder, at the address that daemon recorded in the folder's lock owner file.

use std::{
    io::{BufRead, IsTerminal, Write},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::{
    CliProviderDetector, CreateBackupRequest, DiagnosticSeverity, DiagnosticsReport, OpenOutcome,
    OpenRequest, PlatformServices,
};
use flow_engine::diagnostics_rules::{PortProbe, PortState};
use flow_harnesses::{HostCliProviderDetector, is_process_alive};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use crate::{diagnostics, emergency_stop, lock::LOCK_OWNER_FILE_NAME};

/// The default local port of the daemon (`--port` overrides it, `0` asks the OS for one).
pub const DEFAULT_PORT: u16 = 8421;
/// Set (to anything) to keep `start` from opening a browser, as `--no-open` does.
pub const NO_OPEN_ENV: &str = "FLOW_DISABLE_OS_OPEN";
/// The built UI's folder next to the installed binary.
pub const UI_DIR_NAME: &str = "ui";
/// How long one call to the local daemon may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

fn install_dir() -> Option<PathBuf> {
    std::env::current_exe()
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

/// One HTTP/1.1 call to the daemon at `addr`, sent from its own origin: the status and body.
async fn call(addr: SocketAddr, method: &str, path: &str, body: &str) -> Option<(u16, String)> {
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
    let answer = timeout(CALL_TIMEOUT, exchange).await.ok()?.ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, body.to_owned()))
}

/// Calls the daemon over `data_dir`; any answer but 2xx is an error in plain words.
async fn call_daemon(
    data_dir: &Path,
    method: &str,
    path: &str,
    body: &str,
) -> Result<String, String> {
    let silent = || {
        format!(
            "No Prometheon daemon answers for '{}': start it with `prometheon start`.",
            data_dir.display()
        )
    };
    let addr = live_daemon(data_dir).ok_or_else(silent)?;
    match call(addr, method, path, body).await {
        Some((200..=299, body)) => Ok(body),
        Some((status, body)) => Err(format!("The daemon refused ({status}): {body}")),
        None => Err(silent()),
    }
}

/// `doctor`: Git, the installed CLIs and their sign-in, `port`, the data folder and the live
/// daemon, probed now. Answers the text to print and whether nothing is an error.
pub async fn doctor(data_dir: &Path, port: u16, json: bool) -> (String, bool) {
    let git = diagnostics::probe_git().await;
    let registry = crate::definitions::build_harness_registry(Some(data_dir));
    let harnesses = HostCliProviderDetector::from_registry(registry)
        .detect()
        .await;
    let live = live_daemon(data_dir);
    let server_healthy = match live {
        Some(addr) => matches!(call(addr, "GET", "/api/health", "").await, Some((200, _))),
        None => false,
    };
    let state = if live.is_some_and(|addr| addr.port() == port) {
        PortState::Ours
    } else if std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
        PortState::Free
    } else {
        PortState::Taken
    };
    let ports: Vec<PortProbe> = (port != 0)
        .then_some(PortProbe { port, state })
        .into_iter()
        .collect();
    let report = diagnostics::report(git.as_deref(), &harnesses, &ports, data_dir, server_healthy);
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
    call_daemon(data_dir, "POST", "/api/daemon/stop", "{}").await?;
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
    call_daemon(data_dir, "POST", "/api/storage/backup", &body).await
}

fn io(context: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |err| format!("{context}: {err}")
}

/// `update`: replaces this binary (and `ui/` when the archive holds one) from a release archive
/// on this computer. It never downloads anything; the old binary is kept as `<name>.old`.
///
/// # Errors
/// The archive is not a local file, cannot be unpacked, or holds no binary of this name.
pub fn update(archive: &Path) -> Result<String, String> {
    if !archive.is_file() {
        return Err(format!(
            "'{}' is not a file on this computer: `update` takes a downloaded release archive and never downloads one.",
            archive.display()
        ));
    }
    let exe = std::env::current_exe().map_err(io("Cannot find this binary"))?;
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return Err("Cannot find this binary's folder.".to_owned());
    };
    let staging = dir.join(".prometheon-update");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging).map_err(io("Cannot unpack next to the binary"))?;
    let unpacked = std::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(&staging)
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    let new_exe = staging.join(name);
    if !unpacked || !new_exe.is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "'{}' is not a Prometheon release archive holding `{}`; nothing was changed.",
            archive.display(),
            name.to_string_lossy()
        ));
    }
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(io("Cannot set the old binary aside"))?;
    std::fs::rename(&new_exe, &exe).map_err(io("Cannot put the new binary in place"))?;
    if staging.join(UI_DIR_NAME).is_dir() {
        let _ = std::fs::remove_dir_all(dir.join(UI_DIR_NAME));
        std::fs::rename(staging.join(UI_DIR_NAME), dir.join(UI_DIR_NAME))
            .map_err(io("Cannot put the new UI in place"))?;
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(format!(
        "Updated from '{}'. Restart Prometheon to use it; the previous binary is kept as '{}'.",
        archive.display(),
        old.display()
    ))
}

/// `uninstall`: removes this binary and the `ui/` next to it, and the data folder only with
/// `remove_data`. It asks first; without a terminal to answer it needs `yes`.
///
/// # Errors
/// Not confirmed, a data folder that is not Prometheon's or is in use, or a removal failed.
pub fn uninstall(data_dir: &Path, remove_data: bool, yes: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(io("Cannot find this binary"))?;
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut doomed = vec![exe.clone()];
    doomed.extend(Some(dir.join(UI_DIR_NAME)).filter(|ui| ui.is_dir()));
    if remove_data {
        if !data_dir.join("state.db").is_file() || dir.starts_with(data_dir) {
            return Err(format!(
                "'{}' is not a Prometheon data folder; nothing was removed.",
                data_dir.display()
            ));
        }
        if live_daemon(data_dir).is_some() {
            return Err("Prometheon is running over this data folder: run `prometheon stop` first; nothing was removed.".to_owned());
        }
        doomed.push(data_dir.to_path_buf());
    }
    let mut stderr = std::io::stderr();
    let _ = writeln!(stderr, "This removes:");
    for path in &doomed {
        let _ = writeln!(stderr, "  {}", path.display());
    }
    if !remove_data {
        let _ = writeln!(
            stderr,
            "Your data in '{}' is kept (add --remove-data to delete it). Workspaces keep their .prometheon folders.",
            data_dir.display()
        );
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err("Nothing was removed: no terminal can confirm, so pass --yes.".to_owned());
        }
        let _ = write!(stderr, "Type yes to continue: ");
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        if answer.trim() != "yes" {
            return Err("Cancelled; nothing was removed.".to_owned());
        }
    }
    for path in doomed.iter().rev() {
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        removed.map_err(io(&format!("Cannot remove '{}'", path.display())))?;
    }
    Ok("Prometheon is uninstalled.".to_owned())
}
