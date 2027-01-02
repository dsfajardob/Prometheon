use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    CliHarnessBackend, CliProviderDetector, DiscoveredModels, EnvChanges, HarnessCommandLine,
    HarnessCommandOutput, HarnessDescriptor, HarnessDetection, HarnessId, HarnessRegistry,
    LoginState, PlanWindowSample, PlatformServices, ProviderProbeBatch, now_utc_ms,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Notify,
    task::JoinSet,
};

use crate::{
    platform::{ProcessTreeGuard, native_platform_services, terminate_process_tree},
    registry::DefaultHarnessRegistry,
    runner::AbortOnDrop,
};

/// Default per-CLI `--version` probe timeout (1500 ms per SPEC-002).
pub const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1_500;
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(DEFAULT_PROBE_TIMEOUT_MS);

/// Per-CLI sign-in probe timeout (some CLIs start a private server to answer).
pub const LOGIN_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Per-CLI read-only model catalog / plan quota probe timeout.
pub const CATALOG_PROBE_TIMEOUT: Duration = Duration::from_secs(8);

const MAX_PROBE_OUTPUT_BYTES: usize = 256 * 1024;
const POST_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(100);
const POST_EXIT_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Host-native CLI harness detector with concurrent probing.
///
/// Strictly adheres to the zero-credential policy: inspects only local executable
/// binaries on `PATH` (or an injected search path list) and runs `<binary> --version`
/// without reading, storing, or forwarding any API keys or tokens. Detection results are
/// cached in a single daemon-owned cache (never here).
pub struct HostCliProviderDetector {
    registry: Arc<dyn HarnessRegistry>,
    search_paths: Option<Vec<PathBuf>>,
    probe_timeout: Duration,
    /// Decides which files run and isolates each probe's process tree.
    platform: Arc<dyn PlatformServices>,
}

impl fmt::Debug for HostCliProviderDetector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostCliProviderDetector")
            .field("search_paths", &self.search_paths)
            .field("probe_timeout", &self.probe_timeout)
            .finish()
    }
}

impl Default for HostCliProviderDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl HostCliProviderDetector {
    /// Creates a detector targeting the host process `PATH` with the default 1500 ms timeout.
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(None, DEFAULT_PROBE_TIMEOUT)
    }

    /// Creates a detector targeting the host process `PATH` backed by `registry`.
    #[must_use]
    pub fn from_registry(registry: Arc<dyn HarnessRegistry>) -> Self {
        Self::with_registry(registry, None, DEFAULT_PROBE_TIMEOUT)
    }

    /// Creates a detector with configurable search paths and probe timeout.
    ///
    /// Pass `Some(paths)` in tests to probe a deterministic temporary directory without
    /// mutating the process environment. Pass `None` to read the host `PATH` variable.
    #[must_use]
    pub fn with_options(search_paths: Option<Vec<PathBuf>>, probe_timeout: Duration) -> Self {
        Self::with_registry(
            Arc::new(DefaultHarnessRegistry::default()),
            search_paths,
            probe_timeout,
        )
    }

    /// Creates a detector backed by an explicit [`HarnessRegistry`].
    #[must_use]
    pub fn with_registry(
        registry: Arc<dyn HarnessRegistry>,
        search_paths: Option<Vec<PathBuf>>,
        probe_timeout: Duration,
    ) -> Self {
        Self {
            registry,
            search_paths,
            probe_timeout,
            platform: native_platform_services(),
        }
    }

    /// Probes through `platform` instead of this computer's own backend.
    #[must_use]
    pub fn with_platform(mut self, platform: Arc<dyn PlatformServices>) -> Self {
        self.platform = platform;
        self
    }

    fn effective_search_paths(&self) -> Vec<PathBuf> {
        match &self.search_paths {
            Some(paths) => paths.clone(),
            None => std::env::var_os("PATH")
                .map_or_else(Vec::new, |raw| std::env::split_paths(&raw).collect()),
        }
    }

    async fn probe_all(&self) -> Vec<HarnessDetection> {
        let dirs = self.effective_search_paths();
        let probe_timeout = self.probe_timeout;
        let descriptors = self.registry.descriptors();
        let total = descriptors.len();

        let mut join_set = JoinSet::new();
        for (index, desc) in descriptors.iter().cloned().enumerate() {
            let dirs_for_task = dirs.clone();
            let backend = self.registry.get(&desc.harness_id);
            let platform = Arc::clone(&self.platform);
            join_set.spawn(async move {
                let probe = Probe {
                    platform: &*platform,
                    timeout: probe_timeout,
                };
                let detected = probe_single_harness(&desc, backend, &dirs_for_task, probe).await;
                (index, detected)
            });
        }

        let mut indexed: Vec<(usize, HarnessDetection)> = Vec::with_capacity(total);
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(entry) => indexed.push(entry),
                Err(err) => {
                    tracing::warn!(error = %err, "CLI harness probe task failed");
                }
            }
        }

        indexed.sort_by_key(|(index, _)| *index);

        if indexed.len() == total {
            return indexed.into_iter().map(|(_, detected)| detected).collect();
        }

        let mut by_index: BTreeMap<usize, HarnessDetection> = indexed.into_iter().collect();
        descriptors
            .iter()
            .enumerate()
            .map(|(index, desc)| {
                by_index
                    .remove(&index)
                    .unwrap_or_else(|| missing_detection(desc))
            })
            .collect()
    }
    async fn probe_all_full(&self) -> ProviderProbeBatch {
        let dirs = self.effective_search_paths();
        let probe_timeout = self.probe_timeout;
        let descriptors = self.registry.descriptors();
        let total = descriptors.len();

        let mut join_set = JoinSet::new();
        for (index, desc) in descriptors.iter().cloned().enumerate() {
            let dirs_for_task = dirs.clone();
            let backend = self.registry.get(&desc.harness_id);
            let platform = Arc::clone(&self.platform);
            join_set.spawn(async move {
                let probe = Probe {
                    platform: &*platform,
                    timeout: probe_timeout,
                };
                let outcome =
                    probe_single_harness_full(&desc, backend, &dirs_for_task, probe).await;
                (index, outcome)
            });
        }

        let mut indexed: BTreeMap<usize, SingleProbeFull> = BTreeMap::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok((index, outcome)) => {
                    indexed.insert(index, outcome);
                }
                Err(err) => {
                    tracing::warn!(error = %err, "CLI harness full probe task failed");
                }
            }
        }

        let mut detections = Vec::with_capacity(total);
        let mut discovered_models = BTreeMap::new();
        let mut plan_windows = Vec::new();
        for (index, desc) in descriptors.iter().enumerate() {
            if let Some(outcome) = indexed.remove(&index) {
                if !outcome.discovered_models.models.is_empty() {
                    discovered_models.insert(
                        outcome.detection.harness_id.clone(),
                        outcome.discovered_models,
                    );
                }
                plan_windows.extend(outcome.plan_windows);
                detections.push(outcome.detection);
            } else {
                detections.push(missing_detection(desc));
            }
        }

        ProviderProbeBatch {
            detections,
            discovered_models,
            plan_windows,
        }
    }

    async fn probe_installed_quotas(
        &self,
        detections: &[HarnessDetection],
    ) -> Vec<(HarnessId, PlanWindowSample, i64)> {
        let mut join_set = JoinSet::new();
        for det in detections {
            if !det.installed {
                continue;
            }
            let Some(resolved_path) = det.resolved_path.clone().filter(|p| p.is_absolute()) else {
                continue;
            };
            let Some(backend) = self.registry.get(&det.harness_id) else {
                continue;
            };
            if backend.quota_probe().is_none() {
                continue;
            }
            let harness_id = det.harness_id.clone();
            let platform = Arc::clone(&self.platform);
            join_set.spawn(async move {
                let samples = probe_quota(&*platform, &*backend, &resolved_path).await;
                let read_at = now_utc_ms();
                samples
                    .into_iter()
                    .map(|sample| (harness_id.clone(), sample, read_at))
                    .collect::<Vec<_>>()
            });
        }

        let mut out = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(entries) => out.extend(entries),
                Err(err) => {
                    tracing::warn!(error = %err, "CLI harness quota probe task failed");
                }
            }
        }
        out
    }
}

#[async_trait]
impl CliProviderDetector for HostCliProviderDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        self.probe_all().await
    }

    async fn detect_full(&self) -> ProviderProbeBatch {
        self.probe_all_full().await
    }

    async fn probe_quotas(
        &self,
        detections: &[HarnessDetection],
    ) -> Vec<(HarnessId, PlanWindowSample, i64)> {
        self.probe_installed_quotas(detections).await
    }
}

struct SingleProbeFull {
    detection: HarnessDetection,
    discovered_models: DiscoveredModels,
    plan_windows: Vec<(HarnessId, PlanWindowSample, i64)>,
}

async fn probe_single_harness_full(
    desc: &HarnessDescriptor,
    backend: Option<Arc<dyn CliHarnessBackend>>,
    dirs: &[PathBuf],
    probe: Probe<'_>,
) -> SingleProbeFull {
    let Some(resolved_path) = resolve_binary_in_paths(probe.platform, &desc.binary_name, dirs)
    else {
        return SingleProbeFull {
            detection: missing_detection(desc),
            discovered_models: DiscoveredModels::default(),
            plan_windows: Vec::new(),
        };
    };

    let version_args = ["--version".to_owned()];
    let Some(output) = run_probe(probe, &resolved_path, &version_args).await else {
        return SingleProbeFull {
            detection: missing_detection(desc),
            discovered_models: DiscoveredModels::default(),
            plan_windows: Vec::new(),
        };
    };
    if output.exit_code != Some(0) {
        tracing::debug!(
            path = %resolved_path.display(),
            exit_code = ?output.exit_code,
            "CLI version probe exited with non-zero status"
        );
        return SingleProbeFull {
            detection: missing_detection(desc),
            discovered_models: DiscoveredModels::default(),
            plan_windows: Vec::new(),
        };
    }

    let (login, discovered_models, quota_samples) = match backend.as_deref() {
        Some(backend) => {
            tokio::join!(
                probe_login(probe.platform, backend, &resolved_path),
                probe_models(probe.platform, backend, &resolved_path),
                probe_quota(probe.platform, backend, &resolved_path),
            )
        }
        None => (LoginState::Unknown, DiscoveredModels::default(), Vec::new()),
    };
    let read_at = now_utc_ms();
    let plan_windows = quota_samples
        .into_iter()
        .map(|sample| (desc.harness_id.clone(), sample, read_at))
        .collect();
    SingleProbeFull {
        detection: HarnessDetection {
            harness_id: desc.harness_id.clone(),
            installed: true,
            version: extract_version_line(output.stdout.as_bytes(), output.stderr.as_bytes()),
            resolved_path: Some(resolved_path),
            login,
            checked_versions: None,
            checked_version_notice: None,
        },
        discovered_models,
        plan_windows,
    }
}

fn missing_detection(desc: &HarnessDescriptor) -> HarnessDetection {
    HarnessDetection {
        harness_id: desc.harness_id.clone(),
        installed: false,
        version: None,
        resolved_path: None,
        login: LoginState::Unknown,
        checked_versions: None,
        checked_version_notice: None,
    }
}

/// How one CLI is probed: through which platform, and for how long.
#[derive(Clone, Copy)]
struct Probe<'a> {
    platform: &'a dyn PlatformServices,
    timeout: Duration,
}

async fn probe_single_harness(
    desc: &HarnessDescriptor,
    backend: Option<Arc<dyn CliHarnessBackend>>,
    dirs: &[PathBuf],
    probe: Probe<'_>,
) -> HarnessDetection {
    let Some(resolved_path) = resolve_binary_in_paths(probe.platform, &desc.binary_name, dirs)
    else {
        return missing_detection(desc);
    };

    let version_args = ["--version".to_owned()];
    let Some(output) = run_probe(probe, &resolved_path, &version_args).await else {
        return missing_detection(desc);
    };
    if output.exit_code != Some(0) {
        tracing::debug!(
            path = %resolved_path.display(),
            exit_code = ?output.exit_code,
            "CLI version probe exited with non-zero status"
        );
        return missing_detection(desc);
    }
    let login = match backend.as_deref() {
        Some(backend) => probe_login(probe.platform, backend, &resolved_path).await,
        None => LoginState::Unknown,
    };
    HarnessDetection {
        harness_id: desc.harness_id.clone(),
        installed: true,
        version: extract_version_line(output.stdout.as_bytes(), output.stderr.as_bytes()),
        resolved_path: Some(resolved_path),
        login,
        checked_versions: None,
        checked_version_notice: None,
    }
}

/// Runs the class's sign-in probe and lets the class read its answer. The output is dropped
/// right after: no account detail is logged or kept (zero-credential policy).
async fn probe_login(
    platform: &dyn PlatformServices,
    backend: &dyn CliHarnessBackend,
    resolved_path: &Path,
) -> LoginState {
    let Some(command) = backend.login_probe() else {
        return LoginState::Unknown;
    };
    let probe = Probe {
        platform,
        timeout: LOGIN_PROBE_TIMEOUT,
    };
    match run_probe(probe, resolved_path, &command.args).await {
        Some(output) => backend.parse_login_probe(&output),
        None => LoginState::Unknown,
    }
}

async fn probe_models(
    platform: &dyn PlatformServices,
    backend: &dyn CliHarnessBackend,
    resolved_path: &Path,
) -> DiscoveredModels {
    let Some(command) = backend.models_probe() else {
        return DiscoveredModels::default();
    };
    let probe = Probe {
        platform,
        timeout: CATALOG_PROBE_TIMEOUT,
    };
    let clean_env = backend.clean_run_env();
    let stop_predicate = |stdout: &str| {
        let partial = HarnessCommandOutput {
            exit_code: Some(0),
            timed_out: false,
            stdout: stdout.to_owned(),
            stderr: String::new(),
        };
        !backend.parse_models_probe(&partial).models.is_empty()
    };
    let stop_when: Option<&(dyn Fn(&str) -> bool + Send + Sync)> =
        command.stdin.as_ref().map(|_| &stop_predicate as _);
    match run_probe_command(probe, resolved_path, &command, &clean_env, stop_when).await {
        Some(output) => backend.parse_models_probe(&output),
        None => DiscoveredModels::default(),
    }
}

async fn probe_quota(
    platform: &dyn PlatformServices,
    backend: &dyn CliHarnessBackend,
    resolved_path: &Path,
) -> Vec<PlanWindowSample> {
    let Some(command) = backend.quota_probe() else {
        return Vec::new();
    };
    let probe = Probe {
        platform,
        timeout: CATALOG_PROBE_TIMEOUT,
    };
    let clean_env = backend.clean_run_env();
    let stop_predicate = |stdout: &str| {
        let partial = HarnessCommandOutput {
            exit_code: Some(0),
            timed_out: false,
            stdout: stdout.to_owned(),
            stderr: String::new(),
        };
        !backend.parse_quota_probe(&partial).is_empty()
    };
    let stop_when: Option<&(dyn Fn(&str) -> bool + Send + Sync)> =
        command.stdin.as_ref().map(|_| &stop_predicate as _);
    match run_probe_command(probe, resolved_path, &command, &clean_env, stop_when).await {
        Some(output) => backend.parse_quota_probe(&output),
        None => Vec::new(),
    }
}

/// Returns candidate filenames for `binary_name` on the given OS family.
#[must_use]
fn candidate_filenames(binary_name: &str, is_windows: bool) -> Vec<String> {
    if is_windows {
        vec![
            format!("{binary_name}.exe"),
            format!("{binary_name}.cmd"),
            format!("{binary_name}.bat"),
            binary_name.to_owned(),
        ]
    } else {
        vec![binary_name.to_owned()]
    }
}

fn resolve_binary_in_paths(
    platform: &dyn PlatformServices,
    binary_name: &str,
    dirs: &[PathBuf],
) -> Option<PathBuf> {
    let candidates = candidate_filenames(binary_name, cfg!(windows));

    // A relative folder (`.` or `bin` on PATH) would give a path that means something else in
    // each run's folder, and a run only ever starts a CLI from an absolute path.
    for dir in dirs.iter().filter(|dir| dir.is_absolute()) {
        for filename in &candidates {
            let candidate = dir.join(filename);
            if platform.is_executable(&candidate).unwrap_or(false) {
                return Some(candidate);
            }
        }
    }

    None
}

async fn read_bounded<R>(
    reader: Option<R>,
    max_bytes: usize,
    collected: Arc<std::sync::Mutex<Vec<u8>>>,
    notify: Option<Arc<Notify>>,
) where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return;
    };
    let mut chunk = [0_u8; 4096];

    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => {
                let mut slot = match collected.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let remaining = max_bytes.saturating_sub(slot.len());
                if remaining > 0 {
                    let to_copy = bytes_read.min(remaining);
                    if let Some(slice) = chunk.get(..to_copy) {
                        slot.extend_from_slice(slice);
                    }
                }
                drop(slot);
                if let Some(ref wake) = notify {
                    wake.notify_one();
                }
            }
        }
    }
}

fn apply_probe_env(cmd: &mut Command, changes: &EnvChanges) {
    for key in &changes.remove {
        if !key.is_empty() && !key.contains('=') && !key.contains('\0') {
            cmd.env_remove(key);
        }
    }
    for (key, value) in &changes.set {
        if !key.is_empty() && !key.contains('=') && !key.contains('\0') {
            cmd.env(key, value);
        }
    }
}

async fn join_reader_slot(slot: &mut Option<tokio::task::JoinHandle<()>>) {
    if let Some(handle) = slot.as_mut() {
        let _ = handle.await;
        *slot = None;
    }
}

/// Runs `<resolved_path> <args>` with closed stdin, a strict wall-clock timeout and orphan-free
/// cleanup. Returns `None` when spawning fails or the probe times out.
async fn run_probe(
    probe: Probe<'_>,
    resolved_path: &Path,
    args: &[String],
) -> Option<HarnessCommandOutput> {
    let cmd_line = HarnessCommandLine {
        program: resolved_path.to_string_lossy().into_owned(),
        args: args.to_vec(),
        ..HarnessCommandLine::default()
    };
    run_probe_command(
        probe,
        resolved_path,
        &cmd_line,
        &EnvChanges::default(),
        None,
    )
    .await
}

/// Runs a read-only probe command with optional piped stdin (for stdio JSON-RPC / stream-json
/// handshakes), early-stop predicate, bounded output capture, strict wall-clock timeout, and
/// orphan-free process-tree teardown.
async fn run_probe_command(
    probe: Probe<'_>,
    resolved_path: &Path,
    cmd_line: &HarnessCommandLine,
    clean_env: &EnvChanges,
    stop_when: Option<&(dyn Fn(&str) -> bool + Send + Sync)>,
) -> Option<HarnessCommandOutput> {
    let probe_timeout = probe.timeout;
    let mut cmd = Command::new(resolved_path);
    cmd.args(&cmd_line.args)
        .current_dir(std::env::temp_dir())
        .stdin(if cmd_line.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_probe_env(&mut cmd, clean_env);
    apply_probe_env(&mut cmd, &cmd_line.env);
    probe.platform.isolate(cmd.as_std_mut());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::debug!(
                path = %resolved_path.display(),
                error = %err,
                "failed to spawn CLI binary during probe"
            );
            return None;
        }
    };

    let mut guard = ProcessTreeGuard::attach(&child).ok();
    let mut stdin_pipe = child.stdin.take();
    if let (Some(payload), Some(pipe)) = (cmd_line.stdin.as_deref(), stdin_pipe.as_mut()) {
        let _ = pipe.write_all(payload.as_bytes()).await;
        let _ = pipe.flush().await;
    }

    let stdout_buf = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let stderr_buf = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let stdout_notify = stop_when.map(|_| Arc::new(Notify::new()));
    let stdout_task = tokio::spawn(read_bounded(
        child.stdout.take(),
        MAX_PROBE_OUTPUT_BYTES,
        Arc::clone(&stdout_buf),
        stdout_notify.clone(),
    ));
    let stderr_task = tokio::spawn(read_bounded(
        child.stderr.take(),
        MAX_PROBE_OUTPUT_BYTES,
        Arc::clone(&stderr_buf),
        None,
    ));
    let abort_readers =
        AbortOnDrop::from_handles([stdout_task.abort_handle(), stderr_task.abort_handle()]);
    let mut stdout_slot = Some(stdout_task);
    let mut stderr_slot = Some(stderr_task);

    enum WaitResult {
        Exited(std::io::Result<std::process::ExitStatus>),
        EarlyStopped,
    }

    let wait_outcome = tokio::time::timeout(probe_timeout, async {
        match (stop_when, stdout_notify.as_ref()) {
            (Some(predicate), Some(notify)) => loop {
                let matched = {
                    let bytes = match stdout_buf.lock() {
                        Ok(slot) => slot.clone(),
                        Err(poisoned) => poisoned.into_inner().clone(),
                    };
                    let text = String::from_utf8_lossy(&bytes);
                    predicate(&text)
                };
                if matched {
                    return WaitResult::EarlyStopped;
                }
                tokio::select! {
                    status = child.wait() => return WaitResult::Exited(status),
                    () = notify.notified() => {}
                }
            },
            _ => WaitResult::Exited(child.wait().await),
        }
    })
    .await;

    drop(stdin_pipe);

    match wait_outcome {
        Ok(WaitResult::EarlyStopped) => {
            if let Some(ref mut process_guard) = guard {
                terminate_process_tree(&mut child, process_guard, 0).await;
            } else {
                let _ = child.kill().await;
                let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, child.wait()).await;
            }
            let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, async {
                tokio::join!(
                    join_reader_slot(&mut stdout_slot),
                    join_reader_slot(&mut stderr_slot),
                );
            })
            .await;
            abort_readers.abort_all();
            let stdout_bytes = match stdout_buf.lock() {
                Ok(mut slot) => std::mem::take(&mut *slot),
                Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
            };
            let stderr_bytes = match stderr_buf.lock() {
                Ok(mut slot) => std::mem::take(&mut *slot),
                Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
            };
            Some(HarnessCommandOutput {
                exit_code: Some(0),
                timed_out: false,
                stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
                stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
            })
        }
        Ok(WaitResult::Exited(Ok(status))) => {
            let drained = tokio::time::timeout(POST_EXIT_DRAIN_TIMEOUT, async {
                tokio::join!(
                    join_reader_slot(&mut stdout_slot),
                    join_reader_slot(&mut stderr_slot),
                );
            })
            .await
            .is_ok();
            if drained {
                if let Some(ref mut process_guard) = guard {
                    process_guard.disarm();
                }
            } else {
                tracing::debug!(
                    path = %resolved_path.display(),
                    "CLI probe exited while descendants still held stdio open; terminating process tree"
                );
                if let Some(ref mut process_guard) = guard {
                    terminate_process_tree(&mut child, process_guard, 0).await;
                }
                let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, async {
                    tokio::join!(
                        join_reader_slot(&mut stdout_slot),
                        join_reader_slot(&mut stderr_slot),
                    );
                })
                .await;
                abort_readers.abort_all();
            }
            let stdout_bytes = match stdout_buf.lock() {
                Ok(mut slot) => std::mem::take(&mut *slot),
                Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
            };
            let stderr_bytes = match stderr_buf.lock() {
                Ok(mut slot) => std::mem::take(&mut *slot),
                Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
            };
            Some(HarnessCommandOutput {
                exit_code: status.code(),
                timed_out: false,
                stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
                stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
            })
        }
        Ok(WaitResult::Exited(Err(err))) => {
            if let Some(ref mut process_guard) = guard {
                terminate_process_tree(&mut child, process_guard, 0).await;
            }
            abort_readers.abort_all();
            tracing::debug!(
                path = %resolved_path.display(),
                error = %err,
                "failed while waiting on CLI probe"
            );
            None
        }
        Err(_elapsed) => {
            tracing::debug!(
                path = %resolved_path.display(),
                timeout_ms = probe_timeout.as_millis(),
                "CLI probe timed out; terminating process tree"
            );
            if let Some(ref mut process_guard) = guard {
                terminate_process_tree(&mut child, process_guard, 0).await;
            } else {
                let _ = child.kill().await;
                let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, child.wait()).await;
            }
            abort_readers.abort_all();
            let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, async {
                tokio::join!(
                    join_reader_slot(&mut stdout_slot),
                    join_reader_slot(&mut stderr_slot),
                );
            })
            .await;
            None
        }
    }
}

/// Pure comparison of a detected CLI version with the versions its harness class was checked
/// with (`checked_versions` of the descriptor: comma-separated entries, each a bare version
/// that matches by prefix or space-separated `>=`/`>`/`<=`/`<`/`=` bounds that must all hold).
/// Fills `checked_versions` and, for an installed CLI that matches none, a notice. The notice
/// never blocks a run.
#[must_use]
pub fn with_checked_version_notice(
    descriptor: &HarnessDescriptor,
    mut detection: HarnessDetection,
) -> HarnessDetection {
    let checked: Vec<String> = descriptor
        .checked_versions
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect();
    let name = &descriptor.display_name;
    let detected = detection.version.as_deref().and_then(parse_version);
    detection.checked_version_notice = match (detection.installed, &detected) {
        (false, _) => None,
        (true, _) if checked.is_empty() => Some(format!(
            "{name} has not been checked with any version yet, so its flags are unconfirmed. Runs still start."
        )),
        (true, None) => Some(format!(
            "Could not read the {name} version; this app was checked with {}. Runs still start.",
            checked.join(", ")
        )),
        (true, Some(version)) if checked.iter().any(|entry| version_matches(version, entry)) => {
            None
        }
        (true, Some(_)) => Some(format!(
            "{name} {} has not been checked with this app (checked: {}). Runs still start, but flags or output may differ.",
            detection.version.as_deref().unwrap_or_default(),
            checked.join(", ")
        )),
    };
    detection.checked_versions = (!checked.is_empty()).then_some(checked);
    detection
}

/// The first dotted number in `text` (`claude 2.1.0-fake` gives `[2, 1, 0]`).
fn parse_version(text: &str) -> Option<Vec<u64>> {
    let start = text.find(|ch: char| ch.is_ascii_digit())?;
    let digits: String = text
        .get(start..)?
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect();
    digits
        .split('.')
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok())
        .collect()
}

fn compare_versions(left: &[u64], right: &[u64]) -> std::cmp::Ordering {
    let len = left.len().max(right.len());
    (0..len)
        .map(|index| {
            let lhs = left.get(index).copied().unwrap_or(0);
            let rhs = right.get(index).copied().unwrap_or(0);
            lhs.cmp(&rhs)
        })
        .find(|ordering| ordering.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

fn version_matches(version: &[u64], entry: &str) -> bool {
    entry.split_whitespace().all(|bound| {
        let operator_len = bound
            .find(|ch: char| ch.is_ascii_digit())
            .unwrap_or(bound.len());
        let (operator, rest) = bound.split_at(operator_len);
        let Some(target) = parse_version(rest) else {
            return false;
        };
        let ordering = compare_versions(version, &target);
        match operator {
            ">=" => ordering.is_ge(),
            ">" => ordering.is_gt(),
            "<=" => ordering.is_le(),
            "<" => ordering.is_lt(),
            "=" => ordering.is_eq(),
            "" => version.get(..target.len()) == Some(target.as_slice()),
            _ => false,
        }
    })
}

/// Pure extractor that returns the first non-empty trimmed line from `stdout`,
/// falling back to `stderr` when `stdout` contains no non-empty lines.
#[must_use]
pub fn extract_version_line(stdout: &[u8], stderr: &[u8]) -> Option<String> {
    first_non_empty_line(stdout).or_else(|| first_non_empty_line(stderr))
}

fn first_non_empty_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_first_non_empty_trimmed_version_line_with_stderr_fallback() {
        assert_eq!(
            extract_version_line(b"\n  \r\n  claude 2.1.0-fake  \nsecond line\n", b"ignored"),
            Some("claude 2.1.0-fake".to_owned())
        );
        assert_eq!(
            extract_version_line(b"   \n\t\n", b"\n  codex 0.114.0-fake \r\nmore\n"),
            Some("codex 0.114.0-fake".to_owned())
        );
        assert_eq!(extract_version_line(b"", b"   \n"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_is_found_only_in_absolute_folders() {
        // The fixture's folder, relative to this crate's folder (the test's working folder).
        let relative = PathBuf::from("../../tests/fixtures");
        let absolute = std::fs::canonicalize(&relative).unwrap_or_default();
        assert!(absolute.join("fake-harness").is_file());
        let native = native_platform_services();
        assert_eq!(
            resolve_binary_in_paths(&*native, "fake-harness", std::slice::from_ref(&relative)),
            None
        );
        assert_eq!(
            resolve_binary_in_paths(&*native, "fake-harness", &[relative, absolute.clone()]),
            Some(absolute.join("fake-harness"))
        );
    }

    #[test]
    fn builds_platform_candidate_filenames() {
        assert_eq!(candidate_filenames("claude", false), vec!["claude"]);
        assert_eq!(
            candidate_filenames("claude", true),
            vec!["claude.exe", "claude.cmd", "claude.bat", "claude"]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_probe_terminates_descendants_on_timeout_and_bounds_post_exit_pipe_drain()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir()?;
        let pid_file = dir.path().join("grandchild.pid");
        let hanging_script = dir.path().join("hanging-probe");
        std::fs::write(
            &hanging_script,
            format!(
                "#!/bin/sh\nsleep 60 &\necho $! > '{}'\nwait\n",
                pid_file.display()
            ),
        )?;
        std::fs::set_permissions(&hanging_script, std::fs::Permissions::from_mode(0o755))?;

        let platform = native_platform_services();
        let probe = Probe {
            platform: platform.as_ref(),
            timeout: Duration::from_millis(200),
        };
        let timed_out = run_probe(probe, &hanging_script, &["--version".to_owned()]).await;
        assert!(timed_out.is_none());
        if let Ok(raw) = std::fs::read_to_string(&pid_file)
            && let Ok(gpid) = raw.trim().parse::<u32>()
        {
            assert!(
                !crate::platform::is_process_alive(gpid),
                "descendant pid {gpid} survived timed-out probe"
            );
        }

        // Script exits 0 after printing version while a background child keeps stdout open.
        let pid_file2 = dir.path().join("lingering.pid");
        let lingering_script = dir.path().join("lingering-probe");
        std::fs::write(
            &lingering_script,
            format!(
                "#!/bin/sh\necho 'fake 1.2.3'\nsleep 60 &\necho $! > '{}'\nexit 0\n",
                pid_file2.display()
            ),
        )?;
        std::fs::set_permissions(&lingering_script, std::fs::Permissions::from_mode(0o755))?;

        let probe_long = Probe {
            platform: platform.as_ref(),
            timeout: Duration::from_secs(5),
        };
        let started = std::time::Instant::now();
        let out = run_probe(probe_long, &lingering_script, &["--version".to_owned()]).await;
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "post-exit pipe drain did not bound lingering descendant"
        );
        let Some(out) = out else {
            return Err(
                "expected probe output to be preserved after lingering-descendant cutoff".into(),
            );
        };
        assert_eq!(out.exit_code, Some(0));
        assert!(
            out.stdout.contains("fake 1.2.3"),
            "expected captured probe stdout to include 'fake 1.2.3', got {:?}",
            out.stdout
        );
        if let Ok(raw) = std::fs::read_to_string(&pid_file2)
            && let Ok(gpid) = raw.trim().parse::<u32>()
        {
            assert!(
                !crate::platform::is_process_alive(gpid),
                "lingering pipe holder pid {gpid} survived probe drain cutoff"
            );
        }
        Ok(())
    }
}
