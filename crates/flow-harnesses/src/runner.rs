use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use flow_contracts::{
    ASSET_FILE_MAX_BYTES, CliHarnessBackend, ContractError, ContractResult, EnvChanges,
    HarnessAdapter, HarnessCommandLine, HarnessCommandOutput, HarnessInsideNote, HarnessOutcome,
    HarnessRegistry, HarnessRequest, HarnessRunTimes, HarnessStreamEvent, HarnessTelemetryNote,
    LogStream, NodeId, PlanWindowSample, PlatformServices, ProcessWatchPolicy, QuotaStatus,
    RawLogChunk, ReportedTokens, ScratchFile, StreamSource, SubAgentStreamEvent,
    TelemetryReportingState, TokenUsage, TrackedProcessRecord, TrackedProcessState,
    UnreportedTokens, UsageScope, generate_prefixed_ulid, is_safe_relative_path, now_utc_ms,
    traits::ProcessRegistrySink,
};
use flow_engine::{
    MaskedStream, SECRET_REMOVED_MARK, mask_json_value, mask_secrets, mend_masked_json,
};
use serde_json::Value;
use thiserror::Error;
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::{Mutex, mpsc, oneshot},
    task::{AbortHandle, JoinHandle},
};
use tokio_util::sync::CancellationToken;

use crate::{
    codex_session::{ChildEnv, RecordFollower, last_record_read},
    parser::{detect_tool_server_failure, merge_quota_status, parse_generic_stream_line},
    platform::{
        ProcessTreeGuard, extract_basename, inspect_process_identity, native_platform_services,
        terminate_process_tree,
    },
    process_watch::ProcessWatch,
    registry::{DefaultHarnessRegistry, find_harness_by_binary},
};

/// Default SIGTERM-to-SIGKILL grace period in milliseconds during cancellation cleanup.
pub const DEFAULT_GRACE_PERIOD_MS: u64 = 1_500;

/// Bounded drain window for stdout/stderr readers after the child exits or is terminated.
pub(crate) const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Total wall-clock budget for post-run sub-agent export commands after the parent CLI exits.
pub const DEFAULT_SUB_AGENT_EXPORT_TIMEOUT: Duration = Duration::from_secs(5);
const SUB_AGENT_EXPORT_GRACE_MS: u64 = 200;
const MAX_SUB_AGENT_EXPORTS: usize = 32;
const MAX_EXPORT_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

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

/// Most raw bytes that may wait behind an undecided streamed piece before it counts as removed.
const MAX_PIECE_WAIT_BYTES: usize = 64 * 1024;

/// Maximum bytes buffered for a single unterminated stream line before truncation and discard
/// until the next newline (prevents OOM and quadratic scans on newline-free bursts).
const MAX_STREAM_LINE_BYTES: usize = 4 * 1024 * 1024;

/// RAII guard that aborts every tracked Tokio task handle when dropped so cancelled/dropped
/// runner futures never leak stdin/stdout/stderr pipe tasks.
pub(crate) struct AbortOnDrop {
    handles: Vec<AbortHandle>,
}

impl AbortOnDrop {
    pub(crate) fn from_handles(handles: impl IntoIterator<Item = AbortHandle>) -> Self {
        Self {
            handles: handles.into_iter().collect(),
        }
    }

    pub(crate) fn abort_all(&self) {
        for handle in &self.handles {
            handle.abort();
        }
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// RAII guard around a registered [`TrackedProcessRecord`]. On normal exit [`Self::remove_now`]
/// awaits `sink.remove(&id)` synchronously; if `execute()` is dropped mid-flight, `Drop` spawns
/// best-effort async removal on the active Tokio runtime so process-registry entries never leak.
struct TrackedProcessGuard {
    sink: Option<Arc<dyn ProcessRegistrySink>>,
    record: Option<TrackedProcessRecord>,
}

impl TrackedProcessGuard {
    fn new(
        sink: Option<Arc<dyn ProcessRegistrySink>>,
        record: Option<TrackedProcessRecord>,
    ) -> Self {
        Self { sink, record }
    }

    fn record_mut(&mut self) -> Option<&mut TrackedProcessRecord> {
        self.record.as_mut()
    }

    async fn remove_now(&mut self) {
        if let (Some(sink), Some(rec)) = (self.sink.as_ref(), self.record.take())
            && let Err(err) = sink.remove(&rec.id).await
        {
            let err_text = err.to_string();
            tracing::warn!(
                process_id = %rec.id,
                error = %mask_secrets(&err_text),
                "failed to remove process row"
            );
        }
    }
}

impl Drop for TrackedProcessGuard {
    fn drop(&mut self) {
        if let (Some(sink), Some(rec)) = (self.sink.take(), self.record.take())
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                if let Err(err) = sink.remove(&rec.id).await {
                    let err_text = err.to_string();
                    tracing::warn!(
                        process_id = %rec.id,
                        error = %mask_secrets(&err_text),
                        "failed to remove process row after dropped harness future"
                    );
                }
            });
        }
    }
}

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
    /// The binary was not found and the run has no `PATH` to look it up in: the project's
    /// environment rules held `PATH` back, or the command line removed it.
    #[error(
        "failed to spawn harness binary '{binary}': not found, and this run is given no PATH to look it up in"
    )]
    SpawnWithoutPath { binary: String },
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
        let message = mask_secrets(&value.to_string()).into_owned();
        match value {
            HarnessError::InvalidGlob { .. }
            | HarnessError::InvalidScratchPath { .. }
            | HarnessError::InvalidEnvVarName { .. }
            | HarnessError::InvalidTicketVar
            | HarnessError::InvalidPathPrepend(_) => Self::InvalidInput(message),
            HarnessError::Spawn { .. }
            | HarnessError::SpawnWithoutPath { .. }
            | HarnessError::ProcessGuard(_)
            | HarnessError::ToolServerUnreachable(_)
            | HarnessError::LocalServerUnreachable(_) => Self::Harness(message),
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
    sub_agent_export_timeout: Duration,
    registry: Arc<dyn HarnessRegistry>,
    process_registry: Option<Arc<dyn ProcessRegistrySink>>,
    process_watch: Option<Arc<dyn ProcessWatchPolicy>>,
    /// Isolates each started CLI's process tree.
    platform: Arc<dyn PlatformServices>,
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
            sub_agent_export_timeout: DEFAULT_SUB_AGENT_EXPORT_TIMEOUT,
            registry: Arc::new(DefaultHarnessRegistry::default()),
            process_registry: None,
            process_watch: None,
            platform: native_platform_services(),
        }
    }

    #[must_use]
    pub fn with_registry(registry: Arc<dyn HarnessRegistry>) -> Self {
        Self {
            grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
            sub_agent_export_timeout: DEFAULT_SUB_AGENT_EXPORT_TIMEOUT,
            registry,
            process_registry: None,
            process_watch: None,
            platform: native_platform_services(),
        }
    }

    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only cases
    #[must_use]
    fn with_sub_agent_export_timeout(mut self, timeout: Duration) -> Self {
        self.sub_agent_export_timeout = timeout;
        self
    }

    /// Starts each CLI through `platform` instead of this computer's own backend.
    #[must_use]
    pub fn with_platform(mut self, platform: Arc<dyn PlatformServices>) -> Self {
        self.platform = platform;
        self
    }

    #[must_use]
    pub fn with_process_registry(mut self, sink: Arc<dyn ProcessRegistrySink>) -> Self {
        self.process_registry = Some(sink);
        self
    }

    /// Watches each run's processes under `policy` and sends the long ones and those left
    /// running as `HarnessInsideNote` lines. Without it: no task, no listing, no note.
    #[must_use]
    pub fn with_process_watch(mut self, policy: Arc<dyn ProcessWatchPolicy>) -> Self {
        self.process_watch = Some(policy);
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
            let err_text = err.to_string();
            tracing::warn!(
                process_id = %rec.id,
                error = %mask_secrets(&err_text),
                "failed to remove process row"
            );
        }
    }
}

/// Pure folded summary of [`HarnessStreamEvent`]s produced across a harness invocation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamSummary {
    pub token_usage: TokenUsage,
    /// The counts as the CLI reported them: each `None` until a report holds it, never 0 in its
    /// place (FTR-USAGE).
    pub reported_tokens: ReportedTokens,
    /// The tool calls the stream showed.
    pub tool_calls: u32,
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
    /// Where the message being written starts in `text`, once the class marks the end of its
    /// CLI's messages ([`HarnessStreamEvent::MessageEnded`]).
    message_start: usize,
    /// The last message that had words, once the class marked one: the answer handed in, cut
    /// from the end of the CLI's final answer ([`Self::answer_of`]). Always `None` for a class
    /// that marks no message, whose final answer stands as it is.
    last_message: Option<String>,
    /// At least one usage report was folded (a report of zero tokens counts too).
    any_usage: bool,
    /// The session id of the first `SessionStarted`, for the session record follower.
    session_id: Option<String>,
    /// Distinct child sub-agent refs observed on the stream, in first-seen order.
    sub_agent_refs: Vec<String>,
    /// The newest reading of each plan window the CLI printed, by key (FTR-METER).
    pub plan_windows: Vec<PlanWindowSample>,
}

/// Folds one reported count: a delta adds, a total replaces; a count not reported changes
/// nothing, so a count no report held stays `None`.
fn fold_count(slot: &mut Option<u64>, value: Option<u64>, scope: UsageScope) {
    if let Some(value) = value {
        *slot = Some(match scope {
            UsageScope::Delta => slot.unwrap_or(0).saturating_add(value),
            UsageScope::Total => value,
        });
    }
}

impl StreamSummary {
    /// The agent turns the CLI's final result reports (`num_turns`); `None` when it reports none.
    #[must_use]
    pub fn agent_turns(&self) -> Option<u32> {
        let turns = self.result_json.as_ref()?.get("num_turns")?.as_u64()?;
        u32::try_from(turns).ok()
    }

    /// Ends the message being written: kept as the last message when it had words.
    fn end_message(&mut self) {
        if let Some(message) = self.text.get(self.message_start..)
            && !message.trim().is_empty()
        {
            self.last_message = Some(message.to_owned());
        }
        self.message_start = self.text.len();
    }

    /// The answer the run hands in for the CLI's final answer `text`: the last message that had
    /// words, cut from the end of `text`, when the class marks messages and `text` joins more
    /// than that one (Antigravity's `result.response`); `text` as it is otherwise, also when it
    /// does not end with that message.
    fn answer_of(&self, text: String) -> String {
        let Some(last) = self.last_message.as_deref().map(str::trim) else {
            return text;
        };
        let whole = text.trim_end();
        let start = whole.len().saturating_sub(last.len());
        match text.get(..start) {
            Some(before) if whole.ends_with(last) && !before.trim().is_empty() => {
                text.get(start..).unwrap_or_default().to_owned()
            }
            Some(_) | None => text,
        }
    }

    fn record_sub_agent_ref(&mut self, cli_ref: String) {
        if !cli_ref.is_empty()
            && self.sub_agent_refs.len() < MAX_SUB_AGENT_EXPORTS
            && !self.sub_agent_refs.contains(&cli_ref)
        {
            self.sub_agent_refs.push(cli_ref);
        }
    }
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
                HarnessStreamEvent::MessageEnded => self.end_message(),
                HarnessStreamEvent::Usage {
                    usage,
                    scope,
                    cached_input_tokens,
                    not_reported,
                    ..
                } => {
                    self.any_usage = true;
                    let left_out = |f: fn(UnreportedTokens) -> bool| not_reported.is_some_and(f);
                    let reported = &mut self.reported_tokens;
                    let input = (!left_out(UnreportedTokens::input)).then_some(usage.input_tokens);
                    let output =
                        (!left_out(UnreportedTokens::output)).then_some(usage.output_tokens);
                    fold_count(&mut reported.input_tokens, input, scope);
                    fold_count(&mut reported.output_tokens, output, scope);
                    fold_count(&mut reported.cached_tokens, cached_input_tokens, scope);
                    match scope {
                        UsageScope::Delta => {
                            self.token_usage = self.token_usage.saturating_add(&usage);
                        }
                        UsageScope::Total => {
                            self.token_usage = usage;
                        }
                    }
                }
                HarnessStreamEvent::SessionStarted { session_id, .. } => {
                    self.session_id.get_or_insert(session_id);
                }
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
                        // A successful result after a limit hit: the run went on, so the hit
                        // that came before it is at most a warning.
                        if is_result && matches!(self.quota_status, QuotaStatus::Exhausted { .. }) {
                            let message = "A limit was hit before the run answered.".to_owned();
                            self.quota_status = QuotaStatus::Warning { message };
                        }
                        if let Some(val) = json {
                            self.result_json = Some(val);
                        }
                        // The final answer replaces the intermediate assistant messages; where the
                        // class marks messages, only the last one is the answer.
                        if !text.is_empty() {
                            if self.last_message.is_some() {
                                self.end_message();
                            }
                            self.has_text_line = true;
                            self.text = self.answer_of(text);
                            self.message_start = self.text.len();
                        }
                    }
                }
                HarnessStreamEvent::Unknown { kind }
                | HarnessStreamEvent::UnknownEvent { kind, .. } => {
                    self.unknown_event_count = self.unknown_event_count.saturating_add(1);
                    let entry = self.unknown_event_kinds.entry(kind).or_insert(0);
                    *entry = entry.saturating_add(1);
                }
                HarnessStreamEvent::ToolCall { .. } => {
                    self.tool_calls = self.tool_calls.saturating_add(1);
                }
                HarnessStreamEvent::PlanWindow { sample } => {
                    self.plan_windows
                        .retain(|kept| kept.window_key != sample.window_key);
                    self.plan_windows.push(sample);
                }
                HarnessStreamEvent::Reasoning { .. }
                | HarnessStreamEvent::ReasoningDelta { .. }
                | HarnessStreamEvent::ToolResult { .. }
                | HarnessStreamEvent::LogLine { .. }
                | HarnessStreamEvent::Asset { .. }
                | HarnessStreamEvent::LimitHit { .. }
                | HarnessStreamEvent::Conversation { .. } => {}
            }
        }
    }

    #[must_use]
    pub fn merge(mut stdout: Self, stderr: Self) -> Self {
        stdout.any_usage |= stderr.any_usage;
        stdout.token_usage = stdout.token_usage.saturating_add(&stderr.token_usage);
        let (out, err) = (&mut stdout.reported_tokens, stderr.reported_tokens);
        fold_count(&mut out.input_tokens, err.input_tokens, UsageScope::Delta);
        fold_count(&mut out.output_tokens, err.output_tokens, UsageScope::Delta);
        fold_count(&mut out.cached_tokens, err.cached_tokens, UsageScope::Delta);
        stdout.tool_calls = stdout.tool_calls.saturating_add(stderr.tool_calls);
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
        for sub_ref in stderr.sub_agent_refs {
            stdout.record_sub_agent_ref(sub_ref);
        }
        for window in stderr.plan_windows {
            stdout
                .plan_windows
                .retain(|kept| kept.window_key != window.window_key);
            stdout.plan_windows.push(window);
        }
        stdout
    }

    #[must_use]
    pub fn unknown_events_report(&self) -> Option<String> {
        if self.unknown_event_count == 0 {
            return None;
        }
        let mut out = format!(
            "[harness] {} unknown stream event(s): ",
            self.unknown_event_count
        );
        for (idx, (kind, count)) in self.unknown_event_kinds.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            let _ = fmt::Write::write_fmt(&mut out, format_args!("{kind}={count}"));
        }
        if !self.unknown_event_samples.is_empty() {
            out.push_str("; samples: ");
            for (idx, sample) in self.unknown_event_samples.iter().enumerate() {
                if idx > 0 {
                    out.push_str(" | ");
                }
                out.push_str(sample);
            }
        }
        Some(out)
    }
}

fn is_valid_env_var_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.contains('=') && !name.contains('\0')
}

/// The first step of a run's environment: all of the user's variables when `inherit_only` is
/// `None` (as before), otherwise none (`env_clear`) but the listed names, each read here from
/// the daemon's own environment (a name it does not have is skipped). Answers the `PATH` the
/// child inherits. A value goes into `cmd` only: never into an error, a log or a return value
/// other than `PATH`.
fn inherit_env(
    cmd: &mut Command,
    inherit_only: Option<&[String]>,
) -> Result<Option<OsString>, HarnessError> {
    let Some(names) = inherit_only else {
        return Ok(std::env::var_os("PATH"));
    };
    cmd.env_clear();
    let mut path = None;
    for name in names {
        if !is_valid_env_var_name(name) {
            return Err(HarnessError::InvalidEnvVarName { name: name.clone() });
        }
        let Some(value) = std::env::var_os(name) else {
            continue;
        };
        if name.eq_ignore_ascii_case("PATH") {
            path = Some(value.clone());
        }
        cmd.env(name, value);
    }
    Ok(path)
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
                pattern = %mask_secrets(pattern),
                "skipping output glob outside workspace"
            );
            continue;
        }
        glob::Pattern::new(&normalized).map_err(|err| HarnessError::InvalidGlob {
            pattern: mask_secrets(pattern).into_owned(),
            message: mask_secrets(&err.to_string()).into_owned(),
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
                        pattern: mask_secrets(pattern).into_owned(),
                        message: mask_secrets(&err.to_string()).into_owned(),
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
                    let warn_unreadable = |err: &std::io::Error| {
                        let err_text = err.to_string();
                        tracing::warn!(
                            pattern = %mask_secrets(pattern),
                            error = %mask_secrets(&err_text),
                            "skipping unreadable glob entry"
                        );
                    };
                    match std::fs::read_dir(&full_dir) {
                        Ok(iter) => {
                            for entry_res in iter {
                                match entry_res {
                                    Ok(entry) => match entry.file_type() {
                                        Ok(ft) if !ft.is_symlink() => {
                                            entries.push((entry.file_name(), ft));
                                        }
                                        Ok(_) => {}
                                        Err(err) => warn_unreadable(&err),
                                    },
                                    Err(err) => warn_unreadable(&err),
                                }
                            }
                        }
                        Err(err) => warn_unreadable(&err),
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
    u64::try_from(now_utc_ms()).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PieceKind {
    Text = 0,
    Reasoning = 1,
}

#[derive(Default)]
struct PieceAccumulator {
    stream: MaskedStream,
    emitted: Vec<u8>,
    force_removed: bool,
}

struct HeldLine {
    raw: Vec<u8>,
    pieces: Vec<(PieceKind, String)>,
}

enum EmittedChunk {
    Stream(Vec<u8>),
    SystemLine(&'static str),
}

fn push_stream_bytes(out: &mut Vec<EmittedChunk>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if let Some(EmittedChunk::Stream(buf)) = out.last_mut() {
        buf.extend_from_slice(bytes);
    } else {
        out.push(EmittedChunk::Stream(bytes.to_vec()));
    }
}

fn count_and_replace_matching_string(value: &mut Value, target: &str, replacement: &str) -> usize {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
        Value::String(text) => {
            if text == target {
                replacement.clone_into(text);
                1
            } else {
                0
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .map(|item| count_and_replace_matching_string(item, target, replacement))
            .sum(),
        Value::Object(map) => map
            .values_mut()
            .map(|val| count_and_replace_matching_string(val, target, replacement))
            .sum(),
    }
}

fn rebuild_piece_line(raw_line: &[u8], piece: &str, replacement: &str) -> Option<Vec<u8>> {
    let (body, ending): (&[u8], &[u8]) = if let Some(b) = raw_line.strip_suffix(b"\r\n") {
        (b, b"\r\n")
    } else if let Some(b) = raw_line.strip_suffix(b"\n") {
        (b, b"\n")
    } else {
        (raw_line, b"")
    };
    let mut doc: Value = serde_json::from_str(std::str::from_utf8(body).ok()?).ok()?;
    if count_and_replace_matching_string(&mut doc, piece, replacement) != 1 {
        return None;
    }
    let mut out = serde_json::to_vec(&doc).ok()?;
    out.extend_from_slice(ending);
    Some(out)
}

fn emit_rebuilt_or_mark(raw: &[u8], piece: &str, bytes: &[u8], out: &mut Vec<EmittedChunk>) {
    let replacement = String::from_utf8_lossy(bytes);
    match rebuild_piece_line(raw, piece, &replacement) {
        Some(rebuilt) => push_stream_bytes(out, &rebuilt),
        None => out.push(EmittedChunk::SystemLine(SECRET_REMOVED_MARK)),
    }
}

#[derive(Default)]
struct PieceLineFilter {
    accs: [PieceAccumulator; 2],
    waiting: Vec<HeldLine>,
    waiting_bytes: usize,
}

impl PieceLineFilter {
    fn is_holding(&self) -> bool {
        self.accs.iter().any(|acc| acc.stream.is_holding())
    }

    fn feed_line(
        &mut self,
        raw: Vec<u8>,
        pieces: Vec<(PieceKind, String)>,
        out: &mut Vec<EmittedChunk>,
    ) {
        if self.waiting.is_empty() && !self.is_holding() {
            if pieces.is_empty() {
                push_stream_bytes(out, &raw);
                return;
            }
            if let [(kind, piece)] = pieces.as_slice() {
                let acc = &mut self.accs[*kind as usize];
                let emitted = acc.stream.push(piece.as_bytes());
                if !acc.stream.is_holding() {
                    if acc.stream.take_removed() {
                        emit_rebuilt_or_mark(&raw, piece, &emitted, out);
                    } else {
                        push_stream_bytes(out, &raw);
                    }
                    return;
                }
                acc.emitted.extend_from_slice(&emitted);
                self.enqueue(HeldLine { raw, pieces }, out);
                return;
            }
        }
        for (kind, piece) in &pieces {
            let acc = &mut self.accs[*kind as usize];
            let emitted = acc.stream.push(piece.as_bytes());
            acc.emitted.extend_from_slice(&emitted);
        }
        self.enqueue(HeldLine { raw, pieces }, out);
    }

    fn enqueue(&mut self, line: HeldLine, out: &mut Vec<EmittedChunk>) {
        self.waiting_bytes += line.raw.len();
        self.waiting.push(line);
        if !self.is_holding() {
            self.flush_waiting(out);
        } else if self.waiting_bytes > MAX_PIECE_WAIT_BYTES {
            for acc in &mut self.accs {
                if acc.stream.is_holding() {
                    let undecided = acc.stream.finish();
                    let already_removed = acc.stream.take_removed();
                    if !undecided.is_empty() || !already_removed {
                        acc.emitted
                            .extend_from_slice(SECRET_REMOVED_MARK.as_bytes());
                    }
                    acc.force_removed = true;
                }
            }
            self.flush_waiting(out);
        }
    }

    fn finish_all(&mut self, out: &mut Vec<EmittedChunk>) {
        for acc in &mut self.accs {
            let tail = acc.stream.finish();
            acc.emitted.extend_from_slice(&tail);
        }
        if !self.waiting.is_empty() {
            self.flush_waiting(out);
        }
    }

    fn flush_waiting(&mut self, out: &mut Vec<EmittedChunk>) {
        let mut removed = [false; 2];
        let mut emitted: [Vec<u8>; 2] = Default::default();
        for idx in [0, 1] {
            removed[idx] = std::mem::take(&mut self.accs[idx].force_removed)
                || self.accs[idx].stream.take_removed();
            emitted[idx] = std::mem::take(&mut self.accs[idx].emitted);
        }
        let held = std::mem::take(&mut self.waiting);
        self.waiting_bytes = 0;

        if (removed[0] || removed[1])
            && held.iter().any(|l| {
                l.pieces.iter().any(|(k, _)| *k == PieceKind::Text)
                    && l.pieces.iter().any(|(k, _)| *k == PieceKind::Reasoning)
            })
        {
            removed = [true, true];
        }
        let last_of = |kind: PieceKind| {
            held.iter()
                .rposition(|l| l.pieces.iter().any(|(k, _)| *k == kind))
        };
        let last_idx = [
            removed[0].then(|| last_of(PieceKind::Text)).flatten(),
            removed[1].then(|| last_of(PieceKind::Reasoning)).flatten(),
        ];
        let has_multi = |kind: PieceKind| {
            held.iter()
                .any(|l| l.pieces.len() > 1 && l.pieces.iter().any(|(k, _)| *k == kind))
        };
        let multi = [has_multi(PieceKind::Text), has_multi(PieceKind::Reasoning)];

        for (idx, line) in held.into_iter().enumerate() {
            if !line.pieces.iter().any(|(k, _)| removed[*k as usize]) {
                push_stream_bytes(out, &line.raw);
            } else if let [(kind, piece)] = line.pieces.as_slice()
                && !multi[*kind as usize]
                && last_idx[*kind as usize] == Some(idx)
            {
                emit_rebuilt_or_mark(&line.raw, piece, &emitted[*kind as usize], out);
            } else if last_idx[0] == Some(idx) || last_idx[1] == Some(idx) {
                out.push(EmittedChunk::SystemLine(SECRET_REMOVED_MARK));
            }
        }
    }
}

/// Parses one line into `acc` and returns `(tool_server_failed, streamed_pieces)`. With
/// `detect_tool_failure`, the boolean is `true` on the first line reporting that an MCP tool
/// server did not attach, so the caller can stop the run at once.
fn process_parsed_line(
    acc: &mut StreamSummary,
    harness: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
    raw_line: &[u8],
    detect_tool_failure: bool,
) -> (bool, Vec<(PieceKind, String)>) {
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
    let mut pieces = Vec::new();
    for event in &events {
        match event {
            HarnessStreamEvent::TextDelta { text } => {
                pieces.push((PieceKind::Text, text.clone()));
            }
            HarnessStreamEvent::ReasoningDelta { text } => {
                pieces.push((PieceKind::Reasoning, text.clone()));
            }
            HarnessStreamEvent::Text { .. }
            | HarnessStreamEvent::MessageEnded
            | HarnessStreamEvent::Reasoning { .. }
            | HarnessStreamEvent::ToolCall { .. }
            | HarnessStreamEvent::ToolResult { .. }
            | HarnessStreamEvent::LogLine { .. }
            | HarnessStreamEvent::Usage { .. }
            | HarnessStreamEvent::Asset { .. }
            | HarnessStreamEvent::Quota { .. }
            | HarnessStreamEvent::PlanWindow { .. }
            | HarnessStreamEvent::LimitHit { .. }
            | HarnessStreamEvent::Conversation { .. }
            | HarnessStreamEvent::SessionStarted { .. }
            | HarnessStreamEvent::Result { .. }
            | HarnessStreamEvent::Final { .. }
            | HarnessStreamEvent::Error { .. }
            | HarnessStreamEvent::Unknown { .. }
            | HarnessStreamEvent::UnknownEvent { .. } => {}
        }
    }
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
    if let Some(backend) = harness
        && backend.reports_sub_agents()
    {
        for sub_event in backend.parse_sub_agent_line(clean_line, source) {
            let cli_ref = match sub_event {
                SubAgentStreamEvent::Started(s) => s.cli_ref,
                SubAgentStreamEvent::Activity { cli_ref, .. } => cli_ref,
                SubAgentStreamEvent::Ended(e) => e.cli_ref,
            };
            acc.record_sub_agent_ref(cli_ref);
        }
    }
    let tool_failed = if detect_tool_failure && acc.tool_server_failure.is_none() {
        acc.tool_server_failure = detect_tool_server_failure(clean_line, source);
        acc.tool_server_failure.is_some()
    } else {
        false
    };
    (tool_failed, pieces)
}

#[derive(Default)]
struct StreamCaptureState {
    summary: StreamSummary,
    /// When this stream gave its first bytes.
    first_output_at: Option<i64>,
    pending_line: Vec<u8>,
    /// Next byte offset in `pending_line` to scan for `\n` so incremental chunks stay O(N).
    pending_scan_from: usize,
    /// Set once an unterminated line exceeds [`MAX_STREAM_LINE_BYTES`]; subsequent bytes are
    /// skipped in O(1) memory until the next `\n`.
    discarding_oversized_line: bool,
    pending_tail_parsed: bool,
    masked: MaskedStream,
    pieces: PieceLineFilter,
    stream_finished: bool,
    /// Signalled when this stream reports that an MCP tool server did not attach. Set only when
    /// the run attaches a tool server, so a broken server from the user's own CLI config is ignored.
    tool_failure_tx: Option<mpsc::Sender<()>>,
    /// Gets the CLI's session id once this stream reports it. Set only when a session record
    /// follower waits for it.
    session_tx: Option<oneshot::Sender<String>>,
}

fn lock_capture_state(
    state: &std::sync::Mutex<StreamCaptureState>,
) -> std::sync::MutexGuard<'_, StreamCaptureState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn process_complete_line(
    state: &mut StreamCaptureState,
    backend_ref: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
    line_bytes: Vec<u8>,
    out: &mut Vec<EmittedChunk>,
) {
    let without_nl = line_bytes.strip_suffix(b"\n").unwrap_or(&line_bytes);
    let armed = state.tool_failure_tx.is_some();
    let (tool_failed, line_pieces) =
        process_parsed_line(&mut state.summary, backend_ref, stream, without_nl, armed);
    if tool_failed && let Some(tx) = &state.tool_failure_tx {
        let _ = tx.try_send(());
    }
    if backend_ref.is_some() {
        state.pieces.feed_line(line_bytes, line_pieces, out);
    }
}

fn ingest_masked_bytes(
    state: &mut StreamCaptureState,
    backend_ref: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
    masked_bytes: &[u8],
) -> Vec<EmittedChunk> {
    let mut out = Vec::new();
    if backend_ref.is_none() {
        push_stream_bytes(&mut out, masked_bytes);
    }
    let mut remaining = masked_bytes;
    while !remaining.is_empty() {
        if state.discarding_oversized_line {
            if let Some(nl_pos) = remaining.iter().position(|&b| b == b'\n') {
                state.discarding_oversized_line = false;
                remaining = remaining.get(nl_pos + 1..).unwrap_or_default();
                continue;
            }
            break;
        }

        // Process at most enough bytes to keep `pending_line` bounded to `MAX_STREAM_LINE_BYTES`.
        let room = MAX_STREAM_LINE_BYTES.saturating_sub(state.pending_line.len());
        let step_len = remaining.len().min(room.max(1));
        let step = remaining.get(..step_len).unwrap_or_default();
        remaining = remaining.get(step_len..).unwrap_or_default();

        let prev_len = state.pending_line.len();
        state.pending_line.extend_from_slice(step);
        let mut cursor = 0_usize;
        let mut search_from = state.pending_scan_from.min(prev_len);

        while let Some(rel_pos) = state
            .pending_line
            .get(search_from..)
            .and_then(|slice| slice.iter().position(|&byte| byte == b'\n'))
        {
            let newline_pos = search_from + rel_pos;
            let line_bytes = state
                .pending_line
                .get(cursor..=newline_pos)
                .unwrap_or_default()
                .to_vec();
            process_complete_line(state, backend_ref, stream, line_bytes, &mut out);
            cursor = newline_pos + 1;
            search_from = cursor;
        }

        if cursor > 0 {
            state.pending_line.drain(..cursor);
        }

        if state.pending_line.len() >= MAX_STREAM_LINE_BYTES {
            // Drop the oversized unterminated line from structured line parsing so a single
            // multi-megabyte blob cannot bloat `pending_line` or `StreamSummary`, while still
            // emitting the bounded raw prefix to the log pipeline for harness streams.
            let truncated = std::mem::take(&mut state.pending_line);
            state.pending_scan_from = 0;
            state.discarding_oversized_line = true;
            if backend_ref.is_some() {
                state.pieces.feed_line(truncated, Vec::new(), &mut out);
            }
        } else {
            state.pending_scan_from = state.pending_line.len();
        }
    }
    if let Some(id) = &state.summary.session_id
        && let Some(tx) = state.session_tx.take()
    {
        let _ = tx.send(id.clone());
    }
    out
}

fn finish_stream_capture(
    state: &mut StreamCaptureState,
    backend_ref: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
) -> Vec<EmittedChunk> {
    if state.stream_finished {
        return Vec::new();
    }
    state.stream_finished = true;
    let tail = state.masked.finish();
    let mut out = if tail.is_empty() {
        Vec::new()
    } else {
        ingest_masked_bytes(state, backend_ref, stream, &tail)
    };
    state.pending_scan_from = 0;
    state.discarding_oversized_line = false;
    if !state.pending_line.is_empty() && !state.pending_tail_parsed {
        state.pending_tail_parsed = true;
        let final_line = std::mem::take(&mut state.pending_line);
        process_complete_line(state, backend_ref, stream, final_line, &mut out);
        if let Some(id) = &state.summary.session_id
            && let Some(tx) = state.session_tx.take()
        {
            let _ = tx.send(id.clone());
        }
    }
    if backend_ref.is_some() {
        state.pieces.finish_all(&mut out);
    }
    out
}

fn take_unfinished_chunks(
    state: &std::sync::Mutex<StreamCaptureState>,
    harness: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
) -> Vec<EmittedChunk> {
    let mut captured = lock_capture_state(state);
    finish_stream_capture(&mut captured, harness, stream)
}

fn finalize_capture_state(
    state: &std::sync::Mutex<StreamCaptureState>,
    harness: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
) -> StreamSummary {
    let mut guard = lock_capture_state(state);
    let _ = finish_stream_capture(&mut guard, harness, stream);
    std::mem::take(&mut *guard).summary
}

async fn write_and_send_emitted_chunks(
    node_id: &NodeId,
    stream: LogStream,
    chunks: Vec<EmittedChunk>,
    log_file: &Mutex<File>,
    log_tx: &mpsc::Sender<RawLogChunk>,
    send_timeout: Option<Duration>,
) {
    for item in chunks {
        let chunk = match item {
            EmittedChunk::Stream(bytes) => {
                if bytes.is_empty() {
                    continue;
                }
                RawLogChunk {
                    node_id: node_id.clone(),
                    stream,
                    bytes,
                    timestamp_unix_ms: now_unix_ms(),
                }
            }
            EmittedChunk::SystemLine(text) => system_chunk(node_id, text),
        };
        {
            let mut file = log_file.lock().await;
            if let Err(err) = file.write_all(&chunk.bytes).await {
                tracing::warn!(
                    node_id = %node_id,
                    error = %err,
                    "failed to write harness bytes to log file"
                );
            }
            if chunk.stream == LogStream::System {
                let _ = file.flush().await;
            }
        }
        match send_timeout {
            Some(timeout) => {
                let _ = tokio::time::timeout(timeout, log_tx.send(chunk)).await;
            }
            None => {
                let _ = log_tx.send(chunk).await;
            }
        }
    }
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
                let chunks = {
                    let mut state = lock_capture_state(&capture);
                    state.first_output_at.get_or_insert_with(now_utc_ms);
                    let emitted = state.masked.push(&read_buf[..bytes_read]);
                    if emitted.is_empty() {
                        Vec::new()
                    } else {
                        ingest_masked_bytes(&mut state, backend_ref, stream, &emitted)
                    }
                };
                write_and_send_emitted_chunks(&node_id, stream, chunks, &log_file, &log_tx, None)
                    .await;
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

    let tail_chunks = {
        let mut state = lock_capture_state(&capture);
        finish_stream_capture(&mut state, backend_ref, stream)
    };
    write_and_send_emitted_chunks(&node_id, stream, tail_chunks, &log_file, &log_tx, None).await;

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
    let chunk = system_chunk(node_id, text);
    {
        let mut file = log_file.lock().await;
        let _ = file.write_all(&chunk.bytes).await;
        let _ = file.flush().await;
    }
    let _ = log_tx.send(chunk).await;
}

async fn read_pipe_bounded<R: AsyncRead + Unpin>(mut reader: R, limit: usize) -> Vec<u8> {
    let (mut out, mut buf) = (Vec::new(), [0_u8; READ_BUFFER_BYTES]);
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n.min(limit.saturating_sub(out.len()))]);
    }
    out
}

async fn collect_export_reader(task: Option<JoinHandle<Vec<u8>>>) -> Vec<u8> {
    let Some(mut task) = task else {
        return Vec::new();
    };
    if let Ok(Ok(bytes)) = tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut task).await {
        return bytes;
    }
    task.abort();
    let _ = task.await;
    Vec::new()
}

struct ExportRunContext<'a> {
    backend: &'a dyn CliHarnessBackend,
    parent_program: &'a str,
    workdir: &'a Path,
    scratch_dir: &'a Path,
    parent_env: &'a EnvChanges,
}

impl HeadlessHarnessAdapter {
    async fn run_sub_agent_export_once(
        &self,
        ctx: &ExportRunContext<'_>,
        export_cmd: &HarnessCommandLine,
        deadline: tokio::time::Instant,
        cancel: &CancellationToken,
    ) -> Option<HarnessCommandOutput> {
        let bin = if export_cmd.program == ctx.backend.binary_name() {
            ctx.parent_program
        } else {
            export_cmd.program.as_str()
        };
        let mut cmd = Command::new(bin);
        cmd.args(&export_cmd.args)
            .current_dir(ctx.workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("TMPDIR", ctx.scratch_dir)
            .env("TEMP", ctx.scratch_dir)
            .env("TMP", ctx.scratch_dir);
        let mut path = std::env::var_os("PATH");
        for env in [
            &ctx.backend.clean_run_env(),
            ctx.parent_env,
            &export_cmd.env,
        ] {
            apply_env_changes(&mut cmd, &mut path, env).ok()?;
        }
        self.platform.isolate(cmd.as_std_mut());
        let mut child = cmd.spawn().ok()?;
        let Ok(mut guard) = ProcessTreeGuard::attach(&child) else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return None;
        };
        let out_task = child
            .stdout
            .take()
            .map(|r| tokio::spawn(read_pipe_bounded(r, MAX_EXPORT_OUTPUT_BYTES)));
        let err_task = child
            .stderr
            .take()
            .map(|r| tokio::spawn(read_pipe_bounded(r, MAX_EXPORT_OUTPUT_BYTES)));
        let _abort_readers = AbortOnDrop::from_handles(
            [&out_task, &err_task]
                .into_iter()
                .flatten()
                .map(JoinHandle::abort_handle),
        );
        let wait_res = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            res = tokio::time::timeout_at(deadline, child.wait()) => Some(res),
        };
        let grace = self.grace_period_ms.min(SUB_AGENT_EXPORT_GRACE_MS);
        terminate_process_tree(&mut child, &mut guard, grace).await;
        let (stdout, stderr) = tokio::join!(
            collect_export_reader(out_task),
            collect_export_reader(err_task)
        );
        let (exit_code, timed_out) = match wait_res? {
            Ok(Ok(status)) => (status.code(), false),
            Ok(Err(_)) => return None,
            Err(_) => (None, true),
        };
        Some(HarnessCommandOutput {
            exit_code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            timed_out,
        })
    }

    async fn collect_post_run_sub_agent_exports(
        &self,
        ctx: &ExportRunContext<'_>,
        parent_session_id: Option<&str>,
        sub_agent_refs: &[String],
        cancel: &CancellationToken,
    ) -> Vec<SubAgentStreamEvent> {
        let mut visited: BTreeSet<String> =
            parent_session_id.map(str::to_owned).into_iter().collect();
        let mut queue = VecDeque::new();
        for sub_ref in sub_agent_refs {
            if visited.len() < MAX_SUB_AGENT_EXPORTS && visited.insert(sub_ref.clone()) {
                queue.push_back(sub_ref.clone());
            }
        }
        let deadline = tokio::time::Instant::now() + self.sub_agent_export_timeout;
        let mut collected = Vec::new();
        while let Some(sub_ref) = queue.pop_front() {
            if cancel.is_cancelled() || tokio::time::Instant::now() >= deadline {
                break;
            }
            let Some(cmd) = ctx.backend.sub_agent_export_command(&sub_ref) else {
                continue;
            };
            let Some(out) = self
                .run_sub_agent_export_once(ctx, &cmd, deadline, cancel)
                .await
            else {
                continue;
            };
            let events = ctx
                .backend
                .parse_sub_agent_export(&sub_ref, parent_session_id, &out);
            for ev in &events {
                if let SubAgentStreamEvent::Started(s) = ev
                    && visited.len() < MAX_SUB_AGENT_EXPORTS
                    && visited.insert(s.cli_ref.clone())
                {
                    queue.push_back(s.cli_ref.clone());
                }
            }
            collected.extend(events);
        }
        collected
    }
}

/// One runner line (`text` has no line end) as a chunk of the live log channel's System stream.
pub(crate) fn system_chunk(node_id: &NodeId, text: &str) -> RawLogChunk {
    let masked = mask_secrets(text);
    RawLogChunk {
        node_id: node_id.clone(),
        stream: LogStream::System,
        bytes: format!("{masked}\n").into_bytes(),
        timestamp_unix_ms: now_unix_ms(),
    }
}

/// The answer as the step reads it: masked, and JSON again where the stream's mask, which runs
/// before the answer is parsed, left a bare mark in a JSON answer ([`mend_masked_json`]).
fn masked_answer_text(text: &str) -> String {
    let masked = mask_secrets(text);
    mend_masked_json(&masked).into_owned()
}

/// The CLI's result object masked value by value ([`mask_json_value`]), each string that holds
/// a JSON answer mended as [`masked_answer_text`] mends the answer.
fn masked_result_json(value: Value) -> Value {
    fn mend(value: &mut Value) {
        match value {
            Value::String(text) => {
                if let Cow::Owned(mended) = mend_masked_json(text) {
                    *text = mended;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(mend),
            Value::Object(map) => map.values_mut().for_each(mend),
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }
    let mut value = mask_json_value(value);
    mend(&mut value);
    value
}

fn mask_quota_status(status: QuotaStatus) -> QuotaStatus {
    match status {
        QuotaStatus::Healthy => QuotaStatus::Healthy,
        QuotaStatus::Warning { message } => QuotaStatus::Warning {
            message: mask_secrets(&message).into_owned(),
        },
        QuotaStatus::Exhausted {
            provider,
            reset_unix_ms,
        } => QuotaStatus::Exhausted {
            provider: mask_secrets(&provider).into_owned(),
            reset_unix_ms,
        },
    }
}

/// How long a cut run waits to hand its last telemetry note to the live log channel.
const CUT_NOTE_SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// The last telemetry note of a cut run: what the session record follower read after its last
/// note, and the totals folded from the CLI's stream when at least one usage report was folded
/// (`partial`). `None` when it would say nothing.
fn cut_note_line(events: Vec<HarnessStreamEvent>, partial: Option<TokenUsage>) -> Option<String> {
    if events.is_empty() && partial.is_none() {
        return None;
    }
    let times = None;
    HarnessTelemetryNote {
        events,
        partial,
        times,
    }
    .to_log_line()
}

/// Sends the last telemetry note of a run whose `execute` future is dropped before it has an
/// outcome. It asks the readers to stop first, but `abort` only asks: a reader in the middle of a
/// poll on another worker can still fold and send one more read after the note. It uses
/// `try_send`, which neither blocks nor panics. The `ProcessTreeGuard` kills the process group.
struct CutNoteGuard {
    captures: [Arc<std::sync::Mutex<StreamCaptureState>>; 2],
    tasks: Vec<AbortHandle>,
    log_tx: mpsc::Sender<RawLogChunk>,
    node_id: NodeId,
    armed: bool,
}

impl CutNoteGuard {
    /// The tokens folded from both streams so far, `None` when no usage report was folded.
    fn partial(&self) -> Option<TokenUsage> {
        let mut any_usage = false;
        let mut usage = TokenUsage::default();
        for capture in &self.captures {
            let state = lock_capture_state(capture);
            any_usage |= state.summary.any_usage;
            usage = usage.saturating_add(&state.summary.token_usage);
        }
        any_usage.then_some(usage)
    }
}

impl Drop for CutNoteGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for task in &self.tasks {
            task.abort();
        }
        if let Some(line) = cut_note_line(Vec::new(), self.partial()) {
            let _ = self.log_tx.try_send(system_chunk(&self.node_id, &line));
        }
    }
}

struct StreamPipeline {
    stdin_task: Option<JoinHandle<()>>,
    tool_failure_rx: mpsc::Receiver<()>,
    stdout_capture: Arc<std::sync::Mutex<StreamCaptureState>>,
    stderr_capture: Arc<std::sync::Mutex<StreamCaptureState>>,
    follow_stop: CancellationToken,
    follower: Option<JoinHandle<Vec<HarnessStreamEvent>>>,
    stdout_task: Option<JoinHandle<()>>,
    stderr_task: Option<JoinHandle<()>>,
    cut_guard: CutNoteGuard,
}

#[derive(Clone, Copy)]
struct StreamPipelineArgs<'a> {
    req: &'a HarnessRequest,
    cmd: &'a Command,
    harness: Option<&'a Arc<dyn CliHarnessBackend>>,
    run_started: SystemTime,
    shared_log_file: &'a Arc<Mutex<File>>,
    log_tx: &'a mpsc::Sender<RawLogChunk>,
}

fn spawn_stream_pipeline(
    child: &mut Child,
    stdin_payload: Option<String>,
    args: StreamPipelineArgs<'_>,
) -> StreamPipeline {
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
    let attaches_tool_server = args.req.tool_access.is_some()
        || args
            .req
            .command_line
            .scratch_files
            .iter()
            .any(|file| file.relative_path.ends_with("mcp.json"));
    let (tool_failure_tx, tool_failure_rx) = mpsc::channel::<()>(1);
    let new_capture = || {
        Arc::new(std::sync::Mutex::new(StreamCaptureState {
            tool_failure_tx: attaches_tool_server.then(|| tool_failure_tx.clone()),
            ..StreamCaptureState::default()
        }))
    };
    let (stdout_capture, stderr_capture) = (new_capture(), new_capture());

    // A CLI whose stream has no counts before the end: its session record is followed,
    // from the session id its stream gives.
    let follow_stop = CancellationToken::new();
    let follower = args
        .harness
        .filter(|backend| {
            backend.live_usage_reporting() == TelemetryReportingState::NotReportedUntilEnd
        })
        .map(|backend| {
            let (session_tx, session) = oneshot::channel();
            lock_capture_state(&stdout_capture).session_tx = Some(session_tx);
            let ticket_var = args
                .req
                .tool_access
                .as_ref()
                .map(|a| a.wiring.ticket_var.as_str());
            RecordFollower {
                backend: Arc::clone(backend),
                env: ChildEnv::of(args.cmd.as_std(), ticket_var),
                session,
                run_started: args.run_started,
                stop: follow_stop.clone(),
                log_tx: args.log_tx.clone(),
                node_id: args.req.node_id.clone(),
            }
            .spawn()
        });

    let stdout_task = child.stdout.take().map(|stdout| {
        tokio::spawn(drain_stream(
            stdout,
            args.harness.map(Arc::clone),
            args.req.node_id.clone(),
            LogStream::Stdout,
            args.log_tx.clone(),
            Arc::clone(args.shared_log_file),
            Arc::clone(&stdout_capture),
        ))
    });

    let stderr_task = child.stderr.take().map(|stderr| {
        tokio::spawn(drain_stream(
            stderr,
            args.harness.map(Arc::clone),
            args.req.node_id.clone(),
            LogStream::Stderr,
            args.log_tx.clone(),
            Arc::clone(args.shared_log_file),
            Arc::clone(&stderr_capture),
        ))
    });

    let cut_guard = CutNoteGuard {
        captures: [Arc::clone(&stdout_capture), Arc::clone(&stderr_capture)],
        tasks: [&stdin_task, &stdout_task, &stderr_task]
            .into_iter()
            .flatten()
            .map(JoinHandle::abort_handle)
            .chain(follower.as_ref().map(JoinHandle::abort_handle))
            .collect(),
        log_tx: args.log_tx.clone(),
        node_id: args.req.node_id.clone(),
        armed: true,
    };

    StreamPipeline {
        stdin_task,
        tool_failure_rx,
        stdout_capture,
        stderr_capture,
        follow_stop,
        follower,
        stdout_task,
        stderr_task,
        cut_guard,
    }
}

async fn flush_remaining_captures(
    captures: &[(LogStream, &Arc<std::sync::Mutex<StreamCaptureState>>)],
    harness: Option<&dyn CliHarnessBackend>,
    node_id: &NodeId,
    shared_log_file: &Mutex<File>,
    log_tx: &mpsc::Sender<RawLogChunk>,
) {
    for &(stream, capture) in captures {
        let chunks = take_unfinished_chunks(capture, harness, stream);
        if !chunks.is_empty() {
            write_and_send_emitted_chunks(
                node_id,
                stream,
                chunks,
                shared_log_file,
                log_tx,
                Some(Duration::from_millis(100)),
            )
            .await;
            let mut file = shared_log_file.lock().await;
            let _ = file.flush().await;
        }
    }
}

async fn emit_pipe_cutoff_notice(
    req: &HarnessRequest,
    program: &str,
    stdout_cut_off: bool,
    stderr_cut_off: bool,
    shared_log_file: &Mutex<File>,
    log_tx: &mpsc::Sender<RawLogChunk>,
) {
    let Some(streams) = (match (stdout_cut_off, stderr_cut_off) {
        (true, true) => Some("stdout and stderr"),
        (true, false) => Some("stdout"),
        (false, true) => Some("stderr"),
        (false, false) => None,
    }) else {
        return;
    };
    let notice = format!(
        "[harness] output drain cut off after {}ms ({streams}); trailing output or usage may be incomplete",
        PIPE_DRAIN_TIMEOUT.as_millis()
    );
    tracing::warn!(
        run_id = %req.run_id,
        node_id = %req.node_id,
        cli_bin = %mask_secrets(program),
        stdout_cut_off,
        stderr_cut_off,
        "{notice}"
    );
    let chunk = system_chunk(&req.node_id, &notice);
    {
        let mut file = shared_log_file.lock().await;
        let _ = file.write_all(&chunk.bytes).await;
        let _ = file.flush().await;
    }
    let _ = tokio::time::timeout(Duration::from_millis(100), log_tx.send(chunk)).await;
}

struct OutcomeContext<'a> {
    program: &'a str,
    harness: Option<&'a dyn CliHarnessBackend>,
    exit_status: Option<std::process::ExitStatus>,
    shared_log_file: &'a Mutex<File>,
    log_tx: &'a mpsc::Sender<RawLogChunk>,
    cancel: &'a CancellationToken,
}

impl HeadlessHarnessAdapter {
    fn build_harness_command(
        &self,
        req: &HarnessRequest,
        program: &str,
        has_stdin: bool,
        harness: Option<&dyn CliHarnessBackend>,
    ) -> ContractResult<(Command, Option<OsString>)> {
        let stdin_cfg = if has_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        };

        let mut cmd = Command::new(program);
        cmd.args(&req.command_line.args)
            .current_dir(&req.workdir)
            .stdin(stdin_cfg)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // The user's environment (only the names the environment filter passed, when it
        // decided), then the run's own temp folders and Flow metadata, then the class's
        // clean-run variables, then the command line's own changes. Later steps win.
        let mut effective_path =
            inherit_env(&mut cmd, req.command_line.env.inherit_only.as_deref())?;
        cmd.env("TMPDIR", &req.scratch_dir)
            .env("TEMP", &req.scratch_dir)
            .env("TMP", &req.scratch_dir)
            .env("FLOW_RUN_ID", req.run_id.as_str())
            .env("FLOW_NODE_ID", req.node_id.as_str())
            .env("FLOW_ITERATION", req.iteration.to_string());

        if let Some(backend) = harness {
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
                cmd.env("PATH", &joined);
                effective_path = Some(joined);
            }
            cmd.env(&access.wiring.ticket_var, access.ticket.expose());
        }

        self.platform.isolate(cmd.as_std_mut());
        Ok((cmd, effective_path))
    }

    async fn register_launching_process(
        &self,
        req: &HarnessRequest,
        program: &str,
        harness: Option<&dyn CliHarnessBackend>,
    ) -> ContractResult<Option<TrackedProcessRecord>> {
        let Some(sink) = self.process_registry.as_ref() else {
            return Ok(None);
        };
        let record = TrackedProcessRecord {
            id: generate_prefixed_ulid("prc"),
            daemon_pid: std::process::id(),
            executable: extract_basename(program).unwrap_or_else(|| program.to_owned()),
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
                .or_else(|| harness.map(CliHarnessBackend::harness_id)),
            invocation_id: None,
            registered_at_utc_ms: now_utc_ms(),
            spawned_at_utc_ms: None,
            finished_at_utc_ms: None,
            resolution_note: None,
        };
        sink.upsert(record.clone()).await?;
        Ok(Some(record))
    }

    async fn mark_process_running(
        &self,
        tracked_record: Option<&mut TrackedProcessRecord>,
        child: &mut Child,
        guard: &mut ProcessTreeGuard,
    ) -> ContractResult<()> {
        let (Some(sink), Some(record)) = (self.process_registry.as_ref(), tracked_record) else {
            return Ok(());
        };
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
            terminate_process_tree(child, guard, self.grace_period_ms).await;
            self.remove_tracked_row(Some(record)).await;
            return Err(err);
        }
        Ok(())
    }

    async fn emit_post_run_sub_agent_exports(
        &self,
        req: &HarnessRequest,
        ctx: &OutcomeContext<'_>,
        backend: &dyn CliHarnessBackend,
        session_id: Option<&str>,
        sub_agent_refs: &[String],
    ) {
        let export_ctx = ExportRunContext {
            backend,
            parent_program: ctx.program,
            workdir: &req.workdir,
            scratch_dir: &req.scratch_dir,
            parent_env: &req.command_line.env,
        };
        let sub_agents = self
            .collect_post_run_sub_agent_exports(&export_ctx, session_id, sub_agent_refs, ctx.cancel)
            .await;
        if !sub_agents.is_empty() {
            let note = HarnessInsideNote {
                sub_agents,
                ..HarnessInsideNote::default()
            };
            if let Some(line) = note.to_log_line() {
                let chunk = system_chunk(&req.node_id, &line);
                let _ = tokio::time::timeout(CUT_NOTE_SEND_TIMEOUT, ctx.log_tx.send(chunk)).await;
            }
        }
    }

    async fn finalize_run_outcome(
        &self,
        req: &mut HarnessRequest,
        mut summary: StreamSummary,
        ctx: &OutcomeContext<'_>,
    ) -> ContractResult<HarnessOutcome> {
        // An error after a normal exit cannot carry the folded tokens either: as on a cut run,
        // they ride on a last note when at least one usage report was folded.
        let last_note = cut_note_line(Vec::new(), summary.any_usage.then_some(summary.token_usage));
        let write_last_note = async || {
            if let Some(line) = &last_note {
                write_system_line(ctx.shared_log_file, ctx.log_tx, &req.node_id, line).await;
            }
        };
        if let Some(reason) = summary.tool_server_failure.take() {
            let reason = mask_secrets(&reason).into_owned();
            let line = format!("[harness] tool_server_unreachable: {reason}");
            write_system_line(ctx.shared_log_file, ctx.log_tx, &req.node_id, &line).await;
            write_last_note().await;
            return Err(HarnessError::ToolServerUnreachable(reason).into());
        }
        if let Some(report) = summary.unknown_events_report() {
            let report = mask_secrets(&report);
            tracing::warn!(
                run_id = %req.run_id,
                node_id = %req.node_id,
                cli_bin = %mask_secrets(ctx.program),
                unknown_event_count = summary.unknown_event_count,
                "{report}"
            );
            write_system_line(ctx.shared_log_file, ctx.log_tx, &req.node_id, &report).await;
        }

        let exit_code = ctx
            .exit_status
            .and_then(|status| status.code())
            .unwrap_or(-1);
        if let Some(url) = req.command_line.env.set.get(LOCAL_MODEL_SERVER_URL_VAR)
            && exit_code != 0
            && !local_server_answers(url).await
        {
            let err = HarnessError::LocalServerUnreachable(mask_secrets(url).into_owned());
            write_system_line(
                ctx.shared_log_file,
                ctx.log_tx,
                &req.node_id,
                &format!("[harness] {err}"),
            )
            .await;
            write_last_note().await;
            return Err(err.into());
        }

        let captured_files = if req.output_globs.is_empty() {
            Vec::new()
        } else {
            let workdir = req.workdir.clone();
            let output_globs = std::mem::take(&mut req.output_globs);
            match tokio::task::spawn_blocking(move || {
                collect_output_globs(&workdir, &output_globs, usize::MAX)
            })
            .await
            {
                Ok(Ok(files)) => files,
                Ok(Err(err)) => {
                    write_last_note().await;
                    return Err(err);
                }
                Err(join_err) => {
                    write_last_note().await;
                    return Err(ContractError::Other(format!(
                        "output glob collection task failed: {join_err}"
                    )));
                }
            }
        };

        // Some CLIs exit 0 after a failed answer: the error left on the stream decides.
        let (exit_code, stdout_json, stdout_text) = match summary.stream_error {
            Some(message) if exit_code == 0 => {
                let message = mask_secrets(&message).into_owned();
                let line = format!("[harness] the CLI reported an error and exited 0: {message}");
                write_system_line(ctx.shared_log_file, ctx.log_tx, &req.node_id, &line).await;
                let text = if summary.text.trim().is_empty() {
                    message
                } else {
                    format!("{}\n{message}", summary.text)
                };
                (1, None, text)
            }
            Some(_) | None => (exit_code, summary.result_json, summary.text),
        };

        if ctx.exit_status.is_some()
            && !ctx.cancel.is_cancelled()
            && !summary.sub_agent_refs.is_empty()
            && let Some(backend) = ctx.harness
        {
            self.emit_post_run_sub_agent_exports(
                req,
                ctx,
                backend,
                summary.session_id.as_deref(),
                &summary.sub_agent_refs,
            )
            .await;
        }

        Ok(HarnessOutcome {
            exit_code,
            token_usage: summary.token_usage,
            quota_status: mask_quota_status(summary.quota_status),
            stdout_json: stdout_json.map(masked_result_json),
            stdout_text: masked_answer_text(&stdout_text),
            captured_files,
        })
    }
}

#[async_trait]
impl HarnessAdapter for HeadlessHarnessAdapter {
    async fn execute(
        &self,
        mut req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        if cancel.is_cancelled() {
            return Err(ContractError::Cancelled);
        }
        let queued_at = now_utc_ms();

        let program = std::mem::take(&mut req.command_line.program);
        let stdin_payload = req.command_line.stdin.take();
        let harness = match req.harness_id.as_ref() {
            Some(id) => self.registry.get(id),
            None => find_harness_by_binary(self.registry.as_ref(), &program),
        };
        let (mut cmd, effective_path) = self.build_harness_command(
            &req,
            &program,
            stdin_payload.is_some(),
            harness.as_deref(),
        )?;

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

        let workdir_display = req.workdir.to_string_lossy();
        tracing::debug!(
            run_id = %req.run_id,
            node_id = %req.node_id,
            iteration = req.iteration,
            cli_bin = %mask_secrets(&program),
            workdir = %mask_secrets(&workdir_display),
            "spawning headless harness"
        );

        let tracked_record = self
            .register_launching_process(&req, &program, harness.as_deref())
            .await?;
        let mut tracked_guard =
            TrackedProcessGuard::new(self.process_registry.clone(), tracked_record);

        // Before the spawn: a session record the CLI makes from its first moment is this run's.
        let run_started = SystemTime::now();
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(source) => {
                tracked_guard.remove_now().await;
                if effective_path.is_none() && source.kind() == std::io::ErrorKind::NotFound {
                    return Err(HarnessError::SpawnWithoutPath { binary: program }.into());
                }
                return Err(HarnessError::Spawn {
                    binary: program,
                    source,
                }
                .into());
            }
        };
        let started_at = now_utc_ms();
        let mut guard = match ProcessTreeGuard::attach(&child) {
            Ok(guard) => guard,
            Err(source) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                tracked_guard.remove_now().await;
                return Err(HarnessError::ProcessGuard(source).into());
            }
        };

        if let Err(err) = self
            .mark_process_running(tracked_guard.record_mut(), &mut child, &mut guard)
            .await
        {
            tracked_guard.remove_now().await;
            return Err(err);
        }

        // The run is marked running: its process watch starts, when the adapter has a policy.
        // Its looks share the guard on a blocking thread; the run still ends the group itself.
        let guard = Arc::new(guard);
        let mut watch = self.process_watch.as_ref().map(|policy| {
            ProcessWatch::start(Arc::clone(policy), &guard, &child, &log_tx, &req.node_id)
        });

        let mut pipeline = spawn_stream_pipeline(
            &mut child,
            stdin_payload,
            StreamPipelineArgs {
                req: &req,
                cmd: &cmd,
                harness: harness.as_ref(),
                run_started,
                shared_log_file: &shared_log_file,
                log_tx: &log_tx,
            },
        );

        // `None` means the run was stopped early because a tool server did not attach. The
        // process watch steps last, so the run's end and its cancellation always come first.
        let wait_outcome = loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break Err(ContractError::Cancelled),
                Some(()) = pipeline.tool_failure_rx.recv() => break Ok(None),
                wait_res = child.wait() => break wait_res.map(Some).map_err(ContractError::from),
                () = ProcessWatch::step(watch.as_mut()) => {}
            }
        };
        // Its last look, before the group is cleaned up: bounded, and only when the CLI ended by
        // itself. A stopped or cancelled run looks no more and is ended at once, as without it.
        if let Some(watch) = watch.as_mut() {
            watch.last_look(matches!(wait_outcome, Ok(Some(_)))).await;
        }
        if let Some(task) = pipeline.stdin_task.take() {
            task.abort();
            let _ = task.await;
        }

        guard.end_tree(&mut child, self.grace_period_ms).await;
        let (stdout_cut_off, stderr_cut_off) = tokio::join!(
            drain_optional_reader(pipeline.stdout_task.take()),
            drain_optional_reader(pipeline.stderr_task.take())
        );
        if let Some(watch) = watch.take() {
            watch.send_last_note().await;
        }
        tracked_guard.remove_now().await;

        flush_remaining_captures(
            &[
                (LogStream::Stdout, &pipeline.stdout_capture),
                (LogStream::Stderr, &pipeline.stderr_capture),
            ],
            harness.as_deref(),
            &req.node_id,
            &shared_log_file,
            &log_tx,
        )
        .await;
        emit_pipe_cutoff_notice(
            &req,
            &program,
            stdout_cut_off,
            stderr_cut_off,
            &shared_log_file,
            &log_tx,
        )
        .await;

        let mut record_windows = Vec::new();
        let exit_status = match wait_outcome {
            Ok(status) => {
                // The CLI's own stream reported the end: the record's counts were interim, but
                // its plan windows are read once more now that the run is over (FTR-METER).
                if let Some(task) = pipeline.follower.take() {
                    let last = last_record_read(&pipeline.follow_stop, task).await;
                    record_windows = last
                        .into_iter()
                        .filter(|e| matches!(e, HarnessStreamEvent::PlanWindow { .. }))
                        .collect();
                }
                pipeline.cut_guard.armed = false;
                status
            }
            Err(err) => {
                // Cancelled or timed out. The readers are drained; their totals ride on the
                // last note, since the error result cannot carry them.
                let record = match pipeline.follower.take() {
                    Some(task) => last_record_read(&pipeline.follow_stop, task).await,
                    None => Vec::new(),
                };
                if let Some(line) = cut_note_line(record, pipeline.cut_guard.partial()) {
                    let note = write_system_line(&shared_log_file, &log_tx, &req.node_id, &line);
                    let _ = tokio::time::timeout(CUT_NOTE_SEND_TIMEOUT, note).await;
                }
                pipeline.cut_guard.armed = false;
                return Err(err);
            }
        };

        {
            let mut file = shared_log_file.lock().await;
            let _ = file.flush().await;
        }

        // The run's times, as one note once the CLI has exited (FTR-USAGE).
        let first_output = [&pipeline.stdout_capture, &pipeline.stderr_capture]
            .iter()
            .filter_map(|capture| lock_capture_state(capture).first_output_at)
            .min();
        let times_note = HarnessTelemetryNote {
            times: Some(HarnessRunTimes {
                queued_at_utc_ms: queued_at,
                started_at_utc_ms: Some(started_at),
                first_output_at_utc_ms: first_output,
                finished_at_utc_ms: now_utc_ms(),
            }),
            events: record_windows,
            ..HarnessTelemetryNote::default()
        };
        // On the live channel only: the run's log file keeps the CLI's bytes as they came.
        if let Some(line) = times_note.to_log_line() {
            let chunk = system_chunk(&req.node_id, &line);
            let _ = tokio::time::timeout(CUT_NOTE_SEND_TIMEOUT, log_tx.send(chunk)).await;
        }

        let summary = StreamSummary::merge(
            finalize_capture_state(
                &pipeline.stdout_capture,
                harness.as_deref(),
                LogStream::Stdout,
            ),
            finalize_capture_state(
                &pipeline.stderr_capture,
                harness.as_deref(),
                LogStream::Stderr,
            ),
        );
        let outcome_ctx = OutcomeContext {
            program: &program,
            harness: harness.as_deref(),
            exit_status,
            shared_log_file: &shared_log_file,
            log_tx: &log_tx,
            cancel: &cancel,
        };
        self.finalize_run_outcome(&mut req, summary, &outcome_ctx)
            .await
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
    fn the_summary_keeps_the_newest_reading_of_each_plan_window() {
        let window = |key: &str, used: f64| HarnessStreamEvent::PlanWindow {
            sample: PlanWindowSample {
                window_key: key.to_owned(),
                label: key.to_owned(),
                used_percent: Some(used),
                resets_at_utc_ms: None,
            },
        };
        let mut summary = StreamSummary::default();
        let events = vec![
            window("five_hour", 10.0),
            window("seven_day", 3.0),
            window("five_hour", 12.0),
        ];
        summary.fold_events(StreamSource::Stdout, events);
        let kept: Vec<(&str, Option<f64>)> = (summary.plan_windows.iter())
            .map(|w| (w.window_key.as_str(), w.used_percent))
            .collect();
        assert_eq!(kept, [("seven_day", Some(3.0)), ("five_hour", Some(12.0))]);
    }

    #[test]
    fn a_successful_result_after_a_limit_hit_leaves_at_most_a_warning() {
        let exhausted = || HarnessStreamEvent::Quota {
            status: QuotaStatus::Exhausted {
                provider: "cli".to_owned(),
                reset_unix_ms: Some(1),
            },
        };
        let result = || HarnessStreamEvent::Result {
            text: "Done.".to_owned(),
            json: None,
        };
        let mut went_on = StreamSummary::default();
        went_on.fold_events(StreamSource::Stdout, vec![exhausted(), result()]);
        assert!(matches!(went_on.quota_status, QuotaStatus::Warning { .. }));
        let mut ended = StreamSummary::default();
        ended.fold_events(StreamSource::Stdout, vec![result(), exhausted()]);
        assert!(matches!(ended.quota_status, QuotaStatus::Exhausted { .. }));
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

    /// Bug 45: where the class marks its messages' ends, the answer is the last message with
    /// words, cut from the CLI's answer that joins them; without a mark, the answer as it is.
    #[test]
    fn a_class_that_marks_messages_hands_in_only_the_last_one() {
        use HarnessStreamEvent::{Final, MessageEnded, Result, TextDelta};
        let piece = |text: &str| TextDelta {
            text: text.to_owned(),
        };
        let answer = |text: &str| {
            let (text, json) = (text.to_owned(), None);
            [
                Result {
                    text: text.clone(),
                    json: json.clone(),
                },
                Final { text, json },
            ]
        };
        let fold = |events: Vec<HarnessStreamEvent>| {
            let mut summary = StreamSummary::default();
            summary.fold_events(StreamSource::Stdout, events);
            summary.text
        };
        let joined = "Working on it.\nDone: a.txt.\n";
        let two = [
            MessageEnded,
            piece("Working on it."),
            piece("\n"),
            MessageEnded,
            piece("Done: a.txt."),
            piece("\n"),
        ];
        // The last message ended, or still open when the answer comes.
        assert_eq!(
            fold([&two[..], &[MessageEnded], &answer(joined)].concat()),
            "Done: a.txt.\n"
        );
        assert_eq!(fold([&two[..], &answer(joined)].concat()), "Done: a.txt.\n");
        // One message, or an answer that does not end with the last message: as it is.
        let one = [piece("Done."), MessageEnded];
        assert_eq!(fold([&one[..], &answer(" Done.\n")].concat()), " Done.\n");
        let other = [piece("A"), MessageEnded, piece("B"), MessageEnded];
        assert_eq!(fold([&other[..], &answer("A\nC")].concat()), "A\nC");
        // No mark (every other class): the same pieces give the CLI's answer whole.
        let unmarked: Vec<_> = two.into_iter().filter(|e| *e != MessageEnded).collect();
        assert_eq!(fold([&unmarked[..], &answer(joined)].concat()), joined);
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
    async fn drain_stream_masks_key_split_across_paused_duplex_writes_without_empty_chunks()
    -> Result<(), Box<dyn std::error::Error>> {
        let patterns_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
        let patterns_json: Value = serde_json::from_str(&std::fs::read_to_string(patterns_path)?)?;
        let shape = patterns_json["key_shapes"]
            .as_array()
            .and_then(|arr| arr.first())
            .ok_or("missing key_shapes[0]")?;
        let prefix = shape["prefix"].as_str().ok_or("missing prefix")?;
        let min_len = usize::try_from(shape["min_length"].as_u64().ok_or("missing min_length")?)?;
        let body: String = (0..min_len + 8)
            .map(|idx| char::from(b"7a8b9c2d3e4f5g6h7j8k9m2n3p4q5r6s"[idx % 32]))
            .collect();
        let runtime_key = format!("{prefix}{body}");
        let split_at = prefix.len() + 10;
        let (half_a, half_b) = runtime_key.split_at(split_at);

        let tmp = tempfile::TempDir::new()?;
        let log_path = tmp.path().join("duplex-split.log");
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .await?;
        let (reader, mut writer) = tokio::io::duplex(256);
        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(16);
        let capture = Arc::new(std::sync::Mutex::new(StreamCaptureState::default()));

        let task = tokio::spawn(drain_stream(
            reader,
            None,
            NodeId::from("duplex_scrub_node"),
            LogStream::Stdout,
            log_tx,
            Arc::new(Mutex::new(log_file)),
            Arc::clone(&capture),
        ));

        let mut channel_text = String::new();
        writer
            .write_all(format!("token {half_a}").as_bytes())
            .await?;
        writer.flush().await?;
        tokio::time::sleep(Duration::from_millis(60)).await;
        // During the pause, "token " leaves while the undecided key prefix stays held back.
        while let Ok(chunk) = log_rx.try_recv() {
            assert!(!chunk.bytes.is_empty(), "empty chunk emitted");
            let text = String::from_utf8_lossy(&chunk.bytes);
            assert!(
                !text.contains(half_a),
                "leaked first half during pause: {text:?}"
            );
            channel_text.push_str(&text);
        }
        assert_eq!(channel_text, "token ");

        writer
            .write_all(format!("{half_b} ok\ntail {prefix}short").as_bytes())
            .await?;
        writer.flush().await?;
        drop(writer);
        task.await?;

        while let Some(chunk) = log_rx.recv().await {
            assert!(!chunk.bytes.is_empty(), "empty chunk emitted");
            channel_text.push_str(&String::from_utf8_lossy(&chunk.bytes));
        }

        let expected = format!("token {SECRET_REMOVED_MARK} ok\ntail {prefix}short");
        assert_eq!(channel_text, expected);
        assert_eq!(std::fs::read_to_string(&log_path)?, expected);
        let summary = finalize_capture_state(&capture, None, LogStream::Stdout);
        assert_eq!(summary.text, expected);
        assert!(flow_engine::collect_secret_pattern_hits(&channel_text).is_empty());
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
        let adapter =
            HeadlessHarnessAdapter::new(100)
                .with_process_registry(Arc::<RecordingProcessSink>::clone(&sink));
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
            HeadlessHarnessAdapter::new(100)
                .with_process_registry(Arc::<RecordingProcessSink>::clone(&sink_cancel));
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

    #[cfg(unix)]
    #[tokio::test]
    async fn post_run_sub_agent_export_emits_one_inside_note_and_isolates_failed_or_slow_exports()
    -> Result<(), Box<dyn std::error::Error>> {
        use flow_contracts::{HARNESS_INSIDE_LINE_PREFIX, HarnessId, SubAgentEnd, SubRunTokens};
        use std::os::unix::fs::PermissionsExt;

        struct KillPidOnDrop(Option<u32>);
        impl Drop for KillPidOnDrop {
            fn drop(&mut self) {
                if let Some(pid) = self.0.filter(|&p| crate::platform::is_process_alive(p)) {
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", &pid.to_string()])
                        .status();
                }
            }
        }

        let tmp = tempfile::TempDir::new()?;
        let (bin_dir, workdir) = (tmp.path().join("bin"), tmp.path().join("workdir"));
        std::fs::create_dir_all(&bin_dir)?;
        std::fs::create_dir_all(&workdir)?;

        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let subagents_dir = manifest
            .join("../../tests/fixtures/subagents")
            .canonicalize()?;
        let stream_file = subagents_dir.join("opencode-first.stdout.jsonl");
        let child_1_file = subagents_dir.join("opencode-session-export-child-1.json");
        let child_2_file = subagents_dir.join("opencode-session-export-child-2.json");

        let shim_path = bin_dir.join("opencode");
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"run\" ]; then\n\
               cat '{}'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"session\" ] && [ \"$2\" = \"export\" ]; then\n\
               stdin_bytes=$(wc -c | tr -d ' ')\n\
               if [ \"$stdin_bytes\" != \"0\" ]; then exit 9; fi\n\
               case \"$FAKE_EXPORT_MODE\" in\n\
                 ok)\n\
                   if [ \"$3\" = \"ses_d64e6f4bbffe11XAXOtcimcFM2\" ]; then cat '{}'; exit 0; fi\n\
                   if [ \"$3\" = \"ses_d64e6f4bbffdqcaA2x4TzAkJdB\" ]; then cat '{}'; exit 0; fi\n\
                   exit 2\n\
                   ;;\n\
                 fail)\n\
                   if [ \"$3\" = \"ses_d64e6f4bbffe11XAXOtcimcFM2\" ]; then echo 'export error' >&2; exit 1; fi\n\
                   printf '{{invalid-json'\n\
                   exit 0\n\
                   ;;\n\
                 slow)\n\
                   sleep 30 </dev/null >/dev/null 2>&1 &\n\
                   echo $! > \"$FAKE_GRANDCHILD_PID_FILE\"\n\
                   sleep 30\n\
                   exit 0\n\
                   ;;\n\
               esac\n\
             fi\n\
             exit 3\n",
            stream_file.display(),
            child_2_file.display(),
            child_1_file.display(),
        );
        std::fs::write(&shim_path, script)?;
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;

        let run_case = |mode: &str, pid_file: Option<&Path>| {
            let mut env = EnvChanges::default();
            env.set
                .insert("FAKE_EXPORT_MODE".to_owned(), mode.to_owned());
            if let Some(pf) = pid_file {
                env.set.insert(
                    "FAKE_GRANDCHILD_PID_FILE".to_owned(),
                    pf.to_string_lossy().into_owned(),
                );
            }
            let log_file = tmp.path().join(format!("logs/oc-{mode}.log"));
            let req = HarnessRequest {
                run_id: RunId::from(format!("run-oc-{mode}")),
                node_id: NodeId::from("oc-node"),
                iteration: 1,
                harness_id: Some(HarnessId::new("OpenCode")),
                command_line: HarnessCommandLine {
                    program: shim_path.to_string_lossy().into_owned(),
                    args: vec![
                        "run".to_owned(),
                        "--format".to_owned(),
                        "json".to_owned(),
                        "--".to_owned(),
                        "Go".to_owned(),
                    ],
                    env,
                    ..HarnessCommandLine::default()
                },
                output_globs: Vec::new(),
                workdir: workdir.clone(),
                scratch_dir: tmp.path().join(format!("scratch-{mode}")),
                log_file: log_file.clone(),
                inputs: BTreeMap::new(),
                tool_access: None,
            };
            (req, log_file)
        };

        let collect_inside_notes = async |mut rx: mpsc::Receiver<RawLogChunk>| {
            let mut notes = Vec::new();
            while let Some(chunk) = rx.recv().await {
                if chunk.stream == LogStream::System {
                    for line in String::from_utf8_lossy(&chunk.bytes).lines() {
                        if let Some(note) = HarnessInsideNote::from_log_line(line) {
                            notes.push(note);
                        }
                    }
                }
            }
            notes
        };

        // 1. Successful export: emits ONE HarnessInsideNote carrying both children's tokens,
        // and never writes the inside note into the on-disk log file.
        let (req_ok, log_ok) = run_case("ok", None);
        let (tx_ok, rx_ok) = mpsc::channel(64);
        let outcome_ok = HeadlessHarnessAdapter::new(100)
            .execute(req_ok, tx_ok, CancellationToken::new())
            .await?;
        assert_eq!(outcome_ok.exit_code, 0);
        assert_eq!(
            outcome_ok.token_usage,
            TokenUsage {
                input_tokens: 4305,
                output_tokens: 198,
            }
        );
        assert!(
            outcome_ok
                .stdout_text
                .contains("done, first line of the notes, 3")
        );
        assert!(!std::fs::read_to_string(&log_ok)?.contains(HARNESS_INSIDE_LINE_PREFIX));

        let notes_ok = collect_inside_notes(rx_ok).await;
        assert_eq!(
            notes_ok.len(),
            1,
            "expected one HarnessInsideNote, got {notes_ok:?}"
        );
        let ended_tokens: Vec<(&str, Option<SubRunTokens>)> = notes_ok[0]
            .sub_agents
            .iter()
            .filter_map(|ev| match ev {
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref, tokens, ..
                }) => Some((cli_ref.as_str(), *tokens)),
                SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Activity { .. } => None,
            })
            .collect();
        assert_eq!(
            ended_tokens,
            vec![
                (
                    "ses_d64e6f4bbffe11XAXOtcimcFM2",
                    Some(SubRunTokens {
                        input_tokens: Some(891),
                        output_tokens: Some(45),
                        cached_input_tokens: Some(2048),
                        cache_write_tokens: Some(0),
                        reasoning_tokens: Some(109),
                        total_tokens: None,
                        cost_usd: Some(0.0),
                    }),
                ),
                (
                    "ses_d64e6f4bbffdqcaA2x4TzAkJdB",
                    Some(SubRunTokens {
                        input_tokens: Some(888),
                        output_tokens: Some(41),
                        cached_input_tokens: Some(2048),
                        cache_write_tokens: Some(0),
                        reasoning_tokens: Some(399),
                        total_tokens: None,
                        cost_usd: Some(0.0),
                    }),
                ),
            ]
        );

        // 2. Failed export (exit 1 + invalid JSON): parent outcome untouched, no tokens reported.
        let (req_fail, _) = run_case("fail", None);
        let (tx_fail, rx_fail) = mpsc::channel(64);
        let outcome_fail = HeadlessHarnessAdapter::new(100)
            .execute(req_fail, tx_fail, CancellationToken::new())
            .await?;
        assert_eq!(outcome_fail.exit_code, outcome_ok.exit_code);
        assert_eq!(outcome_fail.token_usage, outcome_ok.token_usage);
        assert_eq!(outcome_fail.stdout_text, outcome_ok.stdout_text);
        let notes_fail = collect_inside_notes(rx_fail).await;
        assert!(
            notes_fail.is_empty(),
            "expected no inside note on failed export, got {notes_fail:?}"
        );

        // 3. Slow export (timed out with a sleeping background grandchild): cleans up the
        // export's process group, leaves parent outcome untouched, and leaves tokens None.
        let pid_file = tmp.path().join("grandchild.pid");
        let (req_slow, _) = run_case("slow", Some(&pid_file));
        let (tx_slow, rx_slow) = mpsc::channel(64);
        let outcome_slow = HeadlessHarnessAdapter::new(100)
            .with_sub_agent_export_timeout(Duration::from_millis(300))
            .execute(req_slow, tx_slow, CancellationToken::new())
            .await?;
        let grandchild_pid: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;
        let _safety_kill = KillPidOnDrop(Some(grandchild_pid));
        assert!(
            !crate::platform::is_process_alive(grandchild_pid),
            "timed-out export grandchild pid {grandchild_pid} must be terminated with its group"
        );
        assert_eq!(outcome_slow.exit_code, outcome_ok.exit_code);
        assert_eq!(outcome_slow.token_usage, outcome_ok.token_usage);
        assert_eq!(outcome_slow.stdout_text, outcome_ok.stdout_text);
        let notes_slow = collect_inside_notes(rx_slow).await;
        assert!(
            notes_slow.is_empty(),
            "expected no inside note on timed-out export, got {notes_slow:?}"
        );
        Ok(())
    }

    #[test]
    fn ingest_masked_bytes_caps_oversized_unterminated_line_in_linear_time() {
        let mut state = StreamCaptureState::default();
        let chunk = vec![b'a'; 8192];
        let started = std::time::Instant::now();
        // Feed 6 MiB of newline-free bytes (exceeds 4 MiB cap) in 8 KiB chunks.
        for _ in 0..768 {
            let _ = ingest_masked_bytes(&mut state, None, LogStream::Stdout, &chunk);
            assert!(
                state.pending_line.len() <= MAX_STREAM_LINE_BYTES,
                "pending_line exceeded cap: {}",
                state.pending_line.len()
            );
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "oversized newline-free scan took too long: {:?}",
            started.elapsed()
        );
        assert!(state.discarding_oversized_line);
        assert!(
            state.summary.text.is_empty(),
            "oversized unterminated line must not bloat StreamSummary text"
        );
        // Once a newline arrives, normal parsing resumes cleanly on the following line.
        let _ = ingest_masked_bytes(
            &mut state,
            None,
            LogStream::Stdout,
            b"tail-discarded\nrecovered\n",
        );
        assert!(!state.discarding_oversized_line);
        assert!(state.pending_line.is_empty());
        assert_eq!(state.summary.text, "recovered");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_execute_future_mid_flight_removes_tracked_process_row()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::tempdir()?;
        let script = tmp.path().join("slow-cli");
        std::fs::write(&script, "#!/bin/sh\necho ready\nexec sleep 30\n")?;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;

        let sink = Arc::new(RecordingProcessSink::default());
        let adapter = HeadlessHarnessAdapter::new(100)
            .with_process_registry(Arc::clone(&sink) as Arc<dyn ProcessRegistrySink>);

        let req = HarnessRequest {
            run_id: RunId::from("run-drop-tracked"),
            node_id: NodeId::from("n-drop"),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine {
                program: script.to_string_lossy().into_owned(),
                args: Vec::new(),
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: Some("hello".to_owned()),
            },
            output_globs: Vec::new(),
            workdir: tmp.path().to_path_buf(),
            scratch_dir: tmp.path().join("scratch"),
            log_file: tmp.path().join("drop.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, mut log_rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();

        // Start execute() and drop the future as soon as the child prints its first chunk.
        let mut fut = Box::pin(adapter.execute(req, log_tx, cancel));
        tokio::select! {
            _ = &mut fut => return Err("slow-cli exited unexpectedly before drop".into()),
            chunk = log_rx.recv() => {
                assert!(chunk.is_some());
            }
        }
        assert!(
            !sink.events.lock().map_err(|_| "poisoned")?.is_empty(),
            "expected tracked process registration before drop"
        );
        assert!(
            !sink.open.lock().map_err(|_| "poisoned")?.is_empty(),
            "expected open tracked process row while execute() is running"
        );
        drop(fut);

        // The RAII TrackedProcessGuard::drop must asynchronously invoke sink.remove(&id).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let remaining = sink.open.lock().map_err(|_| "poisoned")?.len();
            if remaining == 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected TrackedProcessGuard::drop to remove tracked process row"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }
}
