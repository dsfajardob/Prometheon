use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    ASSET_FILE_MAX_BYTES, CliHarnessBackend, ContractError, ContractResult, EnvChanges,
    HarnessAdapter, HarnessOutcome, HarnessRegistry, HarnessRequest, HarnessStreamEvent, LogStream,
    NodeId, QuotaStatus, RawLogChunk, ScratchFile, StreamSource, TokenUsage, TrackedProcessRecord,
    TrackedProcessState, UsageScope, generate_prefixed_ulid, is_safe_relative_path, now_utc_ms,
    traits::ProcessRegistrySink,
};
use serde_json::Value;
use thiserror::Error;
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{
    parser::{detect_tool_server_failure, merge_quota_status, parse_generic_stream_line},
    platform::{
        ProcessTreeGuard, configure_process_group, extract_basename, inspect_process_identity,
        terminate_process_tree,
    },
    registry::{DefaultHarnessRegistry, find_harness_by_binary},
};

/// Default SIGTERM-to-SIGKILL grace period in milliseconds during cancellation cleanup.
pub const DEFAULT_GRACE_PERIOD_MS: u64 = 1_500;

/// Bounded drain window for stdout/stderr readers after the child exits or is terminated.
pub(crate) const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

const READ_BUFFER_BYTES: usize = 4096;

/// Set on a run that uses the user's local model server, to its address (never a key). A failed
/// run that carries it is checked against that address before its output is read as a quota.
pub const LOCAL_MODEL_SERVER_URL_VAR: &str = "PROMETHEON_LOCAL_MODEL_SERVER_URL";

/// How long a connection to the local model server may take before it counts as not answering.
pub const LOCAL_SERVER_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Pure. Splits an `http(s)://host[:port][/path]` address into `host:port` (the scheme's port
/// when none is given), the path (`""` or `/v1`, never a trailing `/`), and whether it is `https`.
#[must_use]
pub fn split_local_server_url(url: &str) -> Option<(String, String, bool)> {
    let (rest, https) = if let Some(rest) = url.strip_prefix("http://") {
        (rest, false)
    } else {
        (url.strip_prefix("https://")?, true)
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty() {
        return None;
    }
    let has_port = authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    let host_port = if has_port {
        authority.to_owned()
    } else {
        format!("{authority}:{}", if https { 443 } else { 80 })
    };
    let path = path.trim_end_matches('/');
    let path = if path.is_empty() {
        String::new()
    } else {
        format!("/{path}")
    };
    Some((host_port, path, https))
}

/// Whether something accepts a connection at the local model server's address, within
/// [`LOCAL_SERVER_CONNECT_TIMEOUT`]. Starts and stops nothing.
pub async fn local_server_answers(url: &str) -> bool {
    let Some((host_port, _, _)) = split_local_server_url(url) else {
        return false;
    };
    tokio::time::timeout(
        LOCAL_SERVER_CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect(host_port),
    )
    .await
    .is_ok_and(|res| res.is_ok())
}

/// Raw lines kept per invocation as samples of stream events the harness class did not map.
const UNKNOWN_EVENT_SAMPLE_LIMIT: usize = 3;
const UNKNOWN_EVENT_SAMPLE_CHARS: usize = 160;

/// Drains a stream reader task for at most [`PIPE_DRAIN_TIMEOUT`], aborting it if the pipe
/// stays open past the bound. Returns `true` when the drain was cut off.
pub(crate) async fn drain_reader_task(mut task: JoinHandle<()>) -> bool {
    if tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut task)
        .await
        .is_err()
    {
        task.abort();
        let _ = task.await;
        true
    } else {
        false
    }
}

async fn drain_optional_reader(task: Option<JoinHandle<()>>) -> bool {
    match task {
        Some(task) => drain_reader_task(task).await,
        None => false,
    }
}

/// Kills the child's remaining process group (waiting up to `grace_ms` before escalating to a
/// forced kill) and drains the stdout/stderr reader tasks for at most [`PIPE_DRAIN_TIMEOUT`],
/// aborting any reader whose pipe is still held open. Returns `(stdout_cut_off, stderr_cut_off)`.
pub(crate) async fn cleanup_process_group_and_drain(
    child: &mut Child,
    guard: &mut ProcessTreeGuard,
    grace_ms: u64,
    stdout_task: Option<JoinHandle<()>>,
    stderr_task: Option<JoinHandle<()>>,
) -> (bool, bool) {
    terminate_process_tree(child, guard, grace_ms).await;
    tokio::join!(
        drain_optional_reader(stdout_task),
        drain_optional_reader(stderr_task),
    )
}

/// Typed errors internal to headless harness execution, mapped cleanly to [`ContractError`].
#[derive(Debug, Error)]
pub enum HarnessError {
    #[error("failed to spawn harness binary '{binary}': {source}")]
    Spawn {
        binary: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to attach OS process-tree guard: {0}")]
    ProcessGuard(#[source] std::io::Error),
    #[error("invalid output glob pattern '{pattern}': {message}")]
    InvalidGlob { pattern: String, message: String },
    #[error("invalid scratch file relative path '{path}'")]
    InvalidScratchPath { path: String },
    #[error("invalid environment variable name '{name}'")]
    InvalidEnvVarName { name: String },
    #[error("tool_access ticket_var must be a non-empty environment variable name")]
    InvalidTicketVar,
    #[error("invalid tool_access path_prepend: {0}")]
    InvalidPathPrepend(String),
    #[error("tool_server_unreachable: {0}")]
    ToolServerUnreachable(String),
    /// The run used the user's local model server and nothing answers at its address: the user
    /// has to start it or fix the address. Never a quota, nothing was used up.
    #[error("local_server_unreachable: the local model server does not answer at {0}")]
    LocalServerUnreachable(String),
}

impl From<HarnessError> for ContractError {
    fn from(value: HarnessError) -> Self {
        match value {
            HarnessError::InvalidGlob { .. }
            | HarnessError::InvalidScratchPath { .. }
            | HarnessError::InvalidEnvVarName { .. }
            | HarnessError::InvalidTicketVar
            | HarnessError::InvalidPathPrepend(_) => Self::InvalidInput(value.to_string()),
            HarnessError::Spawn { .. }
            | HarnessError::ProcessGuard(_)
            | HarnessError::ToolServerUnreachable(_)
            | HarnessError::LocalServerUnreachable(_) => Self::Harness(value.to_string()),
        }
    }
}

/// Host-native headless CLI harness adapter.
///
/// Executes CLI tools directly under the local OS user environment (zero credential vaults,
/// zero Docker) with isolated temp directories, process-tree cleanup, streaming telemetry
/// parsing, persistent log capture, and globbed artifact collection.
#[derive(Clone)]
pub struct HeadlessHarnessAdapter {
    grace_period_ms: u64,
    registry: Arc<dyn HarnessRegistry>,
    process_registry: Option<Arc<dyn ProcessRegistrySink>>,
}

impl fmt::Debug for HeadlessHarnessAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeadlessHarnessAdapter")
            .field("grace_period_ms", &self.grace_period_ms)
            .finish()
    }
}

impl Default for HeadlessHarnessAdapter {
    fn default() -> Self {
        Self::new(DEFAULT_GRACE_PERIOD_MS)
    }
}

impl HeadlessHarnessAdapter {
    #[must_use]
    pub fn new(grace_period_ms: u64) -> Self {
        Self {
            grace_period_ms,
            registry: Arc::new(DefaultHarnessRegistry::default()),
            process_registry: None,
        }
    }

    #[must_use]
    pub fn with_registry(registry: Arc<dyn HarnessRegistry>) -> Self {
        Self {
            grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
            registry,
            process_registry: None,
        }
    }

    #[must_use]
    pub fn with_process_registry(mut self, sink: Arc<dyn ProcessRegistrySink>) -> Self {
        self.process_registry = Some(sink);
        self
    }

    #[must_use]
    pub const fn grace_period_ms(&self) -> u64 {
        self.grace_period_ms
    }

    async fn remove_tracked_row(&self, record: Option<&TrackedProcessRecord>) {
        if let (Some(sink), Some(rec)) = (self.process_registry.as_ref(), record)
            && let Err(err) = sink.remove(&rec.id).await
        {
            tracing::warn!(process_id = %rec.id, error = %err, "failed to remove process row");
        }
    }
}

/// Pure folded summary of [`HarnessStreamEvent`]s produced across a harness invocation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamSummary {
    pub token_usage: TokenUsage,
    pub quota_status: QuotaStatus,
    pub result_json: Option<Value>,
    pub text: String,
    pub unknown_event_count: u64,
    pub unknown_event_kinds: BTreeMap<String, u64>,
    /// The first few raw lines that held unknown events, shortened, for diagnosing new CLI output.
    pub unknown_event_samples: Vec<String>,
    /// Why a per-run MCP tool server did not attach, when the CLI reported it.
    pub tool_server_failure: Option<String>,
    /// The last error the CLI reported on stdout that no later answer replaced. A run that
    /// exits 0 with one left over failed all the same.
    pub stream_error: Option<String>,
    has_text_line: bool,
}

impl StreamSummary {
    pub fn fold_events(&mut self, source: StreamSource, events: Vec<HarnessStreamEvent>) {
        for event in events {
            let is_result = matches!(event, HarnessStreamEvent::Result { .. });
            match event {
                HarnessStreamEvent::Text { text } => {
                    if self.has_text_line {
                        self.text.push('\n');
                    }
                    self.has_text_line = true;
                    self.text.push_str(&text);
                }
                HarnessStreamEvent::TextDelta { text } => {
                    self.has_text_line = true;
                    self.text.push_str(&text);
                }
                HarnessStreamEvent::Usage { usage, scope, .. } => match scope {
                    UsageScope::Delta => {
                        self.token_usage = self.token_usage.saturating_add(&usage);
                    }
                    UsageScope::Total => {
                        self.token_usage = usage;
                    }
                },
                HarnessStreamEvent::Quota { status } => {
                    let current = std::mem::take(&mut self.quota_status);
                    self.quota_status = merge_quota_status(current, status);
                }
                HarnessStreamEvent::Error { message } => {
                    if source == StreamSource::Stdout {
                        self.stream_error = Some(message);
                    }
                }
                HarnessStreamEvent::Result { text, json }
                | HarnessStreamEvent::Final { text, json } => {
                    if source == StreamSource::Stdout {
                        // An answer after an error means the CLI retried and succeeded. A bare
                        // end-of-run marker (no text, no JSON) is no answer.
                        if is_result || !text.is_empty() || json.is_some() {
                            self.stream_error = None;
                        }
                        if let Some(val) = json {
                            self.result_json = Some(val);
                        }
                        // The final answer replaces the intermediate assistant messages.
                        if !text.is_empty() {
                            self.has_text_line = true;
                            self.text = text;
                        }
                    }
                }
                HarnessStreamEvent::Unknown { kind }
                | HarnessStreamEvent::UnknownEvent { kind, .. } => {
                    self.unknown_event_count = self.unknown_event_count.saturating_add(1);
                    let entry = self.unknown_event_kinds.entry(kind).or_insert(0);
                    *entry = entry.saturating_add(1);
                }
                HarnessStreamEvent::Reasoning { .. }
                | HarnessStreamEvent::ReasoningDelta { .. }
                | HarnessStreamEvent::ToolCall { .. }
                | HarnessStreamEvent::ToolResult { .. }
                | HarnessStreamEvent::LogLine { .. }
                | HarnessStreamEvent::Asset { .. }
                | HarnessStreamEvent::LimitHit { .. }
                | HarnessStreamEvent::Conversation { .. }
                | HarnessStreamEvent::SessionStarted { .. } => {}
            }
        }
    }

    #[must_use]
    pub fn merge(mut stdout: Self, stderr: Self) -> Self {
        stdout.token_usage = stdout.token_usage.saturating_add(&stderr.token_usage);
        stdout.quota_status = merge_quota_status(stdout.quota_status, stderr.quota_status);
        stdout.unknown_event_count = stdout
            .unknown_event_count
            .saturating_add(stderr.unknown_event_count);
        for (kind, count) in stderr.unknown_event_kinds {
            let entry = stdout.unknown_event_kinds.entry(kind).or_insert(0);
            *entry = entry.saturating_add(count);
        }
        let room = UNKNOWN_EVENT_SAMPLE_LIMIT.saturating_sub(stdout.unknown_event_samples.len());
        stdout
            .unknown_event_samples
            .extend(stderr.unknown_event_samples.into_iter().take(room));
        stdout.tool_server_failure = stdout.tool_server_failure.or(stderr.tool_server_failure);
        stdout
    }

    #[must_use]
    pub fn unknown_events_report(&self) -> Option<String> {
        if self.unknown_event_count == 0 {
            return None;
        }
        let breakdown = self
            .unknown_event_kinds
            .iter()
            .map(|(kind, count)| format!("{kind}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let samples = if self.unknown_event_samples.is_empty() {
            String::new()
        } else {
            format!("; samples: {}", self.unknown_event_samples.join(" | "))
        };
        Some(format!(
            "[harness] {} unknown stream event(s): {breakdown}{samples}",
            self.unknown_event_count
        ))
    }
}

fn is_valid_env_var_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.contains('=') && !name.contains('\0')
}

fn apply_env_changes(
    cmd: &mut Command,
    effective_path: &mut Option<OsString>,
    changes: &EnvChanges,
) -> Result<(), HarnessError> {
    for name in &changes.remove {
        if !is_valid_env_var_name(name) {
            return Err(HarnessError::InvalidEnvVarName { name: name.clone() });
        }
        cmd.env_remove(name);
        if name.eq_ignore_ascii_case("PATH") {
            *effective_path = None;
        }
    }
    for (key, value) in &changes.set {
        if !is_valid_env_var_name(key) {
            return Err(HarnessError::InvalidEnvVarName { name: key.clone() });
        }
        cmd.env(key, value);
        if key.eq_ignore_ascii_case("PATH") {
            *effective_path = Some(OsString::from(value));
        }
    }
    Ok(())
}

/// Pure validator ensuring a scratch file path stays strictly relative inside `scratch_dir`.
///
/// Rejects empty strings, surrounding whitespace (never trims), NUL bytes, absolute paths,
/// Windows drive prefixes, `.`, and `..` traversal segments.
pub fn validate_scratch_relative_path(relative_path: &str) -> Result<PathBuf, HarnessError> {
    let invalid = || HarnessError::InvalidScratchPath {
        path: relative_path.to_owned(),
    };
    if relative_path.is_empty()
        || relative_path.trim() != relative_path
        || relative_path.contains('\0')
        || relative_path.starts_with(['/', '\\'])
    {
        return Err(invalid());
    }

    let mut clean = PathBuf::new();
    for segment in relative_path.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".."
            || matches!(segment.as_bytes(), [first, b':', ..] if first.is_ascii_alphabetic())
        {
            return Err(invalid());
        }
        clean.push(segment);
    }

    if clean.as_os_str().is_empty() {
        return Err(invalid());
    }
    Ok(clean)
}

async fn stage_scratch_files(scratch_dir: &Path, files: &[ScratchFile]) -> ContractResult<()> {
    let mut resolved = Vec::with_capacity(files.len());
    for file in files {
        let relative = validate_scratch_relative_path(&file.relative_path)?;
        let mut cursor = scratch_dir.to_path_buf();
        for segment in &relative {
            cursor.push(segment);
            match fs::symlink_metadata(&cursor).await {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(HarnessError::InvalidScratchPath {
                        path: file.relative_path.clone(),
                    }
                    .into());
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
                Err(err) => return Err(err.into()),
            }
        }
        resolved.push((scratch_dir.join(relative), file.contents.as_bytes()));
    }
    fs::create_dir_all(scratch_dir).await?;
    for (dest, bytes) in resolved {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(&dest, bytes).await?;
    }
    Ok(())
}

/// The real regular files under `workdir` (within [`ASSET_FILE_MAX_BYTES`], never through a
/// symbolic link or outside `workdir`) that `patterns` match, at most `limit` of them: the walk
/// stops at the `limit`-th distinct file.
///
/// # Errors
/// A pattern that is not a valid glob.
pub fn collect_output_globs(
    workdir: &Path,
    patterns: &[String],
    limit: usize,
) -> ContractResult<Vec<PathBuf>> {
    enum SegmentPattern {
        RecursiveAny,
        Match(glob::Pattern),
    }

    let clean_workdir: PathBuf = workdir.components().collect();
    let canonical_workdir = std::fs::symlink_metadata(&clean_workdir)
        .ok()
        .filter(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
        .and_then(|_| std::fs::canonicalize(&clean_workdir).ok());
    let match_options = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let join_rel = |base: &Path, name: &OsString| -> PathBuf {
        if base.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            base.join(name)
        }
    };
    let is_valid_file = |candidate: &Path, canonical_root: &Path| -> bool {
        std::fs::symlink_metadata(candidate)
            .ok()
            .filter(|meta| {
                !meta.file_type().is_symlink()
                    && meta.file_type().is_file()
                    && meta.len() <= ASSET_FILE_MAX_BYTES
            })
            .and_then(|_| std::fs::canonicalize(candidate).ok())
            .is_some_and(|real| real.starts_with(canonical_root) && real != canonical_root)
    };
    let mut dir_cache: HashMap<PathBuf, Vec<(OsString, std::fs::FileType)>> = HashMap::new();
    let mut matched = BTreeSet::new();

    for pattern in patterns {
        if matched.len() >= limit {
            break;
        }
        let normalized = pattern.trim().replace('\\', "/");
        if !is_safe_relative_path(pattern) || !is_safe_relative_path(&normalized) {
            tracing::warn!(
                pattern = %pattern,
                "skipping output glob outside workspace"
            );
            continue;
        }
        glob::Pattern::new(&normalized).map_err(|err| HarnessError::InvalidGlob {
            pattern: pattern.clone(),
            message: err.to_string(),
        })?;
        if normalized.ends_with('/') {
            continue;
        }
        let mut segments = Vec::new();
        for raw_seg in normalized.split('/') {
            if raw_seg.is_empty() || raw_seg == "." {
                continue;
            }
            if raw_seg == "**" {
                if !matches!(segments.last(), Some(SegmentPattern::RecursiveAny)) {
                    segments.push(SegmentPattern::RecursiveAny);
                }
            } else {
                let compiled =
                    glob::Pattern::new(raw_seg).map_err(|err| HarnessError::InvalidGlob {
                        pattern: pattern.clone(),
                        message: err.to_string(),
                    })?;
                segments.push(SegmentPattern::Match(compiled));
            }
        }
        let Some(ref canonical_root) = canonical_workdir else {
            continue;
        };
        if segments.is_empty() {
            continue;
        }

        let mut visited: HashSet<(PathBuf, usize)> = HashSet::new();
        let mut stack: Vec<(PathBuf, usize)> = vec![(PathBuf::new(), 0)];
        while let Some((rel_dir, seg_idx)) = stack.pop() {
            if matched.len() >= limit {
                break;
            }
            let Some(segment) = segments.get(seg_idx) else {
                continue;
            };
            if !visited.insert((rel_dir.clone(), seg_idx)) {
                continue;
            }

            let dir_entries = if let Some(cached) = dir_cache.get(&rel_dir) {
                cached
            } else {
                let full_dir = if rel_dir.as_os_str().is_empty() {
                    clean_workdir.clone()
                } else {
                    clean_workdir.join(&rel_dir)
                };
                let mut entries = Vec::new();
                if std::fs::symlink_metadata(&full_dir)
                    .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
                {
                    match std::fs::read_dir(&full_dir) {
                        Ok(iter) => {
                            for entry_res in iter {
                                match entry_res {
                                    Ok(entry) => match entry.file_type() {
                                        Ok(ft) if !ft.is_symlink() => {
                                            entries.push((entry.file_name(), ft));
                                        }
                                        Ok(_) => {}
                                        Err(err) => {
                                            tracing::warn!(
                                                pattern = %pattern,
                                                error = %err,
                                                "skipping unreadable glob entry"
                                            );
                                        }
                                    },
                                    Err(err) => {
                                        tracing::warn!(
                                            pattern = %pattern,
                                            error = %err,
                                            "skipping unreadable glob entry"
                                        );
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                pattern = %pattern,
                                error = %err,
                                "skipping unreadable glob entry"
                            );
                        }
                    }
                }
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                dir_cache.entry(rel_dir.clone()).or_insert(entries)
            };

            let is_last = seg_idx + 1 == segments.len();
            match segment {
                SegmentPattern::RecursiveAny => {
                    for (name, ft) in dir_entries.iter().rev() {
                        if ft.is_dir() {
                            stack.push((join_rel(&rel_dir, name), seg_idx));
                        }
                    }
                    if is_last {
                        for (name, ft) in dir_entries {
                            if !ft.is_file() {
                                continue;
                            }
                            let candidate = clean_workdir.join(join_rel(&rel_dir, name));
                            if is_valid_file(&candidate, canonical_root) {
                                matched.insert(candidate);
                                if matched.len() >= limit {
                                    break;
                                }
                            }
                        }
                    } else {
                        stack.push((rel_dir, seg_idx + 1));
                    }
                }
                SegmentPattern::Match(compiled) => {
                    if is_last {
                        for (name, ft) in dir_entries {
                            if !ft.is_file()
                                || !compiled.matches_path_with(Path::new(name), match_options)
                            {
                                continue;
                            }
                            let candidate = clean_workdir.join(join_rel(&rel_dir, name));
                            if is_valid_file(&candidate, canonical_root) {
                                matched.insert(candidate);
                                if matched.len() >= limit {
                                    break;
                                }
                            }
                        }
                    } else {
                        for (name, ft) in dir_entries.iter().rev() {
                            if ft.is_dir()
                                && compiled.matches_path_with(Path::new(name), match_options)
                            {
                                stack.push((join_rel(&rel_dir, name), seg_idx + 1));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(matched.into_iter().collect())
}

fn now_unix_ms() -> u64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    u64::try_from(millis).unwrap_or(u64::MAX)
}

/// Parses one line into `acc`. With `detect_tool_failure`, returns `true` when this line is the
/// first to report that an MCP tool server did not attach, so the caller can stop the run at once.
fn process_parsed_line(
    acc: &mut StreamSummary,
    harness: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
    raw_line: &[u8],
    detect_tool_failure: bool,
) -> bool {
    let line_str = String::from_utf8_lossy(raw_line);
    let clean_line = line_str.strip_suffix('\r').unwrap_or(&line_str);
    let source = match stream {
        LogStream::Stdout => StreamSource::Stdout,
        LogStream::Stderr | LogStream::System => StreamSource::Stderr,
    };
    let events = match harness {
        Some(backend) => backend.parse_stream_line(clean_line, source),
        None => parse_generic_stream_line(clean_line, source),
    };
    let has_unknown = events.iter().any(|event| {
        matches!(
            event,
            HarnessStreamEvent::Unknown { .. } | HarnessStreamEvent::UnknownEvent { .. }
        )
    });
    if has_unknown && acc.unknown_event_samples.len() < UNKNOWN_EVENT_SAMPLE_LIMIT {
        acc.unknown_event_samples.push(
            clean_line
                .trim()
                .chars()
                .take(UNKNOWN_EVENT_SAMPLE_CHARS)
                .collect(),
        );
    }
    acc.fold_events(source, events);
    if detect_tool_failure && acc.tool_server_failure.is_none() {
        acc.tool_server_failure = detect_tool_server_failure(clean_line, source);
        return acc.tool_server_failure.is_some();
    }
    false
}

#[derive(Default)]
struct StreamCaptureState {
    summary: StreamSummary,
    pending_line: Vec<u8>,
    /// Signalled when this stream reports that an MCP tool server did not attach. Set only when
    /// the run attaches a tool server, so a broken server from the user's own CLI config is ignored.
    tool_failure_tx: Option<mpsc::Sender<()>>,
}

fn lock_capture_state(
    state: &std::sync::Mutex<StreamCaptureState>,
) -> std::sync::MutexGuard<'_, StreamCaptureState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn finalize_capture_state(
    state: &std::sync::Mutex<StreamCaptureState>,
    harness: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
) -> StreamSummary {
    let mut captured = std::mem::take(&mut *lock_capture_state(state));
    if !captured.pending_line.is_empty() {
        let _ = process_parsed_line(
            &mut captured.summary,
            harness,
            stream,
            &captured.pending_line,
            captured.tool_failure_tx.is_some(),
        );
    }
    captured.summary
}

async fn drain_stream<R>(
    mut reader: R,
    harness: Option<Arc<dyn CliHarnessBackend>>,
    node_id: NodeId,
    stream: LogStream,
    log_tx: mpsc::Sender<RawLogChunk>,
    log_file: Arc<Mutex<File>>,
    capture: Arc<std::sync::Mutex<StreamCaptureState>>,
) where
    R: AsyncRead + Unpin,
{
    let mut read_buf = [0_u8; READ_BUFFER_BYTES];
    let backend_ref = harness.as_deref();

    loop {
        match reader.read(&mut read_buf).await {
            Ok(0) => break,
            Ok(bytes_read) => {
                let slice = &read_buf[..bytes_read];

                {
                    let mut state = lock_capture_state(&capture);
                    state.pending_line.extend_from_slice(slice);
                    while let Some(newline_pos) =
                        state.pending_line.iter().position(|&byte| byte == b'\n')
                    {
                        let line_bytes: Vec<u8> =
                            state.pending_line.drain(..=newline_pos).collect();
                        let without_nl = line_bytes.strip_suffix(b"\n").unwrap_or(&line_bytes);
                        let armed = state.tool_failure_tx.is_some();
                        if process_parsed_line(
                            &mut state.summary,
                            backend_ref,
                            stream,
                            without_nl,
                            armed,
                        ) && let Some(tx) = &state.tool_failure_tx
                        {
                            let _ = tx.try_send(());
                        }
                    }
                }

                {
                    let mut file = log_file.lock().await;
                    if let Err(err) = file.write_all(slice).await {
                        tracing::warn!(
                            node_id = %node_id,
                            error = %err,
                            "failed to write harness bytes to log file"
                        );
                    }
                }

                let chunk = RawLogChunk {
                    node_id: node_id.clone(),
                    stream,
                    bytes: slice.to_vec(),
                    timestamp_unix_ms: now_unix_ms(),
                };
                let _ = log_tx.send(chunk).await;
            }
            Err(err) => {
                tracing::warn!(
                    node_id = %node_id,
                    error = %err,
                    "error reading harness output stream"
                );
                break;
            }
        }
    }

    {
        let mut file = log_file.lock().await;
        let _ = file.flush().await;
    }
}

/// Appends one runner notice to the invocation log file and the live log channel.
async fn write_system_line(
    log_file: &Mutex<File>,
    log_tx: &mpsc::Sender<RawLogChunk>,
    node_id: &NodeId,
    text: &str,
) {
    let line = format!("{text}\n");
    {
        let mut file = log_file.lock().await;
        let _ = file.write_all(line.as_bytes()).await;
        let _ = file.flush().await;
    }
    let _ = log_tx
        .send(RawLogChunk {
            node_id: node_id.clone(),
            stream: LogStream::System,
            bytes: line.into_bytes(),
            timestamp_unix_ms: now_unix_ms(),
        })
        .await;
}

#[async_trait]
impl HarnessAdapter for HeadlessHarnessAdapter {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        if cancel.is_cancelled() {
            return Err(ContractError::Cancelled);
        }

        let program = req.command_line.program;
        let stdin_payload = req.command_line.stdin;
        let harness = match req.harness_id.as_ref() {
            Some(id) => self.registry.get(id),
            None => find_harness_by_binary(self.registry.as_ref(), &program),
        };
        let stdin_cfg = if stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        };

        let mut cmd = Command::new(&program);
        cmd.args(&req.command_line.args)
            .current_dir(&req.workdir)
            .stdin(stdin_cfg)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Preserve inherited host environment (PATH, HOME, USERPROFILE, SSH_AUTH_SOCK, etc.)
            // while isolating temp directories and injecting Flow execution metadata.
            .env("TMPDIR", &req.scratch_dir)
            .env("TEMP", &req.scratch_dir)
            .env("TMP", &req.scratch_dir)
            .env("FLOW_RUN_ID", req.run_id.as_str())
            .env("FLOW_NODE_ID", req.node_id.as_str())
            .env("FLOW_ITERATION", req.iteration.to_string());

        let mut effective_path = std::env::var_os("PATH");
        if let Some(backend) = harness.as_deref() {
            apply_env_changes(&mut cmd, &mut effective_path, &backend.clean_run_env())?;
        }
        apply_env_changes(&mut cmd, &mut effective_path, &req.command_line.env)?;

        if let Some(access) = &req.tool_access {
            if !is_valid_env_var_name(&access.wiring.ticket_var) {
                return Err(HarnessError::InvalidTicketVar.into());
            }
            apply_env_changes(&mut cmd, &mut effective_path, &access.wiring.env)?;
            if !access.wiring.path_prepend.is_empty() {
                let mut combined = access.wiring.path_prepend.clone();
                if let Some(existing) = effective_path.as_deref() {
                    combined.extend(std::env::split_paths(existing));
                }
                let joined = std::env::join_paths(combined)
                    .map_err(|err| HarnessError::InvalidPathPrepend(err.to_string()))?;
                cmd.env("PATH", joined);
            }
            cmd.env(&access.wiring.ticket_var, access.ticket.expose());
        }

        stage_scratch_files(&req.scratch_dir, &req.command_line.scratch_files).await?;
        if let Some(parent) = req.log_file.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).await?;
        }

        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&req.log_file)
            .await?;
        let shared_log_file = Arc::new(Mutex::new(log_file));

        configure_process_group(&mut cmd);

        tracing::debug!(
            run_id = %req.run_id,
            node_id = %req.node_id,
            iteration = req.iteration,
            cli_bin = %program,
            workdir = %req.workdir.display(),
            "spawning headless harness"
        );

        let mut tracked_record = if let Some(sink) = self.process_registry.as_ref() {
            let record = TrackedProcessRecord {
                id: generate_prefixed_ulid("prc"),
                daemon_pid: std::process::id(),
                executable: extract_basename(&program).unwrap_or_else(|| program.clone()),
                state: TrackedProcessState::Launching,
                pid: None,
                pgid: None,
                os_identity: None,
                working_dir: Some(req.workdir.to_string_lossy().into_owned()),
                run_id: Some(req.run_id.clone()),
                session_id: None,
                turn_id: None,
                card_id: None,
                node_id: Some(req.node_id.clone()),
                agent_id: None,
                harness_id: req
                    .harness_id
                    .clone()
                    .or_else(|| harness.as_ref().map(|b| b.harness_id())),
                invocation_id: None,
                registered_at_utc_ms: now_utc_ms(),
                spawned_at_utc_ms: None,
                finished_at_utc_ms: None,
                resolution_note: None,
            };
            sink.upsert(record.clone()).await?;
            Some(record)
        } else {
            None
        };

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(source) => {
                self.remove_tracked_row(tracked_record.as_ref()).await;
                return Err(HarnessError::Spawn {
                    binary: program,
                    source,
                }
                .into());
            }
        };
        let mut guard = match ProcessTreeGuard::attach(&child) {
            Ok(guard) => guard,
            Err(source) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                self.remove_tracked_row(tracked_record.as_ref()).await;
                return Err(HarnessError::ProcessGuard(source).into());
            }
        };

        if let (Some(sink), Some(record)) =
            (self.process_registry.as_ref(), tracked_record.as_mut())
        {
            let child_pid = child.id();
            let os_identity = child_pid.and_then(inspect_process_identity);
            record.state = TrackedProcessState::Running;
            record.pid = child_pid;
            record.pgid = os_identity
                .as_ref()
                .and_then(|id| id.pgid)
                .or(if cfg!(unix) { child_pid } else { None });
            record.os_identity = os_identity;
            record.spawned_at_utc_ms = Some(now_utc_ms());
            if let Err(err) = sink.upsert(record.clone()).await {
                terminate_process_tree(&mut child, &mut guard, self.grace_period_ms).await;
                self.remove_tracked_row(Some(record)).await;
                return Err(err);
            }
        }

        let stdin_task = child
            .stdin
            .take()
            .zip(stdin_payload)
            .map(|(mut stdin_pipe, payload)| {
                tokio::spawn(async move {
                    let _ = stdin_pipe.write_all(payload.as_bytes()).await;
                    let _ = stdin_pipe.shutdown().await;
                })
            });

        // Readers signal here when the CLI reports that an MCP tool server did not attach.
        // Armed only when this run attaches a tool server of its own.
        let attaches_tool_server = req.tool_access.is_some()
            || req
                .command_line
                .scratch_files
                .iter()
                .any(|file| file.relative_path.ends_with("mcp.json"));
        let (tool_failure_tx, mut tool_failure_rx) = mpsc::channel::<()>(1);
        let new_capture = || {
            Arc::new(std::sync::Mutex::new(StreamCaptureState {
                tool_failure_tx: attaches_tool_server.then(|| tool_failure_tx.clone()),
                ..StreamCaptureState::default()
            }))
        };
        let (stdout_capture, stderr_capture) = (new_capture(), new_capture());

        let stdout_task = child.stdout.take().map(|stdout| {
            tokio::spawn(drain_stream(
                stdout,
                harness.clone(),
                req.node_id.clone(),
                LogStream::Stdout,
                log_tx.clone(),
                Arc::clone(&shared_log_file),
                Arc::clone(&stdout_capture),
            ))
        });

        let stderr_task = child.stderr.take().map(|stderr| {
            tokio::spawn(drain_stream(
                stderr,
                harness.clone(),
                req.node_id.clone(),
                LogStream::Stderr,
                log_tx.clone(),
                Arc::clone(&shared_log_file),
                Arc::clone(&stderr_capture),
            ))
        });

        // `None` means the run was stopped early because a tool server did not attach.
        let wait_outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ContractError::Cancelled),
            Some(()) = tool_failure_rx.recv() => Ok(None),
            wait_res = child.wait() => wait_res.map(Some).map_err(ContractError::from),
        };

        if let Some(task) = stdin_task {
            task.abort();
            let _ = task.await;
        }

        let (stdout_cut_off, stderr_cut_off) = cleanup_process_group_and_drain(
            &mut child,
            &mut guard,
            self.grace_period_ms,
            stdout_task,
            stderr_task,
        )
        .await;
        self.remove_tracked_row(tracked_record.as_ref()).await;

        let cut_streams = match (stdout_cut_off, stderr_cut_off) {
            (true, true) => Some("stdout and stderr"),
            (true, false) => Some("stdout"),
            (false, true) => Some("stderr"),
            (false, false) => None,
        };
        if let Some(streams) = cut_streams {
            let notice = format!(
                "[harness] output drain cut off after {}ms ({streams}); trailing output or usage may be incomplete",
                PIPE_DRAIN_TIMEOUT.as_millis()
            );
            tracing::warn!(
                run_id = %req.run_id,
                node_id = %req.node_id,
                cli_bin = %program,
                stdout_cut_off,
                stderr_cut_off,
                "{notice}"
            );
            let notice_line = format!("{notice}\n");
            {
                let mut file = shared_log_file.lock().await;
                let _ = file.write_all(notice_line.as_bytes()).await;
                let _ = file.flush().await;
            }
            let _ = tokio::time::timeout(
                Duration::from_millis(100),
                log_tx.send(RawLogChunk {
                    node_id: req.node_id.clone(),
                    stream: LogStream::System,
                    bytes: notice_line.into_bytes(),
                    timestamp_unix_ms: now_unix_ms(),
                }),
            )
            .await;
        }

        let exit_status = wait_outcome?;

        {
            let mut file = shared_log_file.lock().await;
            let _ = file.flush().await;
        }

        let stdout_acc =
            finalize_capture_state(&stdout_capture, harness.as_deref(), LogStream::Stdout);
        let stderr_acc =
            finalize_capture_state(&stderr_capture, harness.as_deref(), LogStream::Stderr);

        let summary = StreamSummary::merge(stdout_acc, stderr_acc);
        if let Some(reason) = summary.tool_server_failure {
            let line = format!("[harness] tool_server_unreachable: {reason}");
            write_system_line(&shared_log_file, &log_tx, &req.node_id, &line).await;
            return Err(HarnessError::ToolServerUnreachable(reason).into());
        }
        if let Some(report) = summary.unknown_events_report() {
            tracing::warn!(
                run_id = %req.run_id,
                node_id = %req.node_id,
                cli_bin = %program,
                unknown_event_count = summary.unknown_event_count,
                "{report}"
            );
            write_system_line(&shared_log_file, &log_tx, &req.node_id, &report).await;
        }

        let exit_code = exit_status.and_then(|status| status.code()).unwrap_or(-1);
        if let Some(url) = req.command_line.env.set.get(LOCAL_MODEL_SERVER_URL_VAR)
            && exit_code != 0
            && !local_server_answers(url).await
        {
            let err = HarnessError::LocalServerUnreachable(url.clone());
            write_system_line(
                &shared_log_file,
                &log_tx,
                &req.node_id,
                &format!("[harness] {err}"),
            )
            .await;
            return Err(err.into());
        }
        let captured_files = collect_output_globs(&req.workdir, &req.output_globs, usize::MAX)?;

        // Some CLIs exit 0 after a failed answer: the error left on the stream decides.
        let (exit_code, stdout_json, stdout_text) = match summary.stream_error {
            Some(message) if exit_code == 0 => {
                let line = format!("[harness] the CLI reported an error and exited 0: {message}");
                write_system_line(&shared_log_file, &log_tx, &req.node_id, &line).await;
                let text = if summary.text.trim().is_empty() {
                    message
                } else {
                    format!("{}\n{message}", summary.text)
                };
                (1, None, text)
            }
            Some(_) | None => (exit_code, summary.result_json, summary.text),
        };

        Ok(HarnessOutcome {
            exit_code,
            token_usage: summary.token_usage,
            quota_status: summary.quota_status,
            stdout_json,
            stdout_text,
            captured_files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{HarnessCommandLine, RunId};

    #[tokio::test]
    async fn validates_scratch_relative_paths_and_rejects_surrounding_spaces()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            validate_scratch_relative_path("mcp/config.json").ok(),
            Some(PathBuf::from("mcp").join("config.json"))
        );
        assert_eq!(
            validate_scratch_relative_path("./run.txt").ok(),
            Some(PathBuf::from("run.txt"))
        );
        for invalid in [
            "",
            "   ",
            " cfg/run.txt",
            "cfg/run.txt ",
            " cfg/run.txt ",
            "\tcfg/run.txt",
            ".",
            "../escape.json",
            "nested/../../escape.json",
            "nested\\..\\escape.json",
            "a\0b",
            "/etc/passwd",
            "\\Windows\\System32",
            "C:\\escape.txt",
        ] {
            assert!(
                validate_scratch_relative_path(invalid).is_err(),
                "accepted '{invalid}'"
            );
        }

        let tmp = tempfile::TempDir::new()?;
        let (scratch, outside) = (tmp.path().join("scratch"), tmp.path().join("outside"));
        std::fs::create_dir_all(&scratch)?;
        std::fs::create_dir_all(&outside)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, scratch.join("cfg"))?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&outside, scratch.join("cfg"))?;
        let via_symlink = [ScratchFile {
            relative_path: "cfg/run.txt".to_owned(),
            contents: "must-not-write".to_owned(),
        }];
        let res = stage_scratch_files(&scratch, &via_symlink).await;
        assert!(matches!(res, Err(ContractError::InvalidInput(_))));
        assert!(!outside.join("run.txt").exists());
        Ok(())
    }

    #[test]
    fn collect_output_globs_skips_patterns_escaping_workspace()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir)?;
        let outside = tmp.path().join("secret.txt");
        let inside = workdir.join("out.txt");
        std::fs::write(&outside, "secret")?;
        std::fs::write(&inside, "ok")?;

        let patterns = vec![
            "../secret.txt".to_owned(),
            outside.to_string_lossy().into_owned(),
            "*.txt".to_owned(),
        ];
        assert_eq!(
            collect_output_globs(&workdir, &patterns, usize::MAX)?,
            vec![inside]
        );
        // With a limit the walk stops at that many distinct files.
        std::fs::write(workdir.join("more.txt"), "ok")?;
        assert_eq!(collect_output_globs(&workdir, &patterns, 1)?.len(), 1);
        assert_eq!(collect_output_globs(&workdir, &patterns, 3)?.len(), 2);
        Ok(())
    }

    #[test]
    fn collect_output_globs_refuses_symlinks_linked_folders_and_outside_targets()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let workdir = tmp.path().join("work");
        let real_dir = workdir.join("real_dir");
        let outside_dir = tmp.path().join("outside");
        std::fs::create_dir_all(&real_dir)?;
        std::fs::create_dir_all(&outside_dir)?;

        let outside_secret = tmp.path().join("secret.txt");
        let outside_nested_secret = outside_dir.join("nested_secret.txt");
        let plain = workdir.join("plain.txt");
        let nested = real_dir.join("nested.txt");
        std::fs::write(&outside_secret, "top-secret")?;
        std::fs::write(&outside_nested_secret, "dir-secret")?;
        std::fs::write(&plain, "ok")?;
        std::fs::write(&nested, "ok-nested")?;

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_secret, workdir.join("a_outside_link.txt"))?;
            std::os::unix::fs::symlink(&plain, workdir.join("a_inside_link.txt"))?;
            std::os::unix::fs::symlink(&outside_dir, workdir.join("linked_out"))?;
            std::os::unix::fs::symlink(&real_dir, workdir.join("linked_in"))?;
            std::os::unix::fs::symlink(&outside_dir, tmp.path().join("work_link"))?;
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(
                &outside_secret,
                workdir.join("a_outside_link.txt"),
            )?;
            std::os::windows::fs::symlink_file(&plain, workdir.join("a_inside_link.txt"))?;
            std::os::windows::fs::symlink_dir(&outside_dir, workdir.join("linked_out"))?;
            std::os::windows::fs::symlink_dir(&real_dir, workdir.join("linked_in"))?;
            std::os::windows::fs::symlink_dir(&outside_dir, tmp.path().join("work_link"))?;
        }

        let patterns = vec![
            "*.txt".to_owned(),
            "**/*.txt".to_owned(),
            "linked_out/*.txt".to_owned(),
            "linked_in/*.txt".to_owned(),
        ];
        assert_eq!(
            collect_output_globs(&workdir, &patterns, usize::MAX)?,
            vec![plain.clone(), nested]
        );
        // Rejected file links do not consume the match limit.
        assert_eq!(
            collect_output_globs(&workdir, &["*.txt".to_owned()], 1)?,
            vec![plain]
        );
        // A symlinked working folder itself matches nothing.
        assert!(
            collect_output_globs(
                &tmp.path().join("work_link"),
                &["*.txt".to_owned()],
                usize::MAX
            )?
            .is_empty()
        );
        Ok(())
    }

    #[test]
    fn collect_output_globs_enforces_asset_file_max_bytes() -> Result<(), Box<dyn std::error::Error>>
    {
        let tmp = tempfile::TempDir::new()?;
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir)?;

        let at_max = workdir.join("at_max.bin");
        let over_max = workdir.join("over_max.bin");
        std::fs::File::create(&at_max)?.set_len(ASSET_FILE_MAX_BYTES)?;
        std::fs::File::create(&over_max)?.set_len(ASSET_FILE_MAX_BYTES + 1)?;

        assert_eq!(
            collect_output_globs(&workdir, &["*.bin".to_owned()], usize::MAX)?,
            vec![at_max]
        );
        Ok(())
    }

    #[test]
    fn collect_output_globs_skips_cyclic_directory_symlinks_without_traversing()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir)?;
        let ok = workdir.join("ok.txt");
        std::fs::write(&ok, "ok")?;

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(Path::new("."), workdir.join("a"))?;
            std::os::unix::fs::symlink(Path::new("."), workdir.join("b"))?;
            std::os::unix::fs::symlink(Path::new("/"), workdir.join("host_root"))?;
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(&workdir, workdir.join("a"))?;
            std::os::windows::fs::symlink_dir(&workdir, workdir.join("b"))?;
        }

        let started = std::time::Instant::now();
        let found = collect_output_globs(&workdir, &["**/*".to_owned()], usize::MAX)?;
        assert_eq!(found, vec![ok]);
        assert!(started.elapsed() < Duration::from_secs(2));
        Ok(())
    }

    #[test]
    fn collect_output_globs_handles_glob_metacharacters_in_workdir_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        for folder_name in ["project [1]", "project [unclosed"] {
            let workdir = tmp.path().join(folder_name);
            std::fs::create_dir_all(&workdir)?;
            let note = workdir.join("note.txt");
            std::fs::write(&note, "hello")?;

            assert_eq!(
                collect_output_globs(&workdir, &["*.txt".to_owned()], usize::MAX)?,
                vec![note]
            );
            assert!(matches!(
                collect_output_globs(&workdir, &["[unclosed".to_owned()], usize::MAX),
                Err(ContractError::InvalidInput(_))
            ));
        }
        Ok(())
    }

    #[test]
    fn refuses_empty_tool_access_ticket_var() {
        assert!(is_valid_env_var_name("PROMETHEON_RUN_TICKET"));
        for bad_var in ["", "   ", " BAD_TICKET ", "BAD=VAR", "BAD\0VAR"] {
            assert!(!is_valid_env_var_name(bad_var), "accepted '{bad_var}'");
        }
    }

    #[tokio::test]
    async fn runner_delegates_line_parsing_to_harness_class_and_reports_unknown_event_kinds()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let (bin_dir, workdir, scratch_dir) = (
            tmp.path().join("bin"),
            tmp.path().join("workdir"),
            tmp.path().join("scratch"),
        );
        let log_file = tmp.path().join("logs/opencode.log");
        std::fs::create_dir_all(&bin_dir)?;
        std::fs::create_dir_all(&workdir)?;

        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let provider_script = manifest
            .join("../../tests/fixtures/fake-cli-provider.mjs")
            .canonicalize()?;
        let stream_fixture = manifest
            .join("../../tests/fixtures/streams/opencode.jsonl")
            .canonicalize()?;
        let shim_path = if cfg!(windows) {
            let path = bin_dir.join("opencode.cmd");
            std::fs::write(
                &path,
                format!(
                    "@echo off\r\nnode \"{}\" --provider opencode --no-deliverable %*\r\n",
                    provider_script.display()
                ),
            )?;
            path
        } else {
            let path = bin_dir.join("opencode");
            std::fs::write(
                &path,
                format!(
                    "#!/usr/bin/env sh\nexec node '{}' --provider opencode --no-deliverable \"$@\"\n",
                    provider_script.display()
                ),
            )?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
            }
            path
        };

        let req = HarnessRequest {
            run_id: RunId::from("run-fnd11"),
            node_id: NodeId::from("opencode-worker"),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine {
                program: shim_path.to_string_lossy().into_owned(),
                args: vec![
                    "--stream-fixture".to_owned(),
                    stream_fixture.to_string_lossy().into_owned(),
                    "--unknown-event".to_owned(),
                    "trace_alpha".to_owned(),
                ],
                ..HarnessCommandLine::default()
            },
            output_globs: Vec::new(),
            workdir,
            scratch_dir,
            log_file: log_file.clone(),
            inputs: BTreeMap::new(),
            tool_access: None,
        };

        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
        let outcome = HeadlessHarnessAdapter::default()
            .execute(req, log_tx, CancellationToken::new())
            .await?;

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(
            outcome.token_usage,
            TokenUsage {
                input_tokens: 150,
                output_tokens: 45
            }
        );
        assert_eq!(outcome.stdout_text, "OpenCode stream parsed.");

        let mut system_reports = String::new();
        while let Some(chunk) = log_rx.recv().await {
            if chunk.stream == LogStream::System {
                system_reports.push_str(&String::from_utf8_lossy(&chunk.bytes));
            }
        }
        let expected_report =
            "[harness] 2 unknown stream event(s): telemetry_heartbeat=1, trace_alpha=1";
        assert!(
            system_reports.contains(expected_report),
            "got '{system_reports}'"
        );
        assert!(std::fs::read_to_string(&log_file)?.contains(expected_report));
        assert!(
            system_reports.contains(r#"{"type":"telemetry_heartbeat""#)
                && system_reports.contains(r#"samples: {"type":"trace_alpha""#),
            "got '{system_reports}'"
        );
        Ok(())
    }

    #[tokio::test]
    async fn tool_server_fast_fail_is_armed_only_when_the_run_attaches_one()
    -> Result<(), Box<dyn std::error::Error>> {
        // A broken MCP server from the user's own CLI config, then a normal finish.
        let script = "process.stderr.write(\"MCP client for 'user-server' failed to start\\n\"); \
                      setTimeout(() => process.stdout.write('done\\n'), 300);";
        for attaches in [false, true] {
            let tmp = tempfile::TempDir::new()?;
            let workdir = tmp.path().join("workdir");
            std::fs::create_dir_all(&workdir)?;
            let scratch_files = if attaches {
                vec![ScratchFile {
                    relative_path: "mcp.json".to_owned(),
                    contents: "{}".to_owned(),
                }]
            } else {
                Vec::new()
            };
            let req = HarnessRequest {
                run_id: RunId::from("run-tool-arm"),
                node_id: NodeId::from("tool-arm-node"),
                iteration: 1,
                harness_id: None,
                command_line: HarnessCommandLine {
                    program: "node".to_owned(),
                    args: vec!["-e".to_owned(), script.to_owned()],
                    scratch_files,
                    ..HarnessCommandLine::default()
                },
                output_globs: Vec::new(),
                workdir,
                scratch_dir: tmp.path().join("scratch"),
                log_file: tmp.path().join("logs/tool-arm.log"),
                inputs: BTreeMap::new(),
                tool_access: None,
            };
            let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
            let outcome = HeadlessHarnessAdapter::default()
                .execute(req, log_tx, CancellationToken::new())
                .await;
            match (attaches, outcome) {
                (false, Ok(done)) => {
                    assert_eq!(done.exit_code, 0);
                    assert_eq!(done.stdout_text, "done");
                }
                (true, Err(err)) => {
                    assert!(err.to_string().contains("tool_server_unreachable"), "{err}");
                }
                (_, got) => return Err(format!("attaches={attaches}: {got:?}").into()),
            }
        }
        Ok(())
    }

    #[test]
    fn final_result_text_replaces_intermediate_assistant_messages() {
        let mut summary = StreamSummary::default();
        summary.fold_events(
            StreamSource::Stdout,
            vec![HarnessStreamEvent::Text {
                text: "I'll read the tests first.".to_owned(),
            }],
        );
        summary.fold_events(
            StreamSource::Stdout,
            vec![HarnessStreamEvent::Result {
                text: "Final answer.".to_owned(),
                json: None,
            }],
        );
        assert_eq!(summary.text, "Final answer.");

        // An empty final text (Codex, OpenCode) keeps the accumulated text.
        summary.fold_events(
            StreamSource::Stdout,
            vec![HarnessStreamEvent::Final {
                text: String::new(),
                json: None,
            }],
        );
        assert_eq!(summary.text, "Final answer.");
    }

    #[tokio::test]
    async fn runner_drain_cutoff_keeps_read_output_and_aborts_reader()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(tmp.path().join("cutoff.log"))
            .await?;
        let (reader, mut writer) = tokio::io::duplex(256);
        let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(16);
        let capture = Arc::new(std::sync::Mutex::new(StreamCaptureState::default()));

        let task = tokio::spawn(drain_stream(
            reader,
            None,
            NodeId::from("cutoff-node"),
            LogStream::Stdout,
            log_tx,
            Arc::new(Mutex::new(log_file)),
            Arc::clone(&capture),
        ));

        writer
            .write_all(b"line before cutoff\npartial tail")
            .await?;
        writer.flush().await?;
        tokio::time::sleep(Duration::from_millis(20)).await;

        // Keep `writer` alive so EOF never arrives; drain_reader_task must time out and abort.
        assert!(drain_reader_task(task).await);
        assert_eq!(
            Arc::strong_count(&capture),
            1,
            "reader task must be aborted"
        );
        let summary = finalize_capture_state(&capture, None, LogStream::Stdout);
        assert_eq!(summary.text, "line before cutoff\npartial tail");

        // Clean EOF finishes inside the drain window and reports not cut off.
        let clean_task = tokio::spawn(async {});
        assert!(!drain_reader_task(clean_task).await);
        Ok(())
    }

    #[tokio::test]
    async fn runner_records_drain_cutoff_in_log_without_changing_outcome()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let (workdir, scratch_dir, log_file) = (
            tmp.path().join("workdir"),
            tmp.path().join("scratch"),
            tmp.path().join("logs/slow-consumer.log"),
        );
        std::fs::create_dir_all(&workdir)?;

        let req = HarnessRequest {
            run_id: RunId::from("run-drain-cut"),
            node_id: NodeId::from("slow-consumer-node"),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine {
                program: "node".to_owned(),
                // > 2 * READ_BUFFER_BYTES (4096) guarantees multiple reads so a channel(1) blocks.
                args: vec![
                    "-e".to_owned(),
                    "process.stdout.write('x'.repeat(10000) + '\\n');".to_owned(),
                ],
                ..HarnessCommandLine::default()
            },
            output_globs: Vec::new(),
            workdir,
            scratch_dir,
            log_file: log_file.clone(),
            inputs: BTreeMap::new(),
            tool_access: None,
        };

        // Keep `log_rx` blocked until the cutoff notice is written to `log_file`, then drain
        // inside the 100 ms send timeout so the live log channel receives the notice too.
        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(1);
        let watch_log = log_file.clone();
        let consumer = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
            while tokio::time::Instant::now() < deadline {
                if std::fs::read_to_string(&watch_log)
                    .is_ok_and(|text| text.contains("[harness] output drain cut off"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let mut system_log = String::new();
            while let Some(chunk) = log_rx.recv().await {
                if chunk.stream == LogStream::System {
                    system_log.push_str(&String::from_utf8_lossy(&chunk.bytes));
                }
            }
            system_log
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            HeadlessHarnessAdapter::default().execute(req, log_tx, CancellationToken::new()),
        )
        .await??;
        let system_log = consumer.await?;

        assert_eq!(outcome.exit_code, 0);
        let log_contents = std::fs::read_to_string(&log_file)?;
        assert!(
            log_contents.contains("[harness] output drain cut off"),
            "expected drain cutoff notice in log, got:\n{log_contents}"
        );
        assert!(
            system_log.contains("[harness] output drain cut off"),
            "expected drain cutoff notice on live log channel, got:\n{system_log}"
        );
        Ok(())
    }

    #[derive(Default)]
    struct RecordingProcessSink {
        events: std::sync::Mutex<Vec<TrackedProcessRecord>>,
        open: std::sync::Mutex<BTreeMap<String, TrackedProcessRecord>>,
    }

    #[async_trait]
    impl ProcessRegistrySink for RecordingProcessSink {
        async fn upsert(&self, record: TrackedProcessRecord) -> ContractResult<()> {
            if let Ok(mut events) = self.events.lock() {
                events.push(record.clone());
            }
            if let Ok(mut open) = self.open.lock() {
                open.insert(record.id.clone(), record);
            }
            Ok(())
        }

        async fn remove(&self, process_id: &str) -> ContractResult<()> {
            if let Ok(mut open) = self.open.lock() {
                open.remove(process_id);
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn runner_registers_process_before_streaming_and_removes_on_exit_and_cancel()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let workdir = tmp.path().join("workdir");
        std::fs::create_dir_all(&workdir)?;

        // 1. Normal exit: Launching + Running must be recorded BEFORE first streamed log chunk,
        // and removed once execution finishes.
        let sink = Arc::new(RecordingProcessSink::default());
        let adapter = HeadlessHarnessAdapter::new(100).with_process_registry(sink.clone());
        let req_exit = HarnessRequest {
            run_id: RunId::from("run-reg-exit"),
            node_id: NodeId::from("node-reg-exit"),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine {
                program: if cfg!(windows) { "cmd" } else { "/bin/sh" }.to_owned(),
                args: if cfg!(windows) {
                    vec!["/C".to_owned(), "echo streamed-ok".to_owned()]
                } else {
                    vec!["-c".to_owned(), "echo streamed-ok; sleep 0.05".to_owned()]
                },
                ..HarnessCommandLine::default()
            },
            output_globs: Vec::new(),
            workdir: workdir.clone(),
            scratch_dir: tmp.path().join("scratch-exit"),
            log_file: tmp.path().join("logs/exit.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(16);
        let sink_on_first_chunk = Arc::clone(&sink);
        let first_chunk_snapshot = tokio::spawn(async move {
            let first = log_rx.recv().await?;
            while log_rx.recv().await.is_some() {}
            let history = sink_on_first_chunk.events.lock().ok()?.clone();
            Some((first, history))
        });

        let outcome = adapter
            .execute(req_exit, log_tx, CancellationToken::new())
            .await?;
        assert_eq!(outcome.exit_code, 0);
        assert!(outcome.stdout_text.contains("streamed-ok"));

        let (first_chunk, history_at_stream) = first_chunk_snapshot
            .await?
            .ok_or("expected at least one streamed log chunk")?;
        assert_eq!(first_chunk.stream, LogStream::Stdout);
        assert_eq!(history_at_stream.len(), 2, "got {history_at_stream:?}");
        assert_eq!(history_at_stream[0].state, TrackedProcessState::Launching);
        assert_eq!(history_at_stream[0].pid, None);
        assert_eq!(history_at_stream[1].state, TrackedProcessState::Running);
        assert!(history_at_stream[1].pid.is_some());
        assert!(history_at_stream[1].os_identity.is_some());
        assert!(!history_at_stream[1].executable.contains('/'));
        assert!(
            sink.open.lock().map_err(|e| e.to_string())?.is_empty(),
            "open registry row must be removed on normal exit"
        );

        // 2. Cancellation: row is present while streaming and removed upon cancellation.
        let sink_cancel = Arc::new(RecordingProcessSink::default());
        let adapter_cancel =
            HeadlessHarnessAdapter::new(100).with_process_registry(sink_cancel.clone());
        let req_cancel = HarnessRequest {
            run_id: RunId::from("run-reg-cancel"),
            node_id: NodeId::from("node-reg-cancel"),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine {
                program: if cfg!(windows) { "cmd" } else { "sh" }.to_owned(),
                args: if cfg!(windows) {
                    vec![
                        "/C".to_owned(),
                        "echo ready && ping -n 30 127.0.0.1 >NUL".to_owned(),
                    ]
                } else {
                    vec!["-c".to_owned(), "sleep 30 & echo ready; wait".to_owned()]
                },
                ..HarnessCommandLine::default()
            },
            output_globs: Vec::new(),
            workdir,
            scratch_dir: tmp.path().join("scratch-cancel"),
            log_file: tmp.path().join("logs/cancel.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let cancel = CancellationToken::new();
        let (cancel_log_tx, mut cancel_log_rx) = mpsc::channel::<RawLogChunk>(16);
        let run_fut = tokio::spawn({
            let cancel = cancel.clone();
            async move {
                adapter_cancel
                    .execute(req_cancel, cancel_log_tx, cancel)
                    .await
            }
        });

        let ready_chunk = tokio::time::timeout(Duration::from_secs(3), cancel_log_rx.recv())
            .await?
            .ok_or("expected ready chunk before cancel")?;
        assert!(String::from_utf8_lossy(&ready_chunk.bytes).contains("ready"));
        let active_pid = {
            let open = sink_cancel.open.lock().map_err(|e| e.to_string())?;
            assert_eq!(open.len(), 1);
            let rec = open.values().next().ok_or("missing open row")?;
            assert_eq!(rec.state, TrackedProcessState::Running);
            rec.pid.ok_or("missing running pid")?
        };
        assert!(crate::platform::is_process_alive(active_pid));

        cancel.cancel();
        let cancel_res = tokio::time::timeout(Duration::from_secs(5), run_fut).await??;
        assert!(matches!(cancel_res, Err(ContractError::Cancelled)));
        assert!(
            sink_cancel
                .open
                .lock()
                .map_err(|e| e.to_string())?
                .is_empty(),
            "open registry row must be removed on cancellation"
        );
        assert!(!crate::platform::is_process_alive(active_pid));
        Ok(())
    }
}
