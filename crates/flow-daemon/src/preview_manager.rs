//! Preview process lifecycle manager, direct static opener, and OS browser opener (FTR-PREVIEW).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::{ffi::OsStr, net::TcpListener, process::Stdio, time::Duration};

use flow_contracts::PlatformServices;

use crate::{
    env_policy::{EnvFor, workspace_process_env},
    error::{DaemonError, Spec002ApiError},
};
use axum::http::StatusCode;
use flow_contracts::{
    CardId, ContractError, ContractResult, EnvCatalogFile, EnvScope, FieldValidationError,
    LinkedFolder, PreviewInstance, PreviewLogResponse, PreviewMode, PreviewStatus, SessionId,
    StartPreviewRequest, WORKSPACE_DIR_NAME, generate_prefixed_ulid, now_utc_ms,
};
use flow_engine::{
    PreviewRefusal, PreviewStartDecision, build_loopback_preview_url, expired_preview_ids,
    is_preview_active, validate_preview_start,
};
use flow_harnesses::{
    DEFAULT_GRACE_PERIOD_MS, ProcessTreeGuard, configure_process_group, terminate_process_tree,
};
use futures_util::future::join_all;
use tokio::process::{ChildStdout, Command};
use tokio::sync::{Mutex, oneshot, watch};
use tokio::{io::AsyncReadExt, task::JoinHandle};
use tokio_util::sync::CancellationToken;
pub const MAX_PREVIEW_LOG_BYTES: usize = 256 * 1024;
/// Maximum number of stopped/failed preview entries retained in memory for log inspection.
pub const MAX_RETAINED_STOPPED_PREVIEWS: usize = 64;
/// How long a command preview may stay `starting` before its port answers (R14). A server that
/// stays silent that long is stopped and its preview fails; the browser is never opened for it.
pub const PREVIEW_READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the port of a starting command preview is tried.
const PREVIEW_PROBE_INTERVAL: Duration = Duration::from_millis(150);

/// Opens local preview URLs in the browser or local files/folders via the OS default app.
pub trait PreviewOpener: Send + Sync {
    fn open_url(&self, url: &str) -> ContractResult<()>;
    fn open_path(&self, path: &Path) -> ContractResult<()>;
    fn recorded_urls(&self) -> Vec<String> {
        Vec::new()
    }
    fn recorded_paths(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Whether an open reaches the computer's apps (`false` when it is only recorded).
    fn opens_apps(&self) -> bool {
        true
    }
}

pub(crate) fn nf(k: &str, id: &dyn std::fmt::Display) -> Spec002ApiError {
    Spec002ApiError::not_found(format!("{k} '{id}' not found"))
}
pub(crate) fn field_err(st: StatusCode, f: &str, c: &str, m: String) -> Spec002ApiError {
    let (field, code, message) = (f.into(), c.into(), m.clone());
    Spec002ApiError::new(
        st,
        m,
        vec![FieldValidationError {
            field,
            code,
            message,
        }],
    )
}
pub(crate) fn map_preview_refusal(r: PreviewRefusal) -> Spec002ApiError {
    use PreviewRefusal as R;
    let (c, u) = (StatusCode::CONFLICT, StatusCode::UNPROCESSABLE_ENTITY);
    let (prop, cmd, msg) = ("proposed_preview_command", "preview_command", r.to_string());
    let (st, f, code) = match r {
        R::ProposedCommandPending => (c, prop, "proposed_preview_command_pending"),
        R::CommandUnread => (c, cmd, "preview_command_unread"),
        R::FirstStartWarningRequired { .. } => (c, cmd, "first_start_warning_required"),
        R::WorktreeCapReached { .. } => (c, "worktree_key", "worktree_preview_cap_reached"),
        R::TotalCapReached { .. } => (c, "previews", "total_preview_cap_reached"),
        R::InvalidPreviewPath | R::EmptyWorktreeKey => (u, "preview_path", "invalid_preview_path"),
    };
    field_err(st, f, code, msg)
}
fn lock<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> {
    crate::lock::lock_mutex(m)
}
fn io_err(e: impl std::fmt::Display) -> Spec002ApiError {
    Spec002ApiError::internal(e.to_string())
}
fn check_url(u: &str) -> ContractResult<()> {
    let r = u
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| u.strip_prefix("http://localhost:"));
    let p = r.and_then(|s| s.split('/').next()?.parse::<u16>().ok());
    if p.is_some_and(|v| v > 0) && !u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Ok(());
    }
    Err(ContractError::InvalidInput("invalid preview URL".into()))
}
fn check_arg(t: &OsStr) -> ContractResult<()> {
    let s = t.to_string_lossy();
    if !s.is_empty() && !s.starts_with('-') && !s.chars().any(char::is_control) {
        return Ok(());
    }
    Err(ContractError::InvalidInput("unsafe OS open arg".into()))
}
/// Opens through the computer's [`PlatformServices`], the one OS opener of the daemon.
pub struct HostPreviewOpener(Arc<dyn PlatformServices>);
impl HostPreviewOpener {
    #[must_use]
    pub fn new(platform: Arc<dyn PlatformServices>) -> Self {
        Self(platform)
    }
}
impl PreviewOpener for HostPreviewOpener {
    fn open_url(&self, url: &str) -> ContractResult<()> {
        check_url(url)?;
        self.0.open_url(url)
    }
    fn open_path(&self, path: &Path) -> ContractResult<()> {
        check_arg(path.as_os_str())?;
        self.0.open_path(path)
    }
}

#[derive(Debug, Default)]
pub struct RecordingPreviewOpener(StdMutex<(Vec<String>, Vec<PathBuf>)>);
impl PreviewOpener for RecordingPreviewOpener {
    fn open_url(&self, url: &str) -> ContractResult<()> {
        check_url(url)?;
        lock(&self.0).0.push(url.to_owned());
        Ok(())
    }
    fn open_path(&self, path: &Path) -> ContractResult<()> {
        check_arg(path.as_os_str())?;
        lock(&self.0).1.push(path.to_path_buf());
        Ok(())
    }
    fn recorded_urls(&self) -> Vec<String> {
        lock(&self.0).0.clone()
    }
    fn recorded_paths(&self) -> Vec<PathBuf> {
        lock(&self.0).1.clone()
    }
    fn opens_apps(&self) -> bool {
        false
    }
}

struct PreviewEntry {
    instance: PreviewInstance,
    logs: Arc<StdMutex<VecDeque<u8>>>,
    static_target: Option<(PathBuf, Option<String>)>,
    stop_tx: Option<oneshot::Sender<()>>,
    done_rx: Option<watch::Receiver<bool>>,
    /// Why the readiness probe gave up on a server that never answered; the process waiter
    /// records it once the process tree is gone.
    gave_up: Option<String>,
}
type Entries = Arc<Mutex<BTreeMap<String, PreviewEntry>>>;
/// Manages active command preview process trees and direct static folder previews.
pub struct PreviewManager {
    opener: Arc<dyn PreviewOpener>,
    entries: Entries,
    ready_timeout: Duration,
}

impl PreviewManager {
    pub fn new(opener: Arc<dyn PreviewOpener>) -> Self {
        let entries = Arc::default();
        Self {
            opener,
            entries,
            ready_timeout: PREVIEW_READY_TIMEOUT,
        }
    }
    /// The same manager with a shorter wait for a command preview's port, for tests.
    #[must_use]
    pub fn with_ready_timeout(mut self, timeout: Duration) -> Self {
        self.ready_timeout = timeout;
        self
    }
    pub fn opened_urls(&self) -> Vec<String> {
        self.opener.recorded_urls()
    }
    pub fn opened_paths(&self) -> Vec<PathBuf> {
        self.opener.recorded_paths()
    }
    /// Whether opening reaches the computer's apps: `false` with `FLOW_DISABLE_OS_OPEN` set or
    /// in a test daemon, where every open is only recorded.
    #[must_use]
    pub fn opens_apps(&self) -> bool {
        self.opener.opens_apps()
    }
    /// Opens a local file or folder with the computer's default app (or records it).
    pub(crate) async fn open_local_path(&self, path: PathBuf) -> Result<(), Spec002ApiError> {
        self.open_path_blocking(path).await
    }
    async fn open_url_blocking(&self, url: String) -> Result<(), Spec002ApiError> {
        let opener = Arc::clone(&self.opener);
        tokio::task::spawn_blocking(move || opener.open_url(&url))
            .await
            .map_err(|err| io_err(format!("preview opener task failed: {err}")))?
            .map_err(io_err)
    }
    async fn open_path_blocking(&self, path: PathBuf) -> Result<(), Spec002ApiError> {
        let opener = Arc::clone(&self.opener);
        tokio::task::spawn_blocking(move || opener.open_path(&path))
            .await
            .map_err(|err| io_err(format!("preview opener task failed: {err}")))?
            .map_err(io_err)
    }
    pub async fn list(
        &self,
        q: (Option<&SessionId>, Option<&CardId>, Option<&str>),
    ) -> Vec<PreviewInstance> {
        let m = self.entries.lock().await;
        let ok = |i: &&PreviewInstance| {
            q.0.is_none_or(|s| i.session_id.as_ref() == Some(s))
                && q.1.is_none_or(|c| i.card_id.as_ref() == Some(c))
                && q.2.is_none_or(|f| i.folder_id == f)
        };
        m.values()
            .map(|e| &e.instance)
            .filter(ok)
            .cloned()
            .collect()
    }
    pub async fn get_logs(&self, id: &str) -> Option<PreviewLogResponse> {
        let m = self.entries.lock().await;
        let e = m.get(id)?;
        let logs = render_log_ring(&lock(&e.logs));
        Some(PreviewLogResponse {
            preview: e.instance.clone(),
            logs,
        })
    }
    /// Returns `(instance, record_first_start_warning)`. A preview command starts from an empty
    /// environment and inherits only the daemon's variables named in `env` (what the project's
    /// `preview` rules pass, [`preview_env`]), then `PORT` and `HOST`. It is returned `starting`:
    /// it becomes `running`, and the browser opens, only once its port answers (R14).
    pub async fn start(
        &self,
        folder: &LinkedFolder,
        req: &StartPreviewRequest,
        dir: PathBuf,
        key: String,
        env: &[String],
    ) -> Result<(PreviewInstance, bool), Spec002ApiError> {
        let mut map = self.entries.lock().await;
        let snap: Vec<_> = map.values().map(|e| e.instance.clone()).collect();
        let ack = req.acknowledge_first_start_warning.unwrap_or(false);
        let open_now = req.open_on_start.unwrap_or(true);
        let dec = validate_preview_start(folder, &key, &snap, ack).map_err(map_preview_refusal)?;
        let (now, id) = (now_utc_ms(), generate_prefixed_ulid("prv"));
        let mut entry = PreviewEntry {
            instance: PreviewInstance {
                id: id.clone(),
                folder_id: folder.id.clone(),
                session_id: req.session_id.clone(),
                card_id: req.card_id.clone(),
                worktree_key: key.trim().to_owned(),
                url: String::new(),
                port: None,
                mode: PreviewMode::StaticFiles,
                started_at_utc_ms: now,
                last_active_utc_ms: now,
                status: PreviewStatus::Stopped,
                exit_code: None,
                error: None,
            },
            logs: Arc::new(StdMutex::new(VecDeque::new())),
            static_target: None,
            stop_tx: None,
            done_rx: None,
            gave_up: None,
        };
        match dec {
            PreviewStartDecision::StaticFiles { relative_path } => {
                // Static previews do not occupy active command caps; drop lock before filesystem
                // canonicalization and OS opener subprocesses.
                drop(map);
                let canon = resolve_static(&dir, relative_path.as_deref()).await?;
                if open_now {
                    self.open_path_blocking(canon.clone()).await?;
                }
                entry.instance.url = format!("file://{}", canon.display());
                entry.static_target = Some((dir, relative_path));
                let inst = entry.instance.clone();
                let mut map = self.entries.lock().await;
                map.insert(id.clone(), entry);
                prune_stopped_entries(&mut map, Some(&id));
                Ok((inst, false))
            }
            PreviewStartDecision::Command {
                command,
                normalized_url_path: path,
                record_first_start_warning: warn,
            } => {
                let l = TcpListener::bind(("127.0.0.1", 0)).map_err(io_err)?;
                let port = l.local_addr().map_err(io_err)?.port();
                drop(l);
                let url = build_loopback_preview_url(port, &path);
                let mut cmd = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
                if cfg!(windows) {
                    cmd.args(["/D", "/S", "/C", &format!("({command}) 2>&1")]);
                } else {
                    cmd.args(["-c", &format!("exec 2>&1\n{command}")]);
                }
                cmd.current_dir(&dir).stdin(Stdio::null());
                cmd.stdout(Stdio::piped()).stderr(Stdio::null());
                cmd.env_clear();
                for name in env {
                    if let Some(value) = std::env::var_os(name) {
                        cmd.env(name, value);
                    }
                }
                cmd.env("PORT", port.to_string()).env("HOST", "127.0.0.1");
                configure_process_group(&mut cmd);
                let mut child = cmd.spawn().map_err(io_err)?;
                let Ok(mut guard) = ProcessTreeGuard::attach(&child) else {
                    let _ = (child.kill().await, child.wait().await);
                    return Err(io_err("process guard attach failed"));
                };
                let mut reader =
                    tokio::spawn(read_logs(child.stdout.take(), Arc::clone(&entry.logs)));
                let ((tx, mut stop_rx), (done_tx, rx)) =
                    (oneshot::channel(), watch::channel(false));
                let (entries, wid) = (Arc::clone(&self.entries), id.clone());
                tokio::spawn(async move {
                    let mut stopped = false;
                    let st = tokio::select! {
                        res = child.wait() => res.ok(),
                        _s = &mut stop_rx => { stopped = true; None }
                    };
                    terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
                    let st = st.or_else(|| child.try_wait().ok().flatten());
                    guard.disarm();
                    if tokio::time::timeout(Duration::from_millis(500), &mut reader)
                        .await
                        .is_err()
                    {
                        reader.abort();
                    }
                    {
                        let mut guard_entries = entries.lock().await;
                        if let Some(e) = guard_entries.get_mut(&wid) {
                            let code = st.and_then(|s| s.code());
                            let was = e.instance.status;
                            let (status, why) = ended(was, stopped, code, e.gave_up.take(), port);
                            (e.instance.exit_code, e.stop_tx) = (code, None);
                            e.instance.status = status;
                            if why.is_some() {
                                e.instance.error = why;
                            }
                        }
                        prune_stopped_entries(&mut guard_entries, Some(&wid));
                    }
                    let _ = done_tx.send(true);
                });
                // Starting until the probe reaches the port; it opens the browser only then.
                let probe = ReadyProbe {
                    entries: Arc::clone(&self.entries),
                    opener: open_now.then(|| Arc::clone(&self.opener)),
                    id: id.clone(),
                    port,
                    url: url.clone(),
                    timeout: self.ready_timeout,
                    done: rx.clone(),
                };
                let i = &mut entry.instance;
                (i.url, i.port) = (url, Some(port));
                (i.mode, i.status) = (PreviewMode::Command, PreviewStatus::Starting);
                (entry.stop_tx, entry.done_rx) = (Some(tx), Some(rx));
                let inst = entry.instance.clone();
                map.insert(id.clone(), entry);
                prune_stopped_entries(&mut map, Some(&id));
                drop(map);
                tokio::spawn(probe.run());
                Ok((inst, warn))
            }
        }
    }
    pub async fn open(&self, id: &str) -> Result<PreviewInstance, Spec002ApiError> {
        enum OpenTarget {
            Command(String),
            Static(Option<(PathBuf, Option<String>)>),
        }
        let target = {
            let m = self.entries.lock().await;
            let e = m.get(id).ok_or_else(|| nf("Preview", &id))?;
            match e.instance.mode {
                PreviewMode::Command => {
                    if e.instance.status == PreviewStatus::Starting {
                        let c = StatusCode::CONFLICT;
                        let msg = format!(
                            "Preview '{id}' is still starting: it opens once its server answers"
                        );
                        return Err(field_err(c, "status", "preview_not_ready", msg));
                    }
                    if !is_preview_active(e.instance.status) {
                        let (c, msg) = (StatusCode::CONFLICT, format!("Preview '{id}' inactive"));
                        return Err(field_err(c, "status", "preview_not_active", msg));
                    }
                    OpenTarget::Command(e.instance.url.clone())
                }
                PreviewMode::StaticFiles => OpenTarget::Static(e.static_target.clone()),
            }
        };
        match target {
            OpenTarget::Command(url) => {
                self.open_url_blocking(url).await?;
                let mut m = self.entries.lock().await;
                let e = m.get_mut(id).ok_or_else(|| nf("Preview", &id))?;
                e.instance.last_active_utc_ms = now_utc_ms();
                Ok(e.instance.clone())
            }
            OpenTarget::Static(static_t) => {
                let bad = || map_preview_refusal(PreviewRefusal::InvalidPreviewPath);
                let (d, r) = static_t.ok_or_else(bad)?;
                let c = resolve_static(&d, r.as_deref()).await?;
                self.open_path_blocking(c.clone()).await?;
                let mut m = self.entries.lock().await;
                let e = m.get_mut(id).ok_or_else(|| nf("Preview", &id))?;
                (e.instance.last_active_utc_ms, e.instance.url) =
                    (now_utc_ms(), format!("file://{}", c.display()));
                Ok(e.instance.clone())
            }
        }
    }
    pub async fn stop(&self, id: &str) -> Result<PreviewInstance, Spec002ApiError> {
        let (tx, rx) = {
            let mut m = self.entries.lock().await;
            let e = m.get_mut(id).ok_or_else(|| nf("Preview", &id))?;
            if e.instance.mode != PreviewMode::Command || !is_preview_active(e.instance.status) {
                return Ok(e.instance.clone());
            }
            (e.stop_tx.take(), e.done_rx.clone())
        };
        let _ = tx.map(|t| t.send(()));
        if let Some(mut rx) = rx {
            let _ = rx.wait_for(|&d| d).await;
        }
        let m = self.entries.lock().await;
        m.get(id)
            .map(|e| e.instance.clone())
            .ok_or_else(|| nf("Preview", &id))
    }
    pub async fn sweep_idle(&self, now_ms: i64) -> Vec<String> {
        let ids = expired_preview_ids(&self.list((None, None, None)).await, now_ms);
        let _ = join_all(ids.iter().map(|id| self.stop(id))).await;
        ids
    }
    pub async fn stop_all(&self) {
        let ids: Vec<_> = self.entries.lock().await.keys().cloned().collect();
        let _ = join_all(ids.iter().map(|id| self.stop(id))).await;
    }
    pub fn spawn_idle_reaper(self: &Arc<Self>, stop: CancellationToken) -> JoinHandle<()> {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            tick.tick().await;
            while tokio::select! { () = stop.cancelled() => false, _t = tick.tick() => true } {
                let _ = mgr.sweep_idle(now_utc_ms()).await;
            }
        })
    }
}

/// The variable names a preview command of the project at `root` inherits: what its `preview`
/// rules pass (`EnvScope::Preview`), with no CLI and no agent (EPC-018). Nothing is stored or
/// logged; an unreadable project settings file refuses the start with the sentence naming it.
pub(crate) async fn preview_env(
    catalog: &EnvCatalogFile,
    root: &Path,
) -> Result<Vec<String>, Spec002ApiError> {
    let target = EnvFor {
        scope: EnvScope::Preview,
        agent_id: None,
        keep_names: &[],
        own_names: &[],
        harness: None,
        only: None,
    };
    let audit = workspace_process_env(catalog, None, root, &target)
        .await
        .map_err(DaemonError::Unprocessable)?;
    Ok(audit.passed)
}

/// Watches one starting command preview until its port answers (R14, KNOWN_ISSUES #14).
struct ReadyProbe {
    entries: Entries,
    /// Present when the browser opens as soon as the server answers.
    opener: Option<Arc<dyn PreviewOpener>>,
    id: String,
    port: u16,
    url: String,
    timeout: Duration,
    done: watch::Receiver<bool>,
}

impl ReadyProbe {
    /// Tries the port until it answers, the process ends, or `timeout` passes. Answered: the
    /// preview opens the browser once and becomes `running`. Silent: it is stopped and fails.
    async fn run(mut self) {
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            if *self.done.borrow() {
                return; // ended by itself or stopped: the process waiter says why
            }
            if port_answers(self.port).await {
                return self.ready().await;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return self.give_up().await;
            }
            tokio::select! {
                changed = self.done.changed() => if changed.is_err() { return },
                () = tokio::time::sleep(PREVIEW_PROBE_INTERVAL.min(left)) => {}
            }
        }
    }

    async fn still_starting(&self) -> bool {
        let m = self.entries.lock().await;
        m.get(&self.id)
            .is_some_and(|e| e.instance.status == PreviewStatus::Starting)
    }

    async fn ready(self) {
        if !self.still_starting().await {
            return;
        }
        let Self {
            entries,
            opener,
            id,
            url,
            ..
        } = self;
        let opened = match opener {
            Some(o) => Some(tokio::task::spawn_blocking(move || o.open_url(&url)).await),
            None => None,
        };
        let mut m = entries.lock().await;
        let Some(e) = m.get_mut(&id) else { return };
        if e.instance.status != PreviewStatus::Starting {
            return;
        }
        e.instance.status = PreviewStatus::Running;
        let why = match opened {
            None => return,
            Some(Ok(Ok(()))) => {
                e.instance.last_active_utc_ms = now_utc_ms();
                return;
            }
            Some(Ok(Err(err))) => err.to_string(),
            Some(Err(err)) => err.to_string(),
        };
        e.instance.error = Some(format!("The browser could not be opened: {why}"));
    }

    async fn give_up(self) {
        let stop = {
            let mut m = self.entries.lock().await;
            let Some(e) = m.get_mut(&self.id) else { return };
            if e.instance.status != PreviewStatus::Starting {
                return;
            }
            // No sender: a Stop is already under way and ends it.
            let Some(tx) = e.stop_tx.take() else { return };
            e.gave_up = Some(format!(
                "The server did not answer on port {} within {} seconds, so it was stopped \
                 and the browser was not opened.",
                self.port,
                self.timeout.as_secs_f64()
            ));
            tx
        };
        let _ = stop.send(());
    }
}

/// Whether something accepts connections on the loopback port the preview URL names.
async fn port_answers(port: u16) -> bool {
    let connect = tokio::net::TcpStream::connect(("127.0.0.1", port));
    matches!(
        tokio::time::timeout(Duration::from_millis(500), connect).await,
        Ok(Ok(_))
    )
}

/// How a command preview's process ended: its status, and the sentence that says why it failed.
fn ended(
    was: PreviewStatus,
    stopped: bool,
    code: Option<i32>,
    gave_up: Option<String>,
    port: u16,
) -> (PreviewStatus, Option<String>) {
    if let Some(why) = gave_up {
        return (PreviewStatus::Failed, Some(why));
    }
    if stopped {
        return (PreviewStatus::Stopped, None);
    }
    let with_code = code.map_or_else(String::new, |c| format!(" with exit code {c}"));
    if was == PreviewStatus::Starting {
        let why = format!(
            "The server ended{with_code} before it answered on port {port}, so the browser \
             was not opened."
        );
        return (PreviewStatus::Failed, Some(why));
    }
    match code {
        Some(0) => (PreviewStatus::Stopped, None),
        Some(_) => (
            PreviewStatus::Failed,
            Some(format!("The server stopped{with_code}.")),
        ),
        None => (
            PreviewStatus::Failed,
            Some("The server stopped unexpectedly.".to_owned()),
        ),
    }
}

fn prune_stopped_entries(entries: &mut BTreeMap<String, PreviewEntry>, keep_id: Option<&str>) {
    let mut stopped: Vec<(i64, String)> = entries
        .iter()
        .filter(|(id, entry)| {
            !is_preview_active(entry.instance.status) && keep_id != Some(id.as_str())
        })
        .map(|(id, entry)| (entry.instance.last_active_utc_ms, id.clone()))
        .collect();
    let keep_stopped = usize::from(keep_id.is_some_and(|id| {
        entries
            .get(id)
            .is_some_and(|e| !is_preview_active(e.instance.status))
    }));
    let max_others = MAX_RETAINED_STOPPED_PREVIEWS.saturating_sub(keep_stopped);
    if stopped.len() <= max_others {
        return;
    }
    stopped.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let remove_count = stopped.len() - max_others;
    for (_, id) in stopped.into_iter().take(remove_count) {
        entries.remove(&id);
    }
}

async fn read_logs(stdout: Option<ChildStdout>, logs: Arc<StdMutex<VecDeque<u8>>>) {
    let (mut buf, Some(mut r)) = ([0_u8; 4096], stdout) else {
        return;
    };
    while let Ok(n) = r.read(&mut buf).await
        && let Some(s) = buf.get(..n)
        && !s.is_empty()
    {
        append_logs(&mut lock(&logs), s);
    }
}
fn append_logs(buf: &mut VecDeque<u8>, chunk: &[u8]) {
    if chunk.len() >= MAX_PREVIEW_LOG_BYTES {
        buf.clear();
        let start = chunk.len() - MAX_PREVIEW_LOG_BYTES;
        buf.extend(&chunk[start..]);
        return;
    }
    let total = buf.len().saturating_add(chunk.len());
    if let Some(over) = total.checked_sub(MAX_PREVIEW_LOG_BYTES) {
        buf.drain(..over);
    }
    buf.extend(chunk);
}
fn render_log_ring(buf: &VecDeque<u8>) -> String {
    let mut bytes = Vec::with_capacity(buf.len());
    let (a, b) = buf.as_slices();
    bytes.extend_from_slice(a);
    bytes.extend_from_slice(b);
    // Drop leading UTF-8 continuation bytes left over when the ring wrapped mid-codepoint.
    let start = bytes
        .iter()
        .position(|&byte| (byte & 0xC0) != 0x80)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}
async fn resolve_static(dir: &Path, rel: Option<&str>) -> Result<PathBuf, Spec002ApiError> {
    use Component as C;
    use tokio::fs;
    let bad = || map_preview_refusal(PreviewRefusal::InvalidPreviewPath);
    let root = fs::canonicalize(dir).await.map_err(|_| bad())?;
    let t = rel.map_or_else(|| dir.to_path_buf(), |r| dir.join(r));
    fs::symlink_metadata(&t).await.map_err(|_| bad())?;
    let c = fs::canonicalize(&t).await.map_err(|_| bad())?;
    let sub = c.strip_prefix(&root).map_err(|_| bad())?;
    let ws = WORKSPACE_DIR_NAME;
    let bad_seg = |seg| match seg {
        C::Normal(s) => s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(ws),
        C::Prefix(_) | C::RootDir | C::CurDir | C::ParentDir => true,
    };
    (!sub.components().any(bad_seg))
        .then_some(c)
        .ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::FolderAccessMode;
    use flow_engine::PREVIEW_IDLE_TIMEOUT_MS;
    use tempfile::TempDir;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn folder(path: &Path, cmd: Option<&str>, preview_path: Option<&str>) -> LinkedFolder {
        LinkedFolder {
            id: "fld_test".to_owned(),
            path: path.to_path_buf(),
            label: "App".to_owned(),
            is_primary_output: true,
            access: FolderAccessMode::ReadWrite,
            is_writable_on_disk: true,
            git_branch: Some("main".to_owned()),
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: cmd.map(str::to_owned),
            preview_path: preview_path.map(str::to_owned),
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: cmd.map(|_| 100),
            preview_first_start_warned_at_utc_ms: cmd.map(|_| 200),
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: Some(true),
            link_status: None,
            asset_rules: None,
        }
    }

    fn req(open: bool) -> StartPreviewRequest {
        StartPreviewRequest {
            folder_id: "fld_test".to_owned(),
            session_id: None,
            card_id: None,
            acknowledge_first_start_warning: Some(false),
            open_on_start: Some(open),
        }
    }

    /// Starts `cmd` as a command preview of `dir` that asks to open the browser on start.
    async fn start_command(
        manager: &PreviewManager,
        dir: &Path,
        cmd: &str,
        key: &str,
    ) -> TestResult<PreviewInstance> {
        let f = folder(dir, Some(cmd), Some("/"));
        let path = ["PATH".to_owned()];
        let started = manager
            .start(&f, &req(true), dir.to_path_buf(), key.to_owned(), &path)
            .await
            .map_err(|e| e.0.detail)?;
        Ok(started.0)
    }

    async fn preview(manager: &PreviewManager, id: &str) -> TestResult<PreviewInstance> {
        let all = manager.list((None, None, None)).await;
        Ok(all.into_iter().find(|p| p.id == id).ok_or("preview gone")?)
    }

    /// The preview once it has left `starting`, or as it is when `limit` has passed.
    async fn settled(
        manager: &PreviewManager,
        id: &str,
        limit: Duration,
    ) -> TestResult<PreviewInstance> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let p = preview(manager, id).await?;
            if p.status != PreviewStatus::Starting || tokio::time::Instant::now() >= deadline {
                return Ok(p);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The fixture server that prints a line, then listens on `$PORT` after `listen_after`.
    fn fake_server(listen_after: Duration) -> String {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-preview-server.mjs");
        let ms = listen_after.as_millis();
        if cfg!(windows) {
            format!("node \"{}\" {ms}", script.display())
        } else {
            format!("exec node '{}' {ms}", script.display())
        }
    }

    async fn http_get(port: u16) -> TestResult<String> {
        use tokio::io::AsyncWriteExt;
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(b"GET / HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
            .await?;
        let mut body = String::new();
        s.read_to_string(&mut body).await?;
        Ok(body)
    }

    /// KNOWN_ISSUES #14 / R14: the preview stays `starting` while its server is silent, the
    /// browser opens once and only after the port answers, and the page then loads.
    async fn opens_only_after_the_port_answers(listen_after: Duration) -> TestResult {
        if TcpListener::bind(("127.0.0.1", 0)).is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let manager = PreviewManager::new(Arc::new(RecordingPreviewOpener::default()));
        let begun = tokio::time::Instant::now();
        let started =
            start_command(&manager, tmp.path(), &fake_server(listen_after), "wt-ready").await?;
        assert_eq!(started.status, PreviewStatus::Starting);
        assert!(manager.opened_urls().is_empty());

        tokio::time::sleep(listen_after * 4 / 5).await;
        let early = preview(&manager, &started.id).await?;
        // The server cannot listen before `listen_after` has passed since the spawn; a check
        // that a loaded machine delayed past that point proves nothing and is skipped.
        if begun.elapsed() < listen_after {
            assert_eq!(early.status, PreviewStatus::Starting, "{early:?}");
            assert!(manager.opened_urls().is_empty());
        }

        let ready = settled(&manager, &started.id, Duration::from_secs(20)).await?;
        assert_eq!(ready.status, PreviewStatus::Running, "{ready:?}");
        assert!(begun.elapsed() >= listen_after);
        assert_eq!(manager.opened_urls(), vec![started.url.clone()]);
        let port = ready.port.ok_or("missing port")?;
        let page = http_get(port).await?;
        assert!(
            page.starts_with("HTTP/1.1 200") && page.contains("fake preview"),
            "{page}"
        );

        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(manager.opened_urls().len(), 1, "the browser opens once");
        manager.stop_all().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_preview_opens_the_browser_only_once_its_port_answers() -> TestResult {
        opens_only_after_the_port_answers(Duration::from_millis(700)).await
    }

    /// The acceptance case of R14 with the real 30-second window: slow, so it runs only in
    /// `make check-timing`.
    #[tokio::test]
    #[ignore = "timing: a fake server that listens after 3 s; run by `make check-timing`"]
    async fn timing_preview_waits_for_a_server_that_listens_after_three_seconds() -> TestResult {
        opens_only_after_the_port_answers(Duration::from_secs(3)).await
    }

    /// A server that never listens fails within the window with its reason and last lines; one
    /// that quits first fails at once. Neither opens the browser, and Open is refused meanwhile.
    #[tokio::test]
    async fn a_silent_or_quitting_server_fails_with_its_last_lines_and_never_opens() -> TestResult {
        if TcpListener::bind(("127.0.0.1", 0)).is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let window = Duration::from_millis(800);
        let manager = PreviewManager::new(Arc::new(RecordingPreviewOpener::default()))
            .with_ready_timeout(window);
        let (silent, quits) = if cfg!(windows) {
            (
                "echo compiling & echo still compiling & ping -n 30 127.0.0.1 >NUL",
                "echo Cannot find module vite & exit /b 3",
            )
        } else {
            (
                "printf 'compiling\\nstill compiling\\n'; sleep 30",
                "printf 'Cannot find module vite\\n'; exit 3",
            )
        };
        let a = start_command(&manager, tmp.path(), silent, "wt-silent").await?;
        let b = start_command(&manager, tmp.path(), quits, "wt-quits").await?;
        let refused = manager
            .open(&a.id)
            .await
            .err()
            .ok_or("open while starting")?;
        assert_eq!(
            (refused.0.status, refused.0.fields[0].code.as_str()),
            (409, "preview_not_ready")
        );

        let a = settled(&manager, &a.id, window + Duration::from_secs(10)).await?;
        let port = a.port.ok_or("missing port")?;
        assert_eq!(a.status, PreviewStatus::Failed, "{a:?}");
        let why = a.error.as_deref().unwrap_or_default();
        assert!(
            why.contains(&format!("did not answer on port {port} within 0.8 seconds")),
            "{why}"
        );
        let logs = manager.get_logs(&a.id).await.ok_or("logs")?.logs;
        assert!(logs.contains("still compiling"), "{logs}");

        let b = settled(&manager, &b.id, Duration::from_secs(10)).await?;
        assert_eq!((b.status, b.exit_code), (PreviewStatus::Failed, Some(3)));
        let why = b.error.as_deref().unwrap_or_default();
        assert!(
            why.contains("ended with exit code 3 before it answered"),
            "{why}"
        );
        let logs = manager.get_logs(&b.id).await.ok_or("logs")?.logs;
        assert!(logs.contains("Cannot find module vite"), "{logs}");

        assert!(manager.opened_urls().is_empty(), "never opened");
        Ok(())
    }

    #[test]
    fn how_a_preview_ended_is_said_in_words() {
        use PreviewStatus::{Failed, Running, Starting, Stopped};
        let silent = Some("silent".to_owned());
        assert_eq!(
            ended(Starting, true, None, silent.clone(), 1),
            (Failed, silent)
        );
        assert_eq!(ended(Starting, true, None, None, 1), (Stopped, None));
        assert_eq!(ended(Running, true, Some(1), None, 1), (Stopped, None));
        assert_eq!(ended(Running, false, Some(0), None, 1), (Stopped, None));
        let crashed = ended(Running, false, Some(2), None, 1);
        assert_eq!(
            crashed.1.as_deref(),
            Some("The server stopped with exit code 2.")
        );
        let quit = ended(Starting, false, Some(0), None, 4173);
        assert_eq!(quit.0, Failed);
        assert_eq!(
            quit.1.as_deref(),
            Some(
                "The server ended with exit code 0 before it answered on port 4173, so the \
                 browser was not opened."
            )
        );
    }

    #[test]
    fn opener_rejects_non_loopback_urls_and_dash_prefixed_paths() {
        let opener = RecordingPreviewOpener::default();
        assert!(opener.open_url("http://127.0.0.1:4173/app").is_ok());
        assert!(opener.open_url("http://localhost:8080/").is_ok());
        for bad in [
            "https://example.com",
            "http://192.168.1.5:3000/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1:4173@evil.com/",
            "http://127.0.0.1:4173/a b",
            "-flag",
        ] {
            assert!(opener.open_url(bad).is_err(), "{bad}");
        }
        assert!(opener.open_path(Path::new("/tmp/site")).is_ok());
        assert!(opener.open_path(Path::new("-rf")).is_err());
        assert!(opener.open_path(Path::new("")).is_err());
        assert_eq!(opener.recorded_urls().len(), 2);
        assert_eq!(opener.recorded_paths().len(), 1);
    }

    #[test]
    fn bounded_log_buffer_keeps_tail_within_256kib() {
        let mut buf = VecDeque::new();
        append_logs(&mut buf, &vec![b'a'; MAX_PREVIEW_LOG_BYTES]);
        append_logs(&mut buf, b"tail-marker");
        let text = render_log_ring(&buf);
        assert_eq!(text.len(), MAX_PREVIEW_LOG_BYTES);
        assert!(text.ends_with("tail-marker"));
    }

    #[test]
    fn log_ring_skips_leading_utf8_continuation_bytes_after_truncation() {
        let mut buf = VecDeque::new();
        // Place a 4-byte emoji so ring truncation slices across its continuation bytes.
        append_logs(&mut buf, &vec![b'x'; MAX_PREVIEW_LOG_BYTES - 2]);
        append_logs(&mut buf, "🚀ok".as_bytes());
        append_logs(&mut buf, b"!");
        let text = render_log_ring(&buf);
        assert!(!text.contains('\u{FFFD}'), "got replacement char: {text:?}");
        assert!(text.ends_with("🚀ok!"));

        // Explicit leading continuation bytes (`9F 9A 80` from 🚀) are trimmed cleanly.
        let mut mid = VecDeque::from(vec![0x9F, 0x9A, 0x80, b'o', b'k']);
        assert_eq!(render_log_ring(&mid), "ok");
        mid.clear();
        assert_eq!(render_log_ring(&mid), "");
    }

    #[tokio::test]
    async fn slow_opener_does_not_block_concurrent_list_and_stopped_entries_are_capped()
    -> TestResult {
        struct SlowOpener(Arc<std::sync::Barrier>);
        impl PreviewOpener for SlowOpener {
            fn open_url(&self, _url: &str) -> ContractResult<()> {
                self.0.wait();
                Ok(())
            }
            fn open_path(&self, _path: &Path) -> ContractResult<()> {
                self.0.wait();
                Ok(())
            }
        }

        let tmp = TempDir::new()?;
        let site = tmp.path().join("site");
        tokio::fs::create_dir_all(&site).await?;
        tokio::fs::write(site.join("index.html"), "<h1>ok</h1>").await?;

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let manager = Arc::new(PreviewManager::new(Arc::new(SlowOpener(Arc::clone(
            &barrier,
        )))));
        let f = folder(&site, None, Some("index.html"));
        let start_mgr = Arc::clone(&manager);
        let start_site = site.clone();
        let start_f = f.clone();
        let start_task = tokio::spawn(async move {
            start_mgr
                .start(
                    &start_f,
                    &req(true),
                    start_site,
                    "folder:slow".to_owned(),
                    &[],
                )
                .await
        });

        // Wait briefly so `open_path` blocks on the barrier, then confirm `list()` completes
        // immediately without blocking behind the OS opener.
        tokio::time::sleep(Duration::from_millis(30)).await;
        let listed =
            tokio::time::timeout(Duration::from_millis(500), manager.list((None, None, None)))
                .await?;
        assert!(listed.is_empty());

        barrier.wait();
        start_task.await?.map_err(|e| e.0.detail)?;

        // Verify stopped previews cap at `MAX_RETAINED_STOPPED_PREVIEWS`.
        let fast = PreviewManager::new(Arc::new(RecordingPreviewOpener::default()));
        for i in 0..(MAX_RETAINED_STOPPED_PREVIEWS + 12) {
            fast.start(
                &f,
                &req(false),
                site.clone(),
                format!("folder:cap-{i}"),
                &[],
            )
            .await
            .map_err(|e| e.0.detail)?;
        }
        assert_eq!(
            fast.list((None, None, None)).await.len(),
            MAX_RETAINED_STOPPED_PREVIEWS
        );
        Ok(())
    }

    #[tokio::test]
    async fn static_preview_opens_path_directly_and_blocks_symlink_escape() -> TestResult {
        let tmp = TempDir::new()?;
        let site = tmp.path().join("site");
        let outside = tmp.path().join("secret.txt");
        tokio::fs::create_dir_all(&site).await?;
        tokio::fs::write(site.join("index.html"), "<h1>ok</h1>").await?;
        tokio::fs::write(&outside, "secret").await?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, site.join("escape.html"))?;

        let manager = PreviewManager::new(Arc::new(RecordingPreviewOpener::default()));
        let f = folder(&site, None, Some("index.html"));
        let (inst, _) = manager
            .start(
                &f,
                &req(true),
                site.clone(),
                "folder:fld_test".to_owned(),
                &[],
            )
            .await
            .map_err(|e| e.0.detail)?;
        let canonical = tokio::fs::canonicalize(site.join("index.html")).await?;
        assert_eq!(inst.mode, PreviewMode::StaticFiles);
        assert_eq!(inst.port, None);
        assert_eq!(inst.status, PreviewStatus::Stopped);
        assert_eq!(inst.url, format!("file://{}", canonical.display()));
        assert_eq!(manager.opened_paths(), vec![canonical.clone()]);

        let reopened = manager.open(&inst.id).await.map_err(|e| e.0.detail)?;
        assert_eq!(reopened.url, inst.url);
        assert_eq!(manager.opened_paths(), vec![canonical.clone(), canonical]);

        #[cfg(unix)]
        {
            let escape_f = folder(&site, None, Some("escape.html"));
            let err = manager
                .start(
                    &escape_f,
                    &req(true),
                    site.clone(),
                    "folder:fld_escape".to_owned(),
                    &[],
                )
                .await
                .err()
                .ok_or("expected symlink escape refusal")?;
            assert_eq!(err.0.status, 422);
            assert_eq!(err.0.fields[0].code, "invalid_preview_path");
        }
        Ok(())
    }

    #[tokio::test]
    async fn command_preview_injects_port_captures_logs_enforces_caps_and_sweeps_idle() -> TestResult
    {
        if TcpListener::bind(("127.0.0.1", 0)).is_err() {
            return Ok(());
        }
        let tmp = TempDir::new()?;
        let manager = PreviewManager::new(Arc::new(RecordingPreviewOpener::default()));
        let cmd = if cfg!(windows) {
            "echo PORT=%PORT% & ping -n 30 127.0.0.1 >NUL"
        } else {
            "printf 'PORT=%s HOST=%s\\n' \"$PORT\" \"$HOST\"; sleep 30"
        };
        let f = folder(tmp.path(), Some(cmd), Some("/app"));
        let path = ["PATH".to_owned()];

        let (first, _) = manager
            .start(
                &f,
                &req(true),
                tmp.path().to_path_buf(),
                "wt-1".to_owned(),
                &path,
            )
            .await
            .map_err(|e| e.0.detail)?;
        let port = first.port.ok_or("missing port")?;
        assert_eq!(first.url, format!("http://127.0.0.1:{port}/app"));
        // A server that does not listen keeps it starting (still counted by the caps) and the
        // browser closed.
        assert_eq!(first.status, PreviewStatus::Starting);
        assert!(manager.opened_urls().is_empty());

        let mut saw_port = false;
        for _ in 0..50 {
            if let Some(resp) = manager.get_logs(&first.id).await
                && resp.logs.contains(&format!("PORT={port}"))
            {
                saw_port = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(saw_port, "expected PORT={port} in preview logs");

        let same_wt = manager
            .start(
                &f,
                &req(false),
                tmp.path().to_path_buf(),
                "wt-1".to_owned(),
                &path,
            )
            .await
            .err()
            .ok_or("expected worktree cap error")?;
        assert_eq!(same_wt.0.status, 409);
        assert_eq!(same_wt.0.fields[0].code, "worktree_preview_cap_reached");

        for key in ["wt-2", "wt-3"] {
            manager
                .start(
                    &f,
                    &req(false),
                    tmp.path().to_path_buf(),
                    key.to_owned(),
                    &path,
                )
                .await
                .map_err(|e| e.0.detail)?;
        }
        let fourth = manager
            .start(
                &f,
                &req(false),
                tmp.path().to_path_buf(),
                "wt-4".to_owned(),
                &path,
            )
            .await
            .err()
            .ok_or("expected total cap error")?;
        assert_eq!(fourth.0.status, 409);
        assert_eq!(fourth.0.fields[0].code, "total_preview_cap_reached");

        let swept = manager
            .sweep_idle(first.last_active_utc_ms + PREVIEW_IDLE_TIMEOUT_MS)
            .await;
        assert!(swept.contains(&first.id));

        manager.stop_all().await;
        assert!(
            manager
                .list((None, None, None))
                .await
                .iter()
                .all(|p| !is_preview_active(p.status))
        );
        Ok(())
    }
}
