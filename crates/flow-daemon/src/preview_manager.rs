//! Preview process lifecycle manager, direct static opener, and OS browser opener (FTR-PREVIEW).

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::{collections::BTreeMap, ffi::OsStr, net::TcpListener, process::Stdio, time::Duration};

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
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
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
fn spawn_open(t: &OsStr) -> ContractResult<()> {
    check_arg(t)?;
    let (bin, pre): (&str, &[&str]) = match std::env::consts::OS {
        "macos" => ("open", &[]),
        "linux" => ("xdg-open", &[]),
        "windows" => ("rundll32", &["url.dll,FileProtocolHandler"]),
        _ => return Err(ContractError::Other("OS opener unsupported".into())),
    };
    let (mut c, null) = (std::process::Command::new(bin), Stdio::null);
    c.args(pre).arg(t);
    c.stdin(null()).stdout(null()).stderr(null());
    c.spawn().map_err(|e| ContractError::Other(e.to_string()))?;
    Ok(())
}

#[derive(Debug, Default)]
pub struct HostPreviewOpener;
impl PreviewOpener for HostPreviewOpener {
    fn open_url(&self, url: &str) -> ContractResult<()> {
        check_url(url)?;
        spawn_open(OsStr::new(url))
    }
    fn open_path(&self, path: &Path) -> ContractResult<()> {
        spawn_open(path.as_os_str())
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
}

struct PreviewEntry {
    instance: PreviewInstance,
    logs: Arc<StdMutex<Vec<u8>>>,
    static_target: Option<(PathBuf, Option<String>)>,
    stop_tx: Option<oneshot::Sender<()>>,
    done_rx: Option<watch::Receiver<bool>>,
}
/// Manages active command preview process trees and direct static folder previews.
pub struct PreviewManager {
    opener: Arc<dyn PreviewOpener>,
    entries: Arc<Mutex<BTreeMap<String, PreviewEntry>>>,
}

impl PreviewManager {
    pub fn new(opener: Arc<dyn PreviewOpener>) -> Self {
        let entries = Arc::default();
        Self { opener, entries }
    }
    pub fn opened_urls(&self) -> Vec<String> {
        self.opener.recorded_urls()
    }
    pub fn opened_paths(&self) -> Vec<PathBuf> {
        self.opener.recorded_paths()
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
        let logs = String::from_utf8_lossy(&lock(&e.logs)).into_owned();
        Some(PreviewLogResponse {
            preview: e.instance.clone(),
            logs,
        })
    }
    /// Returns `(instance, record_first_start_warning)`. A preview command starts from an empty
    /// environment and inherits only the daemon's variables named in `env` (what the project's
    /// `preview` rules pass, [`preview_env`]), then `PORT` and `HOST`.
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
            logs: Arc::new(StdMutex::new(Vec::new())),
            static_target: None,
            stop_tx: None,
            done_rx: None,
        };
        match dec {
            PreviewStartDecision::StaticFiles { relative_path } => {
                let canon = resolve_static(&dir, relative_path.as_deref()).await?;
                if open_now {
                    self.opener.open_path(&canon).map_err(io_err)?;
                }
                entry.instance.url = format!("file://{}", canon.display());
                entry.static_target = Some((dir, relative_path));
                let inst = entry.instance.clone();
                map.insert(id, entry);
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
                    if let Some(e) = entries.lock().await.get_mut(&wid) {
                        let (code, i) = (st.and_then(|s| s.code()), &mut e.instance);
                        (i.exit_code, e.stop_tx) = (code, None);
                        i.status = if stopped || code == Some(0) {
                            PreviewStatus::Stopped
                        } else {
                            i.error.get_or_insert_with(|| format!("exited ({code:?})"));
                            PreviewStatus::Failed
                        };
                    }
                    let _ = done_tx.send(true);
                });
                let i = &mut entry.instance;
                (i.url, i.port) = (url.clone(), Some(port));
                (i.mode, i.status) = (PreviewMode::Command, PreviewStatus::Running);
                (entry.stop_tx, entry.done_rx) = (Some(tx), Some(rx));
                let inst = entry.instance.clone();
                map.insert(id.clone(), entry);
                drop(map);
                if open_now && let Err(e) = self.opener.open_url(&url) {
                    let _ = self.stop(&id).await;
                    return Err(io_err(e));
                }
                Ok((inst, warn))
            }
        }
    }
    pub async fn open(&self, id: &str) -> Result<PreviewInstance, Spec002ApiError> {
        let static_t = {
            let mut m = self.entries.lock().await;
            let e = m.get_mut(id).ok_or_else(|| nf("Preview", &id))?;
            match e.instance.mode {
                PreviewMode::Command => {
                    if !is_preview_active(e.instance.status) {
                        let (c, msg) = (StatusCode::CONFLICT, format!("Preview '{id}' inactive"));
                        return Err(field_err(c, "status", "preview_not_active", msg));
                    }
                    self.opener.open_url(&e.instance.url).map_err(io_err)?;
                    e.instance.last_active_utc_ms = now_utc_ms();
                    return Ok(e.instance.clone());
                }
                PreviewMode::StaticFiles => e.static_target.clone(),
            }
        };
        let bad = || map_preview_refusal(PreviewRefusal::InvalidPreviewPath);
        let (d, r) = static_t.ok_or_else(bad)?;
        let c = resolve_static(&d, r.as_deref()).await?;
        self.opener.open_path(&c).map_err(io_err)?;
        let mut m = self.entries.lock().await;
        let e = m.get_mut(id).ok_or_else(|| nf("Preview", &id))?;
        (e.instance.last_active_utc_ms, e.instance.url) =
            (now_utc_ms(), format!("file://{}", c.display()));
        Ok(e.instance.clone())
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

async fn read_logs(stdout: Option<ChildStdout>, logs: Arc<StdMutex<Vec<u8>>>) {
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
fn append_logs(buf: &mut Vec<u8>, chunk: &[u8]) {
    buf.extend_from_slice(chunk);
    if let Some(over) = buf.len().checked_sub(MAX_PREVIEW_LOG_BYTES) {
        buf.drain(..over);
    }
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
        let mut buf = Vec::new();
        append_logs(&mut buf, &vec![b'a'; MAX_PREVIEW_LOG_BYTES]);
        append_logs(&mut buf, b"tail-marker");
        let text = String::from_utf8_lossy(&buf);
        assert_eq!(text.len(), MAX_PREVIEW_LOG_BYTES);
        assert!(text.ends_with("tail-marker"));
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
        assert_eq!(manager.opened_urls(), vec![first.url.clone()]);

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
