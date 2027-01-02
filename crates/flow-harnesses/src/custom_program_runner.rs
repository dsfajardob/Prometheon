use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use flow_contracts::{ContractError, LogStream, NodeId, RawLogChunk, now_utc_ms};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

use crate::{
    platform::{ProcessTreeGuard, configure_process_group},
    runner::{AbortOnDrop, DEFAULT_GRACE_PERIOD_MS, cleanup_process_group_and_drain},
};

/// Embedded zero-dependency Python 3 helper module shipped for custom-program agents.
pub const FACTORY_AGENT_PY: &str = include_str!("../assets/factory_agent.py");

/// Maximum bytes retained in memory per stream (stdout and stderr) for a custom program run.
pub const MAX_CUSTOM_PROGRAM_STREAM_BYTES: usize = 1024 * 1024;

/// Default wall-clock timeout for [`prepare_custom_program`].
pub const DEFAULT_PREPARE_TIMEOUT: Duration = Duration::from_secs(120);

const OS_BASELINE_ENV_CSV: &str = "PATH,HOME,TMPDIR,TEMP,TMP,USER,LOGNAME,LANG,LC_ALL,LC_CTYPE,SYSTEMROOT,SYSTEMDRIVE,WINDIR,COMSPEC,PATHEXT,USERPROFILE,APPDATA,LOCALAPPDATA";
const RUNTIME_TOOL_ENV_CSV: &str =
    "SSL_CERT_FILE,SSL_CERT_DIR,XDG_CACHE_HOME,XDG_DATA_HOME,VIRTUAL_ENV,PYTHONPATH";

/// Invocation mode passed to a custom-program agent over JSON stdin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomInvocationKind {
    #[default]
    Work,
    Consult,
}

/// Workspace, working directory, and isolated scratch paths provided on stdin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProgramPaths {
    pub workspace_root: PathBuf,
    pub working_dir: PathBuf,
    pub scratch_dir: PathBuf,
}

/// Single JSON document serialized to child stdin (zero-credential: never store secret values).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomProgramStdinPayload {
    pub kind: CustomInvocationKind,
    pub run_key: String,
    #[serde(default)]
    pub turn_id: Option<String>,
    pub iteration: u32,
    pub prompt: String,
    pub system_prompt: String,
    pub inputs: Value,
    pub paths: CustomProgramPaths,
    #[serde(default)]
    pub model: Option<String>,
    /// The address of the user's local model server when `model` is one of its models. An
    /// address only: the program gets no key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model_server_url: Option<String>,
}

impl CustomProgramStdinPayload {
    /// Enforces protocol invariants on the stdin payload before launch.
    #[must_use]
    pub fn normalized(self) -> Self {
        self
    }
}

/// Execution parameters for [`CustomProgramRunner::run`].
#[derive(Clone, Debug, PartialEq)]
pub struct CustomProgramRequest {
    pub node_id: NodeId,
    pub source_path: PathBuf,
    /// Every variable the program inherits, by name: what the daemon's filter passed of its
    /// declared names and its basics ([`custom_program_basic_env_names`]).
    pub declared_env_names: Vec<String>,
    pub timeout: Duration,
    pub payload: CustomProgramStdinPayload,
}

/// Raw process outcome returned by [`CustomProgramRunner::run`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProgramRawOutcome {
    pub exit_code: i32,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

/// Structured outcome returned by [`prepare_custom_program`] / [`CustomProgramRunner::prepare`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProgramPrepareReport {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stderr: String,
}

/// Typed errors raised while validating or spawning a custom Python program via `uv`.
#[derive(Debug, Error)]
pub enum CustomProgramError {
    #[error("custom program execution cancelled")]
    Cancelled,
    #[error("custom program source '{path}' does not exist or is not a file")]
    SourceNotFound { path: PathBuf },
    #[error("invalid custom program path '{path}'")]
    InvalidSourcePath { path: String },
    #[error("invalid environment variable name '{name}'")]
    InvalidEnvVarName { name: String },
    #[error("failed to serialize custom program stdin payload: {0}")]
    SerializePayload(#[source] serde_json::Error),
    #[error("failed to spawn uv binary '{binary}': {source}")]
    Spawn {
        binary: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to attach OS process-tree guard: {0}")]
    ProcessGuard(#[source] std::io::Error),
    #[error("custom program I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<CustomProgramError> for ContractError {
    fn from(value: CustomProgramError) -> Self {
        match value {
            CustomProgramError::Cancelled => Self::Cancelled,
            CustomProgramError::SourceNotFound { .. }
            | CustomProgramError::InvalidSourcePath { .. }
            | CustomProgramError::InvalidEnvVarName { .. }
            | CustomProgramError::SerializePayload(_) => Self::InvalidInput(value.to_string()),
            CustomProgramError::Spawn { .. } | CustomProgramError::ProcessGuard(_) => {
                Self::Harness(value.to_string())
            }
            CustomProgramError::Io(err) => Self::Io(err),
        }
    }
}

/// Returns `true` when `source` contains an inline PEP 723 `# /// script` metadata block.
#[must_use]
pub fn has_pep723_script_metadata(source: &str) -> bool {
    let mut in_block = false;
    for raw_line in source.lines() {
        let line = raw_line.trim_end();
        if !in_block {
            in_block = line == "# /// script";
        } else if line == "# ///" {
            return true;
        } else if !line.starts_with('#') {
            in_block = false;
        }
    }
    false
}

fn validate_env_names(names: &[String]) -> Result<(), CustomProgramError> {
    for name in names {
        if name.is_empty() || name.trim() != name || name.contains('=') || name.contains('\0') {
            return Err(CustomProgramError::InvalidEnvVarName { name: name.clone() });
        }
    }
    Ok(())
}

fn validate_source_path(path: &Path) -> Result<(), CustomProgramError> {
    let raw = path.to_string_lossy();
    if path.as_os_str().is_empty() || raw.starts_with('-') || raw.contains('\0') {
        return Err(CustomProgramError::InvalidSourcePath {
            path: raw.into_owned(),
        });
    }
    Ok(())
}

/// Plain OS essentials a child process needs (paths, user, locale, Windows system folders):
/// no tool prefix, so no tool's credential variables. What a plugin server inherits.
#[must_use]
pub fn is_os_baseline_env(name: &str) -> bool {
    OS_BASELINE_ENV_CSV
        .split(',')
        .any(|key| name.eq_ignore_ascii_case(key))
}

/// The OS baseline variable NAMES (never values) `is_os_baseline_env` accepts.
pub fn os_baseline_env_names() -> impl Iterator<Item = &'static str> {
    OS_BASELINE_ENV_CSV.split(',')
}

/// The OS essentials plus the Python/uv runtime variables a custom program needs.
fn is_baseline_runtime_env(name: &str) -> bool {
    is_os_baseline_env(name)
        || name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("UV_"))
        || RUNTIME_TOOL_ENV_CSV
            .split(',')
            .any(|key| name.eq_ignore_ascii_case(key))
}

/// The names of this process's variables a custom program needs to start: the OS essentials,
/// every `UV_*` name and the Python tool names. The daemon's environment filter decides each.
#[must_use]
pub fn custom_program_basic_env_names() -> Vec<String> {
    (std::env::vars_os().filter_map(|(name, _)| name.into_string().ok()))
        .filter(|name| is_baseline_runtime_env(name))
        .collect()
}

/// Exactly the names in `inherit` (a run: what the daemon's filter passed), or with `None` (a
/// dependency install) the basics, then the scratch folder (zero-credential: never store values).
fn apply_filtered_env(cmd: &mut Command, inherit: Option<&[String]>, scratch_dir: Option<&Path>) {
    cmd.env_clear();
    let basics = inherit.is_none().then(custom_program_basic_env_names);
    for name in inherit.or(basics.as_deref()).unwrap_or_default() {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    if let Some(scratch) = scratch_dir {
        cmd.env("TMPDIR", scratch)
            .env("TEMP", scratch)
            .env("TMP", scratch);
    }
}

fn os_vec(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

fn take_captured_string(capture: &Mutex<Vec<u8>>) -> String {
    let bytes = match capture.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn drain_bounded_stream<R>(
    reader: Option<R>,
    capture: Arc<Mutex<Vec<u8>>>,
    max_bytes: usize,
    live_stderr: Option<(NodeId, mpsc::Sender<RawLogChunk>)>,
) where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return;
    };
    let mut buf = [0_u8; 4096];
    while let Ok(bytes_read) = reader.read(&mut buf).await {
        let Some(slice) = buf.get(..bytes_read).filter(|s| !s.is_empty()) else {
            break;
        };
        {
            let mut guard = match capture.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let keep = slice.len().min(max_bytes.saturating_sub(guard.len()));
            if let Some(kept) = slice.get(..keep).filter(|s| !s.is_empty()) {
                guard.extend_from_slice(kept);
            }
        }
        if let Some((node_id, log_tx)) = &live_stderr {
            let _ = log_tx
                .send(RawLogChunk {
                    node_id: node_id.clone(),
                    stream: LogStream::Stderr,
                    bytes: slice.to_vec(),
                    timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
                })
                .await;
        }
    }
}

struct ExecSpec<'a> {
    args: &'a [OsString],
    working_dir: &'a Path,
    inherit: Option<&'a [String]>,
    scratch_dir: Option<&'a Path>,
    stdin_bytes: Option<Vec<u8>>,
    live_stderr: Option<(NodeId, mpsc::Sender<RawLogChunk>)>,
    timeout: Duration,
}

struct ExecOutcome {
    exit_code: Option<i32>,
    timed_out: bool,
    stdout: String,
    stderr: String,
    duration_ms: u64,
}

/// Host-native runner executing Python custom-program agents via `<uv_bin> run <source_path>`.
#[derive(Clone, Debug)]
pub struct CustomProgramRunner {
    uv_bin: PathBuf,
    grace_period_ms: u64,
}

impl Default for CustomProgramRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl CustomProgramRunner {
    #[must_use]
    pub fn new() -> Self {
        Self::with_uv_bin("uv")
    }

    #[must_use]
    pub fn with_uv_bin(uv_bin: impl Into<PathBuf>) -> Self {
        Self {
            uv_bin: uv_bin.into(),
            grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
        }
    }

    #[must_use]
    pub const fn with_grace_period_ms(mut self, grace_period_ms: u64) -> Self {
        self.grace_period_ms = grace_period_ms;
        self
    }

    async fn exec_uv_process(
        &self,
        spec: ExecSpec<'_>,
        cancel: &CancellationToken,
    ) -> Result<ExecOutcome, CustomProgramError> {
        if cancel.is_cancelled() {
            return Err(CustomProgramError::Cancelled);
        }

        let stdin_cfg = if spec.stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        let mut cmd = Command::new(&self.uv_bin);
        cmd.args(spec.args)
            .current_dir(spec.working_dir)
            .stdin(stdin_cfg)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        apply_filtered_env(&mut cmd, spec.inherit, spec.scratch_dir);
        configure_process_group(&mut cmd);

        let started = Instant::now();
        let mut child = cmd.spawn().map_err(|source| CustomProgramError::Spawn {
            binary: self.uv_bin.display().to_string(),
            source,
        })?;
        let mut guard =
            ProcessTreeGuard::attach(&child).map_err(CustomProgramError::ProcessGuard)?;

        let stdin_task = child
            .stdin
            .take()
            .zip(spec.stdin_bytes)
            .map(|(mut pipe, payload)| {
                tokio::spawn(async move {
                    let _ = pipe.write_all(&payload).await;
                    let _ = pipe.shutdown().await;
                })
            });

        let stdout_capture = Arc::new(Mutex::new(Vec::new()));
        let stderr_capture = Arc::new(Mutex::new(Vec::new()));
        let stdout_task = Some(tokio::spawn(drain_bounded_stream(
            child.stdout.take(),
            Arc::clone(&stdout_capture),
            MAX_CUSTOM_PROGRAM_STREAM_BYTES,
            None,
        )));
        let stderr_task = Some(tokio::spawn(drain_bounded_stream(
            child.stderr.take(),
            Arc::clone(&stderr_capture),
            MAX_CUSTOM_PROGRAM_STREAM_BYTES,
            spec.live_stderr,
        )));
        let _abort_tasks = AbortOnDrop::from_handles(
            [&stdin_task, &stdout_task, &stderr_task]
                .into_iter()
                .flatten()
                .map(tokio::task::JoinHandle::abort_handle),
        );

        let wait_outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(CustomProgramError::Cancelled),
            res = tokio::time::timeout(spec.timeout, child.wait()) => match res {
                Ok(Ok(status)) => Ok(Some(status)),
                Ok(Err(err)) => Err(CustomProgramError::Io(err)),
                Err(_) => Ok(None),
            },
        };

        if let Some(task) = stdin_task {
            task.abort();
            let _ = task.await;
        }
        let _ = cleanup_process_group_and_drain(
            &mut child,
            &mut guard,
            self.grace_period_ms,
            stdout_task,
            stderr_task,
        )
        .await;

        let exit_status = wait_outcome?;
        Ok(ExecOutcome {
            exit_code: exit_status.and_then(|s| s.code()),
            timed_out: exit_status.is_none(),
            stdout: take_captured_string(&stdout_capture),
            stderr: take_captured_string(&stderr_capture),
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    /// Executes `<uv_bin> run <source_path>` once (zero automatic retry) with JSON stdin and live stderr.
    pub async fn run(
        &self,
        req: CustomProgramRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> Result<CustomProgramRawOutcome, CustomProgramError> {
        validate_source_path(&req.source_path)?;
        validate_env_names(&req.declared_env_names)?;

        let payload = req.payload.normalized();
        let mut stdin_bytes =
            serde_json::to_vec(&payload).map_err(CustomProgramError::SerializePayload)?;
        stdin_bytes.push(b'\n');
        fs::create_dir_all(&payload.paths.scratch_dir).await?;

        let args = [OsString::from("run"), req.source_path.into_os_string()];
        let out = self
            .exec_uv_process(
                ExecSpec {
                    args: &args,
                    working_dir: &payload.paths.working_dir,
                    inherit: Some(&req.declared_env_names),
                    scratch_dir: Some(&payload.paths.scratch_dir),
                    stdin_bytes: Some(stdin_bytes),
                    live_stderr: Some((req.node_id, log_tx)),
                    timeout: req.timeout,
                },
                &cancel,
            )
            .await?;

        Ok(CustomProgramRawOutcome {
            exit_code: out.exit_code.unwrap_or(-1),
            timed_out: out.timed_out,
            stdout: out.stdout,
            stderr: out.stderr,
            duration_ms: out.duration_ms,
        })
    }

    /// Pre-installs inline PEP 723 metadata and/or adjacent `requirements.txt` without running `main`.
    pub async fn prepare(
        &self,
        source_path: &Path,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<CustomProgramPrepareReport, CustomProgramError> {
        validate_source_path(source_path)?;
        let abs_source = if source_path.is_absolute() {
            source_path.to_path_buf()
        } else {
            std::env::current_dir()?.join(source_path)
        };
        if !fs::metadata(&abs_source).await.is_ok_and(|m| m.is_file()) {
            return Err(CustomProgramError::SourceNotFound { path: abs_source });
        }

        let source_text = fs::read_to_string(&abs_source).await?;
        let working_dir = abs_source
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));

        let mut steps: Vec<Vec<OsString>> = Vec::new();
        if has_pep723_script_metadata(&source_text) {
            let mut step = os_vec(&["sync", "--script"]);
            step.push(abs_source.as_os_str().to_owned());
            steps.push(step);
        }
        let req_txt = working_dir.join("requirements.txt");
        if fs::metadata(&req_txt).await.is_ok_and(|m| m.is_file()) {
            validate_source_path(&req_txt)?;
            let mut step = os_vec(&["run", "--no-project", "--with-requirements"]);
            step.push(req_txt.into_os_string());
            step.extend(os_vec(&["python", "-c", "pass"]));
            steps.push(step);
        }
        if steps.is_empty() {
            steps.push(os_vec(&["run", "--no-project", "python", "-c", "pass"]));
        }

        let deadline = Instant::now() + timeout;
        let mut combined_stderr = String::new();
        let mut last_exit_code = Some(0);

        for args in steps {
            let out = self
                .exec_uv_process(
                    ExecSpec {
                        args: &args,
                        working_dir,
                        inherit: None,
                        scratch_dir: None,
                        stdin_bytes: None,
                        live_stderr: None,
                        timeout: deadline.saturating_duration_since(Instant::now()),
                    },
                    &cancel,
                )
                .await?;
            let ok = !out.timed_out && out.exit_code == Some(0);
            let step_err = if !ok && out.stderr.trim().is_empty() && !out.stdout.trim().is_empty() {
                out.stdout
            } else {
                out.stderr
            };
            if !step_err.is_empty() {
                if !combined_stderr.is_empty() && !combined_stderr.ends_with('\n') {
                    combined_stderr.push('\n');
                }
                combined_stderr.push_str(&step_err);
            }
            last_exit_code = out.exit_code;
            if !ok {
                return Ok(CustomProgramPrepareReport {
                    ok: false,
                    exit_code: out.exit_code,
                    timed_out: out.timed_out,
                    stderr: combined_stderr,
                });
            }
        }

        Ok(CustomProgramPrepareReport {
            ok: true,
            exit_code: last_exit_code,
            timed_out: false,
            stderr: combined_stderr,
        })
    }
}

/// Pre-installs custom-program dependencies using `uv_bin` (default `"uv"`) with closed stdin.
pub async fn prepare_custom_program(
    uv_bin: Option<&Path>,
    source_path: &Path,
    timeout: Duration,
    cancel: CancellationToken,
) -> Result<CustomProgramPrepareReport, CustomProgramError> {
    let runner = uv_bin.map_or_else(CustomProgramRunner::new, CustomProgramRunner::with_uv_bin);
    runner.prepare(source_path, timeout, cancel).await
}
