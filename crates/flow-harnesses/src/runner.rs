use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    AgentInvocation, CliHarnessBackend, ContractError, ContractResult, EnvChanges, FlowValue,
    HarnessAdapter, HarnessCommandLine, HarnessOutcome, HarnessRequest, LogStream, NodeId,
    QuotaStatus, RawLogChunk, RunId, ScratchFile, TokenUsage,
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
    parser::{merge_quota_status, parse_telemetry_line, render_template},
    platform::{ProcessTreeGuard, configure_process_group, terminate_process_tree},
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
    #[error("invalid scratch file relative path '{path}'")]
    InvalidScratchPath { path: String },
    #[error("log reader task failed: {0}")]
    StreamJoin(String),
}

impl From<HarnessError> for ContractError {
    fn from(value: HarnessError) -> Self {
        match value {
            HarnessError::InvalidGlob { pattern, message } => Self::InvalidInput(format!(
                "invalid output glob pattern '{pattern}': {message}"
            )),
            HarnessError::InvalidScratchPath { path } => {
                Self::InvalidInput(format!("invalid scratch file relative path '{path}'"))
            }
            HarnessError::Spawn { .. }
            | HarnessError::ProcessGuard(_)
            | HarnessError::StreamJoin(_) => Self::Harness(value.to_string()),
        }
    }
}

/// Parameters for executing a single [`AgentInvocation`] through a [`CliHarnessBackend`].
#[derive(Clone, Debug)]
pub struct HarnessInvocationRequest {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub iteration: u32,
    /// Host binary path resolved by provider detection, or `None` to look up `command_line.program` on `PATH`.
    pub resolved_binary: Option<PathBuf>,
    pub invocation: AgentInvocation,
    pub output_globs: Vec<String>,
    pub log_file: PathBuf,
}

/// Host-native headless CLI harness adapter.
///
/// Executes CLI tools directly under the local OS user environment (zero credential vaults,
/// zero Docker) with isolated temp directories, process-tree cleanup, streaming telemetry
/// parsing, persistent log capture, and globbed artifact collection.
#[derive(Clone, Debug)]
pub struct HeadlessHarnessAdapter {
    grace_period_ms: u64,
}

impl Default for HeadlessHarnessAdapter {
    fn default() -> Self {
        Self {
            grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
        }
    }
}

struct SpawnSpec {
    run_id: RunId,
    node_id: NodeId,
    iteration: u32,
    program: String,
    command_line: HarnessCommandLine,
    clean_env: EnvChanges,
    output_globs: Vec<String>,
    workdir: PathBuf,
    scratch_dir: PathBuf,
    log_file: PathBuf,
}

impl HeadlessHarnessAdapter {
    #[must_use]
    pub const fn new(grace_period_ms: u64) -> Self {
        Self { grace_period_ms }
    }

    #[must_use]
    pub const fn grace_period_ms(&self) -> u64 {
        self.grace_period_ms
    }

    /// Builds a [`HarnessCommandLine`] via `backend.build_invocation(...)` and executes it as an
    /// isolated host-native subprocess.
    pub async fn execute_invocation(
        &self,
        backend: &dyn CliHarnessBackend,
        req: HarnessInvocationRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let command_line = backend.build_invocation(&req.invocation);
        let clean_env = backend.clean_run_env();
        let program = req.resolved_binary.map_or_else(
            || command_line.program.clone(),
            |path| path.to_string_lossy().into_owned(),
        );

        let spec = SpawnSpec {
            run_id: req.run_id,
            node_id: req.node_id,
            iteration: req.iteration,
            program,
            command_line,
            clean_env,
            output_globs: req.output_globs,
            workdir: req.invocation.working_dir,
            scratch_dir: req.invocation.scratch_dir,
            log_file: req.log_file,
        };

        self.spawn_and_collect(spec, log_tx, cancel).await
    }

    async fn spawn_and_collect(
        &self,
        spec: SpawnSpec,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        if cancel.is_cancelled() {
            return Err(ContractError::Cancelled);
        }

        fs::create_dir_all(&spec.scratch_dir).await?;
        stage_scratch_files(&spec.scratch_dir, &spec.command_line.scratch_files).await?;

        if let Some(parent) = spec.log_file.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).await?;
        }

        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&spec.log_file)
            .await?;
        let shared_log_file = Arc::new(Mutex::new(log_file));

        let stdin_cfg = if spec.command_line.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        };

        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.command_line.args)
            .current_dir(&spec.workdir)
            .stdin(stdin_cfg)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Preserve inherited host environment (PATH, HOME, USERPROFILE, SSH_AUTH_SOCK, etc.)
            // while isolating temp directories and injecting Flow execution metadata.
            .env("TMPDIR", &spec.scratch_dir)
            .env("TEMP", &spec.scratch_dir)
            .env("TMP", &spec.scratch_dir)
            .env("FLOW_RUN_ID", spec.run_id.as_str())
            .env("FLOW_NODE_ID", spec.node_id.as_str())
            .env("FLOW_ITERATION", spec.iteration.to_string());

        apply_env_changes(&mut cmd, &spec.clean_env);
        apply_env_changes(&mut cmd, &spec.command_line.env);

        configure_process_group(&mut cmd);

        tracing::debug!(
            run_id = %spec.run_id,
            node_id = %spec.node_id,
            iteration = spec.iteration,
            cli_bin = %spec.program,
            workdir = %spec.workdir.display(),
            "spawning headless harness"
        );

        let mut child = cmd.spawn().map_err(|source| HarnessError::Spawn {
            binary: spec.program.clone(),
            source,
        })?;
        let mut guard = ProcessTreeGuard::attach(&child).map_err(HarnessError::ProcessGuard)?;

        let stdin_task =
            child
                .stdin
                .take()
                .zip(spec.command_line.stdin)
                .map(|(mut stdin_pipe, payload)| {
                    tokio::spawn(async move {
                        let _ = stdin_pipe.write_all(payload.as_bytes()).await;
                        let _ = stdin_pipe.shutdown().await;
                    })
                });

        let stdout_task = child.stdout.take().map(|stdout| {
            tokio::spawn(drain_stream(
                stdout,
                spec.node_id.clone(),
                LogStream::Stdout,
                log_tx.clone(),
                Arc::clone(&shared_log_file),
            ))
        });

        let stderr_task = child.stderr.take().map(|stderr| {
            tokio::spawn(drain_stream(
                stderr,
                spec.node_id.clone(),
                LogStream::Stderr,
                log_tx,
                Arc::clone(&shared_log_file),
            ))
        });

        let exit_status = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                terminate_process_tree(&mut child, &mut guard, self.grace_period_ms).await;
                if let Some(task) = stdin_task {
                    task.abort();
                    let _ = task.await;
                }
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

        if let Some(task) = stdin_task {
            let _ = task.await;
        }

        let stdout_acc = match stdout_task {
            Some(task) => task
                .await
                .map_err(|err| HarnessError::StreamJoin(err.to_string()))?,
            None => StreamAccumulator::default(),
        };
        let stderr_acc = match stderr_task {
            Some(task) => task
                .await
                .map_err(|err| HarnessError::StreamJoin(err.to_string()))?,
            None => StreamAccumulator::default(),
        };

        let token_usage = stdout_acc
            .token_usage
            .saturating_add(&stderr_acc.token_usage);
        let quota_status = merge_quota_status(stdout_acc.quota_status, stderr_acc.quota_status);
        let captured_files = collect_output_globs(&spec.workdir, &spec.output_globs)?;
        let exit_code = exit_status.code().unwrap_or(-1);

        Ok(HarnessOutcome {
            exit_code,
            token_usage,
            quota_status,
            stdout_json: stdout_acc.result_json,
            stdout_text: stdout_acc.text,
            captured_files,
        })
    }
}

#[derive(Default)]
struct StreamAccumulator {
    token_usage: TokenUsage,
    quota_status: QuotaStatus,
    result_json: Option<Value>,
    text: String,
    has_stdout_line: bool,
}

fn apply_env_changes(cmd: &mut Command, changes: &EnvChanges) {
    for name in &changes.remove {
        cmd.env_remove(name);
    }
    for (key, value) in &changes.set {
        cmd.env(key, value);
    }
}

/// Pure validator ensuring a scratch file path stays strictly relative inside `scratch_dir`.
pub fn validate_scratch_relative_path(relative_path: &str) -> Result<PathBuf, HarnessError> {
    let trimmed = relative_path.trim();
    if trimmed.is_empty() {
        return Err(HarnessError::InvalidScratchPath {
            path: relative_path.to_owned(),
        });
    }

    let mut clean = PathBuf::new();
    let mut has_normal_segment = false;

    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => {
                has_normal_segment = true;
                clean.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(HarnessError::InvalidScratchPath {
                    path: relative_path.to_owned(),
                });
            }
        }
    }

    if !has_normal_segment {
        return Err(HarnessError::InvalidScratchPath {
            path: relative_path.to_owned(),
        });
    }

    Ok(clean)
}

async fn stage_scratch_files(scratch_dir: &Path, files: &[ScratchFile]) -> ContractResult<()> {
    for file in files {
        let relative = validate_scratch_relative_path(&file.relative_path)?;
        let dest = scratch_dir.join(relative);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(&dest, file.contents.as_bytes()).await?;
    }
    Ok(())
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

fn process_parsed_line(acc: &mut StreamAccumulator, stream: LogStream, raw_line: &[u8]) {
    let line_str = String::from_utf8_lossy(raw_line);
    let clean_line = line_str.strip_suffix('\r').unwrap_or(&line_str);

    if stream == LogStream::Stdout {
        if acc.has_stdout_line {
            acc.text.push('\n');
        }
        acc.has_stdout_line = true;
        acc.text.push_str(clean_line);
    }

    let parsed = parse_telemetry_line(clean_line);
    if let Some(usage) = parsed.token_usage {
        acc.token_usage = acc.token_usage.saturating_add(&usage);
    }
    if let Some(status) = parsed.quota_status {
        let current = std::mem::take(&mut acc.quota_status);
        acc.quota_status = merge_quota_status(current, status);
    }
    if stream == LogStream::Stdout
        && let Some(result_json) = parsed.result_json
    {
        acc.result_json = Some(result_json);
    }
}

async fn drain_stream<R>(
    mut reader: R,
    node_id: NodeId,
    stream: LogStream,
    log_tx: mpsc::Sender<RawLogChunk>,
    log_file: Arc<Mutex<File>>,
) -> StreamAccumulator
where
    R: AsyncRead + Unpin,
{
    let mut acc = StreamAccumulator::default();
    let mut read_buf = [0_u8; READ_BUFFER_BYTES];
    let mut pending_line = Vec::new();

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
                    process_parsed_line(&mut acc, stream, without_nl);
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
        process_parsed_line(&mut acc, stream, &pending_line);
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
        let (_rendered_prompt, expanded_args) = expand_request_templates(&req);
        let command_line = HarnessCommandLine {
            program: req.cli_bin.clone(),
            args: expanded_args,
            env: EnvChanges {
                set: req.env_overrides,
                remove: Vec::new(),
            },
            scratch_files: Vec::new(),
            stdin: None,
        };

        let spec = SpawnSpec {
            run_id: req.run_id,
            node_id: req.node_id,
            iteration: req.iteration,
            program: req.cli_bin,
            command_line,
            clean_env: EnvChanges::default(),
            output_globs: req.output_globs,
            workdir: req.workdir,
            scratch_dir: req.scratch_dir,
            log_file: req.log_file,
        };

        self.spawn_and_collect(spec, log_tx, cancel).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{
        AgentId, CliProviderId, ConversationMode, EffortLevel, ExecuteHarnessCommandResponse,
        HarnessCommandSpec, PortId, ToolPermissions,
    };

    #[test]
    fn expands_prompt_and_args_templates_with_text_inputs() {
        let mut inputs = BTreeMap::new();
        inputs.insert(
            PortId::from("prompt"),
            FlowValue::Text("Fix auth".to_owned()),
        );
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

    #[test]
    fn validates_scratch_relative_paths_and_rejects_traversal() {
        assert_eq!(
            validate_scratch_relative_path("mcp/config.json").ok(),
            Some(PathBuf::from("mcp").join("config.json"))
        );
        assert!(validate_scratch_relative_path("").is_err());
        assert!(validate_scratch_relative_path("   ").is_err());
        assert!(validate_scratch_relative_path(".").is_err());
        assert!(validate_scratch_relative_path("../escape.json").is_err());
        assert!(validate_scratch_relative_path("nested/../../escape.json").is_err());
        assert!(validate_scratch_relative_path("/etc/passwd").is_err());
    }

    #[cfg(unix)]
    struct TestHarnessBackend;

    #[cfg(unix)]
    #[async_trait]
    impl CliHarnessBackend for TestHarnessBackend {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::ClaudeCode
        }

        fn class_name(&self) -> &'static str {
            "TestHarnessBackend"
        }

        fn display_name(&self) -> &'static str {
            "Test"
        }

        fn binary_name(&self) -> &'static str {
            "test-cli"
        }

        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            Vec::new()
        }

        fn clean_run_env(&self) -> EnvChanges {
            let mut set = BTreeMap::new();
            set.insert("PROMETHEON_TEST_ORDER".to_owned(), "from_clean".to_owned());
            set.insert("PROMETHEON_CLEAN_ONLY".to_owned(), "1".to_owned());
            EnvChanges {
                set,
                remove: vec!["PROMETHEON_CLEAN_ONLY".to_owned()],
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut set = BTreeMap::new();
            set.insert("PROMETHEON_TEST_ORDER".to_owned(), "from_cmd".to_owned());
            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["--flag".to_owned()],
                env: EnvChanges {
                    set,
                    remove: Vec::new(),
                },
                scratch_files: vec![ScratchFile {
                    relative_path: "cfg/run.txt".to_owned(),
                    contents: "staged-ok".to_owned(),
                }],
                stdin: Some(invocation.prompt.clone()),
            }
        }

        fn build_agent_invocation_args(
            &self,
            _model: &str,
            _effort: Option<EffortLevel>,
            _system_prompt: &str,
            _rendered_main_prompt: &str,
            _capabilities: &[String],
        ) -> Vec<String> {
            Vec::new()
        }

        async fn execute_personalized_command(
            &self,
            _agent_id: &AgentId,
            _command: &str,
            _extra_args: Option<&str>,
            _resolved_binary: Option<&Path>,
        ) -> ContractResult<ExecuteHarnessCommandResponse> {
            Err(ContractError::InvalidInput("unused".to_owned()))
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn execute_invocation_stages_scratch_files_applies_env_precedence_and_pipes_stdin()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        let tmp = TempDir::new()?;
        let workdir = tmp.path().join("workdir");
        let scratch_dir = tmp.path().join("scratch");
        let log_file = tmp.path().join("logs/test.log");
        std::fs::create_dir_all(&workdir)?;

        let bin_path = tmp.path().join("test-cli");
        std::fs::write(
            &bin_path,
            "#!/bin/sh\nstdin_text=$(cat)\ncfg_text=$(cat \"$TMPDIR/cfg/run.txt\")\nprintf '%s|%s|%s|%s\\n' \"$1\" \"$PROMETHEON_CLEAN_ONLY\" \"$PROMETHEON_TEST_ORDER\" \"$cfg_text:$stdin_text\"\n",
        )?;
        std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755))?;

        let invocation = AgentInvocation {
            model: Some("m1".to_owned()),
            effort: None,
            system_prompt: String::new(),
            prompt: "hello-stdin".to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: workdir,
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir,
            extra_args: Vec::new(),
        };

        let (log_tx, _log_rx) = mpsc::channel(16);
        let adapter = HeadlessHarnessAdapter::default();
        let outcome = adapter
            .execute_invocation(
                &TestHarnessBackend,
                HarnessInvocationRequest {
                    run_id: RunId::from("run-inv"),
                    node_id: NodeId::from("node-inv"),
                    iteration: 1,
                    resolved_binary: Some(bin_path),
                    invocation,
                    output_globs: Vec::new(),
                    log_file,
                },
                log_tx,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(
            outcome.stdout_text,
            "--flag|1|from_cmd|staged-ok:hello-stdin"
        );
        Ok(())
    }
}
