use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    CliHarnessBackend, ContractError, ContractResult, FlowValue, HarnessAdapter, HarnessOutcome,
    HarnessRegistry, HarnessRequest, HarnessStreamEvent, LogStream, NodeId, QuotaStatus,
    RawLogChunk, StreamSource, TokenUsage, UsageScope,
};
use serde_json::Value;
use thiserror::Error;
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::{Mutex, mpsc},
};
use tokio_util::sync::CancellationToken;

use crate::{
    parser::{merge_quota_status, parse_generic_stream_line, render_template},
    platform::{ProcessTreeGuard, configure_process_group, terminate_process_tree},
    registry::{DefaultHarnessRegistry, find_harness_by_binary},
};

/// Default SIGTERM-to-SIGKILL grace period in milliseconds during cancellation cleanup.
pub const DEFAULT_GRACE_PERIOD_MS: u64 = 1_500;

const READ_BUFFER_BYTES: usize = 4096;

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
    #[error("log reader task failed: {0}")]
    StreamJoin(String),
}

impl From<HarnessError> for ContractError {
    fn from(value: HarnessError) -> Self {
        match value {
            HarnessError::InvalidGlob { pattern, message } => {
                Self::InvalidInput(format!("invalid output glob pattern '{pattern}': {message}"))
            }
            HarnessError::Spawn { .. }
            | HarnessError::ProcessGuard(_)
            | HarnessError::StreamJoin(_) => Self::Harness(value.to_string()),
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
        }
    }

    #[must_use]
    pub fn with_registry(registry: Arc<dyn HarnessRegistry>) -> Self {
        Self {
            grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
            registry,
        }
    }

    #[must_use]
    pub const fn grace_period_ms(&self) -> u64 {
        self.grace_period_ms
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
    has_text_line: bool,
}

impl StreamSummary {
    pub fn fold_events(&mut self, source: StreamSource, events: Vec<HarnessStreamEvent>) {
        for event in events {
            match event {
                HarnessStreamEvent::Text { text } => {
                    if self.has_text_line {
                        self.text.push('\n');
                    }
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
                HarnessStreamEvent::Result { text, json } => {
                    if source == StreamSource::Stdout {
                        if let Some(val) = json {
                            self.result_json = Some(val);
                        }
                        if !self.has_text_line && !text.is_empty() {
                            self.has_text_line = true;
                            self.text = text;
                        }
                    }
                }
                HarnessStreamEvent::Unknown { kind } => {
                    self.unknown_event_count = self.unknown_event_count.saturating_add(1);
                    let entry = self.unknown_event_kinds.entry(kind).or_insert(0);
                    *entry = entry.saturating_add(1);
                }
                HarnessStreamEvent::Reasoning { .. }
                | HarnessStreamEvent::ToolCall { .. }
                | HarnessStreamEvent::ToolResult { .. }
                | HarnessStreamEvent::Asset { .. }
                | HarnessStreamEvent::Conversation { .. }
                | HarnessStreamEvent::Error { .. } => {}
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
        Some(format!(
            "[harness] {} unknown stream event(s): {breakdown}",
            self.unknown_event_count
        ))
    }
}

/// Pure helper that builds template substitution variables and expands `args_template`.
#[must_use]
pub fn expand_request_templates(req: &HarnessRequest) -> (String, Vec<String>) {
    let mut vars = BTreeMap::new();

    for (port_id, value) in &req.inputs {
        match value {
            FlowValue::Text(text) => {
                vars.insert(port_id.as_str().to_owned(), text.clone());
            }
            FlowValue::Json(_)
            | FlowValue::Asset(_)
            | FlowValue::Workspace(_)
            | FlowValue::Skip => {}
        }
    }

    vars.insert("iteration".to_owned(), req.iteration.to_string());
    vars.insert(
        "workdir".to_owned(),
        req.workdir.to_string_lossy().into_owned(),
    );
    vars.insert("node_id".to_owned(), req.node_id.as_str().to_owned());
    vars.insert("run_id".to_owned(), req.run_id.as_str().to_owned());

    let rendered_prompt = render_template(&req.prompt_template, &vars);
    if !rendered_prompt.is_empty() || !vars.contains_key("prompt") {
        vars.insert("prompt".to_owned(), rendered_prompt.clone());
    }

    let expanded_args = req
        .args_template
        .iter()
        .map(|arg| render_template(arg, &vars))
        .collect();

    (rendered_prompt, expanded_args)
}

fn collect_output_globs(workdir: &Path, patterns: &[String]) -> ContractResult<Vec<PathBuf>> {
    let mut matched = BTreeSet::new();

    for pattern in patterns {
        if pattern.trim().is_empty() {
            continue;
        }
        let full_pattern = if Path::new(pattern).is_absolute() {
            PathBuf::from(pattern)
        } else {
            workdir.join(pattern)
        };
        let pattern_str = full_pattern.to_string_lossy();

        let paths = glob::glob(&pattern_str).map_err(|err| HarnessError::InvalidGlob {
            pattern: pattern.clone(),
            message: err.to_string(),
        })?;

        for entry in paths {
            match entry {
                Ok(path) if path.is_file() => {
                    matched.insert(path);
                }
                Ok(_) => {}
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

    Ok(matched.into_iter().collect())
}

fn now_unix_ms() -> u64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    u64::try_from(millis).unwrap_or(u64::MAX)
}

fn process_parsed_line(
    acc: &mut StreamSummary,
    harness: Option<&dyn CliHarnessBackend>,
    stream: LogStream,
    raw_line: &[u8],
) {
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
    acc.fold_events(source, events);
}

async fn drain_stream<R>(
    mut reader: R,
    harness: Option<Arc<dyn CliHarnessBackend>>,
    node_id: NodeId,
    stream: LogStream,
    log_tx: mpsc::Sender<RawLogChunk>,
    log_file: Arc<Mutex<File>>,
) -> StreamSummary
where
    R: AsyncRead + Unpin,
{
    let mut acc = StreamSummary::default();
    let mut read_buf = [0_u8; READ_BUFFER_BYTES];
    let mut pending_line = Vec::new();
    let backend_ref = harness.as_deref();

    loop {
        match reader.read(&mut read_buf).await {
            Ok(0) => break,
            Ok(bytes_read) => {
                let slice = &read_buf[..bytes_read];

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

                pending_line.extend_from_slice(slice);
                while let Some(newline_pos) = pending_line.iter().position(|&byte| byte == b'\n') {
                    let line_bytes: Vec<u8> = pending_line.drain(..=newline_pos).collect();
                    let without_nl = line_bytes.strip_suffix(b"\n").unwrap_or(&line_bytes);
                    process_parsed_line(&mut acc, backend_ref, stream, without_nl);
                }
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

    if !pending_line.is_empty() {
        process_parsed_line(&mut acc, backend_ref, stream, &pending_line);
    }

    {
        let mut file = log_file.lock().await;
        let _ = file.flush().await;
    }

    acc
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

        fs::create_dir_all(&req.scratch_dir).await?;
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

        let (_rendered_prompt, expanded_args) = expand_request_templates(&req);

        let mut cmd = Command::new(&req.cli_bin);
        cmd.args(&expanded_args)
            .current_dir(&req.workdir)
            .stdin(Stdio::null())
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

        for (key, value) in &req.env_overrides {
            cmd.env(key, value);
        }

        configure_process_group(&mut cmd);

        tracing::debug!(
            run_id = %req.run_id,
            node_id = %req.node_id,
            iteration = req.iteration,
            cli_bin = %req.cli_bin,
            workdir = %req.workdir.display(),
            "spawning headless harness"
        );

        let mut child = cmd.spawn().map_err(|source| HarnessError::Spawn {
            binary: req.cli_bin.clone(),
            source,
        })?;
        let mut guard = ProcessTreeGuard::attach(&child).map_err(HarnessError::ProcessGuard)?;

        let harness = find_harness_by_binary(self.registry.as_ref(), &req.cli_bin);

        let stdout_task = child.stdout.take().map(|stdout| {
            tokio::spawn(drain_stream(
                stdout,
                harness.clone(),
                req.node_id.clone(),
                LogStream::Stdout,
                log_tx.clone(),
                Arc::clone(&shared_log_file),
            ))
        });

        let stderr_task = child.stderr.take().map(|stderr| {
            tokio::spawn(drain_stream(
                stderr,
                harness,
                req.node_id.clone(),
                LogStream::Stderr,
                log_tx.clone(),
                Arc::clone(&shared_log_file),
            ))
        });

        let exit_status = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                terminate_process_tree(&mut child, &mut guard, self.grace_period_ms).await;
                if let Some(task) = stdout_task {
                    task.abort();
                    let _ = task.await;
                }
                if let Some(task) = stderr_task {
                    task.abort();
                    let _ = task.await;
                }
                return Err(ContractError::Cancelled);
            }
            wait_res = child.wait() => {
                guard.disarm();
                wait_res?
            }
        };

        let stdout_acc = match stdout_task {
            Some(task) => task
                .await
                .map_err(|err| HarnessError::StreamJoin(err.to_string()))?,
            None => StreamSummary::default(),
        };
        let stderr_acc = match stderr_task {
            Some(task) => task
                .await
                .map_err(|err| HarnessError::StreamJoin(err.to_string()))?,
            None => StreamSummary::default(),
        };

        let summary = StreamSummary::merge(stdout_acc, stderr_acc);
        if let Some(report) = summary.unknown_events_report() {
            tracing::warn!(
                run_id = %req.run_id,
                node_id = %req.node_id,
                cli_bin = %req.cli_bin,
                unknown_event_count = summary.unknown_event_count,
                "{report}"
            );
            let report_line = format!("{report}\n");
            {
                let mut file = shared_log_file.lock().await;
                let _ = file.write_all(report_line.as_bytes()).await;
                let _ = file.flush().await;
            }
            let _ = log_tx
                .send(RawLogChunk {
                    node_id: req.node_id.clone(),
                    stream: LogStream::System,
                    bytes: report_line.into_bytes(),
                    timestamp_unix_ms: now_unix_ms(),
                })
                .await;
        }

        let captured_files = collect_output_globs(&req.workdir, &req.output_globs)?;
        let exit_code = exit_status.code().unwrap_or(-1);

        Ok(HarnessOutcome {
            exit_code,
            token_usage: summary.token_usage,
            quota_status: summary.quota_status,
            stdout_json: summary.result_json,
            stdout_text: summary.text,
            captured_files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{PortId, RunId};

    #[test]
    fn expands_prompt_and_args_templates_with_text_inputs() {
        let mut inputs = BTreeMap::new();
        inputs.insert(PortId::from("prompt"), FlowValue::Text("Fix auth".to_owned()));
        inputs.insert(PortId::from("topic"), FlowValue::Text("JWT".to_owned()));

        let req = HarnessRequest {
            run_id: RunId::from("run-1"),
            node_id: NodeId::from("coder"),
            iteration: 2,
            cli_bin: "fake-harness".to_owned(),
            args_template: vec![
                "--prompt".to_owned(),
                "{{prompt}}".to_owned(),
                "--edit".to_owned(),
                "notes-{{node_id}}-{{iteration}}.txt".to_owned(),
            ],
            prompt_template: "Task: {{prompt}} about {{topic}} (iter {{iteration}})".to_owned(),
            output_globs: Vec::new(),
            workdir: PathBuf::from("/tmp/work"),
            scratch_dir: PathBuf::from("/tmp/scratch"),
            log_file: PathBuf::from("/tmp/run.log"),
            inputs,
            env_overrides: BTreeMap::new(),
        };

        let (prompt, args) = expand_request_templates(&req);
        assert_eq!(prompt, "Task: Fix auth about JWT (iter 2)");
        assert_eq!(
            args,
            vec![
                "--prompt",
                "Task: Fix auth about JWT (iter 2)",
                "--edit",
                "notes-coder-2.txt",
            ]
        );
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
        let provider_script = manifest.join("../../tests/fixtures/fake-cli-provider.mjs").canonicalize()?;
        let stream_fixture = manifest.join("../../tests/fixtures/streams/opencode.jsonl").canonicalize()?;
        let shim_path = if cfg!(windows) {
            let path = bin_dir.join("opencode.cmd");
            std::fs::write(&path, format!("@echo off\r\nnode \"{}\" --provider opencode --no-deliverable %*\r\n", provider_script.display()))?;
            path
        } else {
            let path = bin_dir.join("opencode");
            std::fs::write(&path, format!("#!/usr/bin/env sh\nexec node '{}' --provider opencode --no-deliverable \"$@\"\n", provider_script.display()))?;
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
            cli_bin: shim_path.to_string_lossy().into_owned(),
            args_template: vec![
                "--stream-fixture".to_owned(),
                stream_fixture.to_string_lossy().into_owned(),
                "--unknown-event".to_owned(),
                "trace_alpha".to_owned(),
            ],
            prompt_template: String::new(),
            output_globs: Vec::new(),
            workdir,
            scratch_dir,
            log_file: log_file.clone(),
            inputs: BTreeMap::new(),
            env_overrides: BTreeMap::new(),
        };

        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
        let outcome = HeadlessHarnessAdapter::default()
            .execute(req, log_tx, CancellationToken::new())
            .await?;

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.token_usage, TokenUsage { input_tokens: 150, output_tokens: 45 });
        assert_eq!(outcome.stdout_text, "OpenCode stream parsed.");

        let mut system_reports = String::new();
        while let Some(chunk) = log_rx.recv().await {
            if chunk.stream == LogStream::System {
                system_reports.push_str(&String::from_utf8_lossy(&chunk.bytes));
            }
        }
        let expected_report = "[harness] 2 unknown stream event(s): telemetry_heartbeat=1, trace_alpha=1";
        assert!(system_reports.contains(expected_report), "got '{system_reports}'");
        assert!(std::fs::read_to_string(&log_file)?.contains(expected_report));
        Ok(())
    }
}
