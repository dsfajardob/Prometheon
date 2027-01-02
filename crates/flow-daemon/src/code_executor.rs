use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::traits::NodeExecutionFailure;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, CODE_TIMEOUT_MAX_SECS, CodeLanguage, CodeNodeStdinPayload,
    CodeProgramDef, CodeRunner, ContractError, ContractResult, FlowValue, GitSnapshot, LogStream,
    NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeId, NodeKind, OutputKind, PortId,
    QuotaStatus, RUN_KEY_ENV_VAR, RunEvent, RunEventSink, RunId, RunKey, TokenUsage,
    WorktreeDriver, WorktreeMergeOutcome, is_safe_relative_path, now_utc_ms, ports,
};
use flow_contracts::{
    EnvCatalogFile, EnvScope, HarnessRegistry, OutputContract, PluginRunKind, RunTicket,
    ToolEndpoint, ToolGrantSet, projects_agents::DataFieldDef, session_runtime::InvocationKind,
};
use flow_engine::{
    code_output::{ParsedCodeOutput, mask_code_stdout, parse_code_stdout},
    code_program::{
        CodeCommandLine, CodeHostOs, CodeLauncher, code_command_line, code_input_env,
        effective_runner, inline_script_extension, is_code_input_env_name, resolve_code_inputs,
        validate_code_program,
    },
    custom_program::is_valid_env_var_name,
    executors::{LeaseTrackingWorktreeDriver, RunFolder, acquire_folders, checkpoint_folders},
};
use flow_git_cas::IdentityEnv;
use flow_harnesses::{
    DEFAULT_GRACE_PERIOD_MS, ProcessTreeGuard, configure_process_group,
    platform::paths::without_verbatim_prefix,
    terminate_process_tree,
    tool_transport::{TICKET_VAR, URL_VAR, endpoint_url},
};

use crate::{
    env_policy::{EnvFor, StartupEnvironment, workspace_process_env},
    tool_service::{AgentToolService, ToolContext},
};
use tokio::{io::AsyncReadExt, io::AsyncWriteExt, process::Command, task::JoinHandle};

const MAX_STREAM: usize = 1024 * 1024;
const DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const GIT_CMD_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_GIT_STDOUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_GIT_STDERR_BYTES: usize = 1024 * 1024;
const RUNTIME_ENV: [&str; 5] = ["PATH", "HOME", "TMPDIR", "USERPROFILE", "SYSTEMROOT"];
/// What a program prints on stdout at most; more fails the node, since reading the lines cut
/// could drop the last, deciding values.
pub(crate) const STDOUT_TOO_LONG: &str = "The program printed more than 1 MB";

/// The variables every Code node's program gets from the daemon's environment (before the
/// project's rules): [`RUNTIME_ENV`], and on Windows `TEMP` and `TMP`.
pub(crate) fn runtime_env_names() -> impl Iterator<Item = String> {
    let windows: &[&str] = if cfg!(windows) { &["TEMP", "TMP"] } else { &[] };
    (RUNTIME_ENV.iter().chain(windows)).map(|n| (*n).to_owned())
}

/// Aborts a spawned helper task if the owning future is dropped/cancelled early.
struct AbortOnDrop<T>(Option<JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    const fn new(handle: JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    fn take(&mut self) -> Option<JoinHandle<T>> {
        self.0.take()
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Incremental UTF-8 decoder holding trailing incomplete multi-byte sequences (1..=3 bytes)
/// across pipe chunk boundaries so valid multi-byte characters never turn into `U+FFFD`.
#[derive(Default)]
struct Utf8ChunkDecoder {
    pending: Vec<u8>,
}

impl Utf8ChunkDecoder {
    fn push(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut cursor = 0_usize;
        while cursor < self.pending.len() {
            match std::str::from_utf8(&self.pending[cursor..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    cursor = self.pending.len();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0
                        && let Ok(prefix) =
                            std::str::from_utf8(&self.pending[cursor..cursor + valid_up_to])
                    {
                        out.push_str(prefix);
                    }
                    cursor += valid_up_to;
                    if let Some(bad_len) = err.error_len() {
                        out.push('\u{FFFD}');
                        cursor += bad_len;
                    } else {
                        break;
                    }
                }
            }
        }
        if cursor >= self.pending.len() {
            self.pending.clear();
        } else if cursor > 0 {
            self.pending.drain(..cursor);
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let tail = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&tail).into_owned()
    }
}
const GIT_ENV: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// Reads what a Code node's program printed (`raw`, masked first) for `output_kind` and, for
/// [`OutputKind::Data`] with declared `data_fields`, checks it against them: one JSON document
/// as before, else its lines (`parse_code_stdout`). The message names the field.
pub(crate) fn parse_and_check_code_output(
    raw: &str,
    output_kind: OutputKind,
    data_fields: Option<&[DataFieldDef]>,
) -> Result<ParsedCodeOutput, String> {
    parse_code_stdout(&mask_code_stdout(raw), output_kind, data_fields)
}

/// [`NodeExecutor`] for deterministic `NodeKind::Code` nodes (`Python` via `uv`, `Shell` via host shell).
pub struct CodeExecutor {
    worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
    asset_store: Arc<dyn AssetStore>,
    event_sink: Arc<dyn RunEventSink>,
    workspace_is_git: bool,
    workspace_git_head: Option<String>,
    uv_bin: PathBuf,
    grace_period_ms: u64,
    /// The Git configuration of its hidden-ref commits.
    identity_env: IdentityEnv,
    plugin_tools: Option<CodePluginTools>,
    /// The run environment catalog and the harness registry; a code node runs no CLI, so no
    /// billing rule applies to it. `None`: no catalog (the project's own rules still apply).
    environment: Option<(Arc<StartupEnvironment>, Arc<dyn HarnessRegistry>)>,
    /// The run's other writable Git folders: a node that writes code works on each in a
    /// worktree of its own.
    folders: Vec<RunFolder>,
}

/// How a Code node reaches the tools of the plugins on for it: the `prometheon-tool` helper first
/// on its `PATH` and a ticket with no built-in grant, for that node's run only.
#[derive(Clone)]
pub struct CodePluginTools {
    pub service: AgentToolService,
    pub endpoint: ToolEndpoint,
    pub helper: PathBuf,
}

/// Issues a node's ticket when a plugin is on for its work, and revokes it when dropped.
struct CodeTicket<'a> {
    service: &'a AgentToolService,
    ticket: RunTicket,
}

impl Drop for CodeTicket<'_> {
    fn drop(&mut self) {
        self.service.revoke(&self.ticket);
    }
}

impl CodeExecutor {
    #[must_use]
    pub fn new(
        worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
        asset_store: Arc<dyn AssetStore>,
        event_sink: Arc<dyn RunEventSink>,
        workspace_is_git: bool,
        workspace_git_head: Option<String>,
    ) -> Self {
        let uv_bin = std::env::var_os("FLOW_UV_BIN")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("PROMETHEON_UV_BIN").filter(|v| !v.is_empty()))
            .map_or_else(|| PathBuf::from("uv"), PathBuf::from);
        Self {
            worktree_driver,
            asset_store,
            event_sink,
            workspace_is_git,
            workspace_git_head,
            uv_bin,
            grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
            identity_env: IdentityEnv::Process,
            plugin_tools: None,
            environment: None,
            folders: Vec::new(),
        }
    }

    /// The run's other writable Git folders ([`RunFolder`]).
    #[must_use]
    pub fn with_folders(mut self, folders: Vec<RunFolder>) -> Self {
        self.folders = folders;
        self
    }

    /// Filters the variables each node inherits with `environment`'s catalog and the project's
    /// rules; a billing variable is an ordinary name to a code node (it runs no CLI).
    #[must_use]
    pub fn with_environment(
        mut self,
        environment: Arc<StartupEnvironment>,
        harnesses: Arc<dyn HarnessRegistry>,
    ) -> Self {
        self.environment = Some((environment, harnesses));
        self
    }

    /// The same executor committing with the configuration `env` names, never with an identity
    /// from the daemon's environment.
    #[must_use]
    pub fn with_identity_env(mut self, env: IdentityEnv) -> Self {
        self.identity_env = env;
        self
    }

    #[must_use]
    pub fn with_uv_bin(mut self, uv_bin: impl Into<PathBuf>) -> Self {
        self.uv_bin = uv_bin.into();
        self
    }

    #[must_use]
    pub fn with_plugin_tools(mut self, tools: CodePluginTools) -> Self {
        self.plugin_tools = Some(tools);
        self
    }

    /// Puts the helper first on `cmd`'s `PATH` with a fresh ticket when a plugin is on for this
    /// node's work; the ticket lives as long as the returned guard.
    fn wire_plugin_tools(
        &self,
        req: &NodeExecutionRequest,
        workdir: &Path,
        cmd: &mut Command,
        timeout: Duration,
    ) -> Option<CodeTicket<'_>> {
        let tools = self.plugin_tools.as_ref()?;
        let (run, node) = (&req.run_id, &req.node.id);
        if !(tools.service.plugin_offers).has_offers(run, node, PluginRunKind::Work) {
            return None;
        }
        let ctx = ToolContext {
            invocation_id: format!("code_{run}_{node}_{}", req.iteration),
            run_id: run.clone(),
            node_id: node.clone(),
            kind: InvocationKind::Work,
            session_id: None,
            turn_id: None,
            card_id: None,
            workspace_root: req.workspace.workspace_root.clone(),
            working_dir: workdir.to_path_buf(),
            asset_worker: None,
            grants: ToolGrantSet::default(),
            output_contract: OutputContract::Any,
        };
        // In front of the `PATH` the filter passed, if it passed one: never the daemon's again.
        let dirs = tools.helper.parent().map(Path::to_path_buf).into_iter();
        let passed = (cmd.as_std().get_envs())
            .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
            .and_then(|(_, value)| value.map(OsStr::to_os_string));
        let rest = passed.iter().flat_map(std::env::split_paths);
        let path = std::env::join_paths(dirs.chain(rest)).ok()?;
        let ticket = tools.service.issue(ctx, timeout + Duration::from_secs(60));
        cmd.env("PATH", path)
            .env(TICKET_VAR, ticket.expose())
            .env(URL_VAR, endpoint_url(&tools.endpoint));
        Some(CodeTicket {
            service: &tools.service,
            ticket,
        })
    }

    #[must_use]
    pub const fn with_grace_period_ms(mut self, grace_period_ms: u64) -> Self {
        self.grace_period_ms = grace_period_ms;
        self
    }

    async fn fail(
        &self,
        req: &NodeExecutionRequest,
        wt: Option<PathBuf>,
        log_asset: Option<AssetHandle>,
        rollback: bool,
        msg: String,
    ) -> NodeExecutionResult {
        let rolled_back_to_ref = match (rollback, wt.as_deref(), req.prev_clean_snapshot.as_ref()) {
            (true, Some(p), Some(prev)) => self
                .worktree_driver
                .rollback(p, &prev.hidden_ref)
                .await
                .ok()
                .map(|()| prev.hidden_ref.clone()),
            _ => None,
        };
        NodeExecutionResult {
            log_asset,
            worktree_path: wt,
            rolled_back_to_ref,
            failure: Some(NodeExecutionFailure::Execution(msg)),
            ..NodeExecutionResult::default()
        }
    }
}

#[async_trait]
impl NodeExecutor for CodeExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let NodeKind::Code {
            language,
            ref script,
            output_kind,
            writes_code,
            timeout_secs,
            ref env_names,
            reviewed,
            ref data_fields,
            ref program,
        } = req.node.kind
        else {
            return Err(ContractError::InvalidInput(format!(
                "non-Code node '{}'",
                req.node.id
            )));
        };
        if !reviewed {
            return Err(ContractError::InvalidInput(format!(
                "code node '{}' is unreviewed (reviewed = false)",
                req.node.id
            )));
        }
        if timeout_secs == 0 {
            return Err(ContractError::InvalidInput(
                "timeout_secs must be > 0".into(),
            ));
        }
        // Files written before the cap keep running, at most for the cap.
        let timeout_secs = timeout_secs.min(CODE_TIMEOUT_MAX_SECS);
        if let Some(bad) =
            (env_names.iter()).find(|n| !is_valid_env_var_name(n) || is_code_input_env_name(n))
        {
            return Err(ContractError::InvalidInput(format!(
                "invalid env var '{bad}'"
            )));
        }
        if req.cancel.is_cancelled() {
            return Err(ContractError::Cancelled);
        }
        // The program, its file and its inputs are checked before anything starts.
        let (root, nid) = (&req.workspace.workspace_root, &req.node.id);
        let given = (program.as_ref(), language, script.as_str());
        let prepared =
            match prepare_program(given, &req.node.label, root, &req.inputs, &req.given).await {
                Ok(prepared) => prepared,
                Err(msg) => return Ok(self.fail(&req, None, None, false, msg).await),
            };
        // Still only what it got before (the runtime basics and what it declares), now through
        // the run environment filter: the project's rules apply, and no billing rule (no CLI).
        let inherits: Vec<String> = runtime_env_names()
            .chain(env_names.iter().cloned())
            .collect();
        let node = EnvFor {
            scope: EnvScope::Agent,
            agent_id: None,
            keep_names: env_names,
            own_names: &[],
            harness: None,
            only: Some(&inherits),
        };
        let no_catalog = EnvCatalogFile::default();
        let (catalog, registry) = match &self.environment {
            Some((env, harnesses)) => (&env.catalog, Some(harnesses.as_ref())),
            None => (&no_catalog, None),
        };
        let passed = (workspace_process_env(catalog, registry, root, &node).await)
            .map_err(ContractError::Other)?
            .passed;

        let scratch = req
            .workspace
            .run_scratch_dir(&req.run_id, nid)
            .ok_or_else(|| ContractError::InvalidInput("invalid run_id or node_id".into()))?;
        tokio::fs::create_dir_all(&scratch).await?;
        // The node's own text runs from a scratch copy, as before; a project file as it is.
        let inline = if prepared.file.is_some() {
            None
        } else {
            let ext = inline_script_extension(prepared.runner, CodeHostOs::current());
            let Some(ext) = ext else {
                let msg = format!("Code node '{}' needs a file to start", req.node.label);
                return Ok(self.fail(&req, None, None, false, msg).await);
            };
            let at = scratch.join(format!("code_iter_{}.{ext}", req.iteration));
            Some(std::path::absolute(&at).unwrap_or(at))
        };
        let Some(file) = prepared.file.as_ref().or(inline.as_ref()) else {
            return Err(ContractError::Other("no program file".to_owned()));
        };
        let line =
            match code_command_line(prepared.runner, file, &prepared.args, CodeHostOs::current()) {
                Ok(line) => line,
                Err(msg) => return Ok(self.fail(&req, None, None, false, msg).await),
            };

        let (workdir, wt_path, base_snap) = self.acquire_workdir(&req).await?;
        if let (true, Some(((first, _), rest))) =
            (self.workspace_is_git, req.workspace_inputs.split_first())
        {
            let mut merged = vec![first.as_str()];
            for (other, snap) in rest {
                if self.worktree_driver.merge_snapshot(&workdir, snap).await?
                    == WorktreeMergeOutcome::Conflict
                {
                    let msg = format!("the work of {} and {other} conflicts", merged.join(", "));
                    return Ok(self.fail(&req, wt_path, None, false, msg).await);
                }
                merged.push(other.as_str());
            }
        }
        // What a node that writes nothing hands on when it merged the work of several: the
        // merge, read before its program runs (a commit of its own is never handed on).
        let merged = req.workspace_inputs.len() > 1;
        let merged_head = match (merged, wt_path.as_deref()) {
            (true, Some(wt)) => Some(head_of(wt).await?),
            (true, None) | (false, _) => None,
        };

        // A node that writes code works on each other folder in its own worktree of it, and so
        // does one that writes nothing but merges the work of several there.
        let handed: Vec<_> = if req.workspace_inputs.is_empty() {
            vec![(NodeId::from("workspace"), base_snap.clone())]
        } else {
            req.workspace_inputs.clone()
        };
        let folders = if writes_code || merged {
            &self.folders[..]
        } else {
            &[][..]
        };
        let driver = self.worktree_driver.as_ref();
        let trees = match acquire_folders(driver, &req, folders, &handed).await {
            Ok(trees) => trees,
            Err(NodeExecutionFailure::Execution(msg)) => {
                return Ok(self.fail(&req, wt_path, None, false, msg).await);
            }
            Err(NodeExecutionFailure::Contract(err)) => return Err(err),
        };
        let mut tree_heads = Vec::new();
        if !writes_code {
            for tree in &trees {
                tree_heads.push(head_of(&tree.path).await?);
            }
        }

        // In a folder without Git the program runs in the folder itself, as an agent does there:
        // nothing is copied aside or put back, whatever it writes.

        if let Some(at) = &inline {
            tokio::fs::write(at, script).await?;
        }
        let prompt = if let Some(FlowValue::Text(t)) =
            req.inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT))
        {
            Some(t.clone())
        } else {
            None
        };
        let input_env = prepared.named.as_ref().map_or_default(code_input_env);
        let mut stdin = serde_json::to_vec(&CodeNodeStdinPayload {
            run_id: req.run_id.clone(),
            node_id: nid.clone(),
            step_id: req.node.ui_meta.as_ref().and_then(|m| m.turn_id.clone()),
            iteration: req.iteration,
            output_kind,
            workspace_root: workdir.clone(),
            inputs: req.inputs.clone(),
            prompt,
            folders: (!trees.is_empty()).then(|| {
                let at = |t: &flow_engine::executors::FolderTree<'_>| t.path.clone();
                trees
                    .iter()
                    .map(|t| (t.folder.slug.clone(), at(t)))
                    .collect()
            }),
            named: prepared.named.clone(),
        })
        .map_err(|e| ContractError::InvalidInput(format!("stdin JSON: {e}")))?;
        stdin.push(b'\n');

        let live = Live {
            run_id: req.run_id.clone(),
            node_id: nid.clone(),
            sink: Arc::clone(&self.event_sink),
        };
        for note in input_env.notes() {
            live.emit(LogStream::System, format!("{note}\n")).await;
        }
        let timeout = Duration::from_secs(u64::from(timeout_secs));
        let key = req.run_key.as_ref();
        let started_by = ProgramStart {
            uv_bin: &self.uv_bin,
            line: &line,
            runner: prepared.runner,
        };
        let mut cmd = build_cmd(&started_by, &workdir, &passed, key, &input_env.vars);
        let ticket = self.wire_plugin_tools(&req, &workdir, &mut cmd, timeout);
        let watch = RunWatch {
            cancel: &req.cancel,
            timeout,
            grace_period_ms: self.grace_period_ms,
            live: Some(live),
        };
        let child_res = run_program(&started_by, cmd, stdin, watch).await;
        drop(ticket);
        // A node that does not change the project has what it wrote thrown away, and says so:
        // one line naming the files, in its log and on its views.
        let mut not_kept = None;
        if let (false, Some(wt)) = (writes_code, wt_path.as_deref()) {
            not_kept = not_kept_note(&written_files(wt).await)
                .map(|note| flow_engine::mask_secrets(&note).into_owned());
            discard_git(wt).await?;
        }
        if let Some(note) = &not_kept {
            self.event_sink
                .emit(RunEvent::NodeLogChunk {
                    run_id: req.run_id.clone(),
                    node_id: nid.clone(),
                    stream: LogStream::System,
                    text: format!("{note}\n"),
                    timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
                })
                .await;
        }
        // What it wrote in another folder is discarded too: it hands on the merge there.
        for (tree, head) in trees.iter().zip(&tree_heads) {
            reset_to(&tree.path, head).await?;
        }

        let ran = match child_res? {
            Ok(ran) => ran,
            Err(msg) => return Ok(self.fail(&req, wt_path, None, false, msg).await),
        };
        let raw_stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
        let mut kept_log = ran.stderr.clone();
        if let Some(note) = &not_kept {
            if !kept_log.is_empty() && !kept_log.ends_with(b"\n") {
                kept_log.push(b'\n');
            }
            kept_log.extend_from_slice(format!("{note}\n").as_bytes());
        }
        let log_asset = seal_log(
            self.asset_store.as_ref(),
            self.event_sink.as_ref(),
            &req.run_id,
            nid,
            &String::from_utf8_lossy(&ran.stdout_masked),
            &kept_log,
        )
        .await;
        if ran.cancelled {
            return Err(ContractError::Cancelled);
        }

        let parsed = match ran.failure(timeout_secs) {
            Some(msg) => Err(msg),
            None => parse_and_check_code_output(&raw_stdout, output_kind, data_fields.as_deref()),
        };
        let parsed = match parsed {
            Ok(p) => p,
            Err(msg) => return Ok(self.fail(&req, wt_path, log_asset, writes_code, msg).await),
        };

        let (mut out_snap, checkpoint_ref) = self
            .finalize_workspace(
                &req,
                wt_path.as_deref(),
                base_snap,
                (writes_code, output_kind),
                merged_head,
            )
            .await?;
        if !trees.is_empty() {
            out_snap.folder_heads = checkpoint_folders(driver, &req, &trees).await?;
        }
        let out_text = if let FlowValue::Text(s) = &parsed.value {
            s.clone()
        } else {
            parsed
                .brief
                .unwrap_or_else(|| serde_json::to_string(&parsed.json).unwrap_or_default())
        };
        Ok(NodeExecutionResult {
            outputs: BTreeMap::from([
                (
                    PortId::from(ports::HARNESS_OUT_WORKSPACE),
                    FlowValue::Workspace(out_snap),
                ),
                (
                    PortId::from(ports::HARNESS_OUT_RESULT),
                    FlowValue::Json(parsed.json),
                ),
                (
                    PortId::from(ports::HARNESS_OUT_TEXT),
                    FlowValue::Text(out_text),
                ),
            ]),
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            log_asset,
            worktree_path: wt_path,
            checkpoint_ref,
            rolled_back_to_ref: None,
            failure: None,
        })
    }
}

impl CodeExecutor {
    async fn acquire_workdir(
        &self,
        req: &NodeExecutionRequest,
    ) -> ContractResult<(PathBuf, Option<PathBuf>, GitSnapshot)> {
        let mut base = GitSnapshot {
            repo_root: req.workspace.workspace_root.clone(),
            commit_sha: self.workspace_git_head.clone().unwrap_or_default(),
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        };
        if !self.workspace_is_git {
            base.commit_sha.clear();
            return Ok((req.workspace.workspace_root.clone(), None, base));
        }
        let mut ws_inputs = req.workspace_inputs.clone();
        if ws_inputs.is_empty()
            && let Some(s) = [ports::HARNESS_IN_WORKSPACE, ports::HARNESS_IN_FEEDBACK]
                .into_iter()
                .find_map(|p| {
                    if let Some(FlowValue::Workspace(s)) = req.inputs.get(&PortId::from(p)) {
                        Some(s.clone())
                    } else {
                        None
                    }
                })
        {
            ws_inputs.push((NodeId::from("workspace"), s));
        }
        if let Some((_, s)) = ws_inputs.first() {
            base = s.clone();
        }
        let dest = req
            .workspace
            .run_worktree(&req.run_id, &req.node.id)
            .ok_or_else(|| ContractError::InvalidInput("invalid worktree path".into()))?;
        let reuse = req.iteration > 1
            && ws_inputs.len() <= 1
            && self
                .worktree_driver
                .can_reuse_worktree(&req.run_id, &req.node.id, &base.commit_sha)
                .await;
        let wt = self
            .worktree_driver
            .acquire(&req.run_id, &req.node.id, &base, &dest, reuse)
            .await?;
        Ok((wt.clone(), Some(wt), base))
    }

    async fn finalize_workspace(
        &self,
        req: &NodeExecutionRequest,
        wt: Option<&Path>,
        mut base: GitSnapshot,
        (writes_code, output_kind): (bool, OutputKind),
        merged_head: Option<String>,
    ) -> ContractResult<(GitSnapshot, Option<String>)> {
        let Some(wt) = wt else {
            return Ok((base, None));
        };
        let hidden_ref = format!(
            "refs/flows/{}/{}/iter_{}",
            req.run_id, req.node.id, req.iteration
        );
        if writes_code && output_kind == OutputKind::Code {
            let snap = commit_attributed(
                wt,
                &req.workspace.workspace_root,
                &req.node.id,
                &req.node.label,
                &hidden_ref,
                self.asset_store.as_ref(),
                &self.identity_env,
            )
            .await?;
            self.worktree_driver
                .record_head_commit(wt, &snap.commit_sha)
                .await;
            return Ok((snap, Some(hidden_ref)));
        }
        if writes_code {
            let mut snap = self.worktree_driver.checkpoint(wt, &hidden_ref).await?;
            snap.repo_root.clone_from(&req.workspace.workspace_root);
            return Ok((snap, Some(hidden_ref)));
        }
        base.repo_root = req.workspace.workspace_root.clone();
        // One that merged the work of several nodes hands on the merge, kept under its own
        // hidden ref: the first input alone would lose the others' work.
        if let Some(head) = merged_head {
            git(wt, ["update-ref", "--no-deref", &hidden_ref, &head]).await?;
            base.commit_sha = head;
            base.hidden_ref = hidden_ref;
            base.diff_asset = None;
        } else if base.commit_sha.trim().is_empty() {
            base.commit_sha = head_of(wt).await?;
        }
        Ok((base, None))
    }
}

/// How a node's program starts ([`build_cmd`]): its command line, its runner and where `uv` is.
pub(crate) struct ProgramStart<'a> {
    pub uv_bin: &'a Path,
    pub line: &'a CodeCommandLine,
    pub runner: CodeRunner,
}

impl ProgramStart<'_> {
    /// What the person reads when it could not start: the name it was looked up by.
    fn shown_launcher(&self) -> String {
        match self.line.launcher {
            CodeLauncher::Uv => self.uv_bin.display().to_string(),
            CodeLauncher::TheFile => self.line.file.display().to_string(),
            CodeLauncher::Python3
            | CodeLauncher::Python
            | CodeLauncher::Node
            | CodeLauncher::Sh
            | CodeLauncher::Cmd => self.line.launcher.program_name().unwrap_or("").to_owned(),
        }
    }

    /// The sentence for a program that did not start.
    fn not_started(&self, err: &std::io::Error) -> String {
        let name = self.shown_launcher();
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("{name} was not found. Install it, or pick another way under \"Started with\".")
        } else {
            format!("The program could not start with {name}: {err}")
        }
    }
}

/// The node's command: the launcher, its words, the file, the author's fixed words; only the
/// variables named in `inherited` of the daemon's environment, the run key the daemon gives it,
/// the named inputs (`PROMETHEON_IN_*`) and, for Python, unbuffered output so its lines arrive
/// as they are printed.
pub(crate) fn build_cmd(
    start: &ProgramStart<'_>,
    workdir: &Path,
    inherited: &[String],
    run_key: Option<&RunKey>,
    input_vars: &[(String, String)],
) -> Command {
    let line = start.line;
    let mut cmd = match line.launcher {
        CodeLauncher::Uv => Command::new(start.uv_bin),
        CodeLauncher::TheFile => Command::new(&line.file),
        CodeLauncher::Python3
        | CodeLauncher::Python
        | CodeLauncher::Node
        | CodeLauncher::Sh
        | CodeLauncher::Cmd => Command::new(line.launcher.program_name().unwrap_or("")),
    };
    add_program_words(&mut cmd, line);
    cmd.current_dir(workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear();
    for key in inherited
        .iter()
        // Never the daemon's own run key (a daemon started inside a keyed run has one).
        .filter(|name| name.as_str() != RUN_KEY_ENV_VAR)
    {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    for (name, value) in input_vars {
        cmd.env(name, value);
    }
    if matches!(start.runner, CodeRunner::Python | CodeRunner::Uv) {
        cmd.env("PYTHONUNBUFFERED", "1");
    }
    // Set by the daemon after its runtime variables, so no listed name stands in for it.
    if let Some(key) = run_key {
        cmd.env(RUN_KEY_ENV_VAR, key.to_string());
    }
    configure_process_group(&mut cmd);
    cmd
}

/// The launcher's words, the file (unless it starts itself) and the fixed words.
#[cfg(not(windows))]
fn add_program_words(cmd: &mut Command, line: &CodeCommandLine) {
    cmd.args(&line.before_file);
    if line.launcher != CodeLauncher::TheFile {
        cmd.arg(&line.file);
    }
    cmd.args(&line.after_file);
}

/// The launcher's words, the file (unless it starts itself) and the fixed words. `cmd` gets
/// `/S /C ""<file>" "<word>" …"` as one raw argument, so a path with spaces and parentheses
/// survives its own quoting rules (the characters it reads as its own are refused earlier).
#[cfg(windows)]
fn add_program_words(cmd: &mut Command, line: &CodeCommandLine) {
    use std::os::windows::process::CommandExt as _;
    if line.launcher != CodeLauncher::Cmd {
        cmd.args(&line.before_file);
        if line.launcher != CodeLauncher::TheFile {
            cmd.arg(&line.file);
        }
        cmd.args(&line.after_file);
        return;
    }
    let words: Vec<String> = std::iter::once(line.file.display().to_string())
        .chain(line.after_file.iter().cloned())
        .map(|w| format!("\"{w}\""))
        .collect();
    let std = cmd.as_std_mut();
    std.raw_arg("/S")
        .raw_arg("/C")
        .raw_arg(format!("\"{}\"", words.join(" ")));
}

/// The program a Code node runs, checked before anything starts: its runner, the project file
/// (as it is in the folder now) or `None` for the node's own text, the fixed words and the
/// named inputs' values (`None` when it declares none).
#[derive(Debug)]
pub(crate) struct PreparedProgram {
    pub runner: CodeRunner,
    pub file: Option<PathBuf>,
    pub args: Vec<String>,
    pub named: Option<BTreeMap<String, serde_json::Value>>,
}

/// [`PreparedProgram`] of `(program, language, script)`, a node labelled `label` of the project
/// folder `root`, handed `handed` in a session given `given`. A node without `program` runs its
/// text by `language`, as before.
///
/// # Errors
/// The sentence a person reads: a rule of the program broken, a required input with no value,
/// a file not found or outside the project folder.
pub(crate) async fn prepare_program(
    (program, language, script): (Option<&CodeProgramDef>, CodeLanguage, &str),
    label: &str,
    root: &Path,
    handed: &BTreeMap<PortId, FlowValue>,
    given: &BTreeMap<String, String>,
) -> Result<PreparedProgram, String> {
    let Some(program) = program else {
        return Ok(PreparedProgram {
            runner: effective_runner(None, language),
            file: None,
            args: Vec::new(),
            named: None,
        });
    };
    if let Some(problem) = validate_code_program(program, script, label)
        .into_iter()
        .next()
    {
        return Err(problem.message);
    }
    let named = match &program.inputs {
        Some(defs) => Some(resolve_code_inputs(defs, handed, given)?),
        None => None,
    };
    let file = match &program.file {
        Some(file) => Some(project_program_file(root, file).await?),
        None => None,
    };
    Ok(PreparedProgram {
        runner: effective_runner(program.runner, language),
        file,
        args: program.args.clone().unwrap_or_default(),
        named,
    })
}

/// The full path of the project file `file` under the project folder `root`, links resolved:
/// it must be a regular file inside that folder.
///
/// # Errors
/// `The program <file> was not found in <folder>`, `… is outside the project folder` or
/// `… is not a file`.
pub(crate) async fn project_program_file(root: &Path, file: &str) -> Result<PathBuf, String> {
    let shown: String = file.chars().take(200).collect();
    let not_found =
        |folder: &Path| format!("The program {shown} was not found in {}", folder.display());
    let folder = tokio::fs::canonicalize(root)
        .await
        .map_err(|_| not_found(root))?;
    if !is_safe_relative_path(file) {
        return Err(format!("The program {shown} is outside the project folder"));
    }
    let real = tokio::fs::canonicalize(folder.join(file.trim()))
        .await
        .map_err(|_| not_found(&folder))?;
    if !real.starts_with(&folder) {
        return Err(format!("The program {shown} is outside the project folder"));
    }
    match tokio::fs::metadata(&real).await {
        Ok(meta) if meta.is_file() => Ok(without_verbatim_prefix(real)),
        Ok(_) => Err(format!("The program {shown} is not a file")),
        Err(_) => Err(not_found(&folder)),
    }
}

/// Where a node's printed lines go while it runs.
#[derive(Clone)]
pub(crate) struct Live {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub sink: Arc<dyn RunEventSink>,
}

impl Live {
    async fn emit(&self, stream: LogStream, text: String) {
        if text.is_empty() {
            return;
        }
        self.sink
            .emit(RunEvent::NodeLogChunk {
                run_id: self.run_id.clone(),
                node_id: self.node_id.clone(),
                stream,
                text,
                timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
            })
            .await;
    }
}

/// What a program run is watched for: a stop, its time limit, and where its lines go live.
pub(crate) struct RunWatch<'a> {
    pub cancel: &'a tokio_util::sync::CancellationToken,
    pub timeout: Duration,
    pub grace_period_ms: u64,
    pub live: Option<Live>,
}

/// How a program ended: its exit code, whether it was stopped, its raw stdout for the reader
/// (at most [`MAX_STREAM`] bytes, `stdout_too_long` when it printed more), the same masked,
/// and its stderr, masked. Only the masked ones are shown, streamed or kept.
pub(crate) struct ProgramRun {
    pub code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub wait_err: Option<std::io::Error>,
    pub stdout: Vec<u8>,
    pub stdout_masked: Vec<u8>,
    pub stdout_too_long: bool,
    pub stderr: Vec<u8>,
}

impl ProgramRun {
    /// Why the run failed before its output is read; `None` when it exited 0 within its limits.
    pub(crate) fn failure(&self, timeout_secs: u32) -> Option<String> {
        if let Some(err) = &self.wait_err {
            Some(format!("The program could not be waited for: {err}"))
        } else if self.timed_out {
            Some(format!(
                "The program timed out after {timeout_secs} s and was stopped"
            ))
        } else if self.code != Some(0) {
            Some(format!(
                "The program exited with status {}",
                self.code.unwrap_or(-1)
            ))
        } else if self.stdout_too_long {
            Some(STDOUT_TOO_LONG.to_owned())
        } else {
            None
        }
    }
}

/// Starts `cmd` (built from `start`), hands it `stdin_bytes` and waits until it ends, is
/// stopped or runs out of time; the whole process tree is killed then (after a clean exit too),
/// before its last output is read. stdout lines and stderr are emitted live, masked, when
/// `watch.live` is set.
///
/// # Errors
/// The inner `Err` is the sentence for a program that did not start; the outer one a failure
/// to watch its process tree.
pub(crate) async fn run_program(
    start: &ProgramStart<'_>,
    mut cmd: Command,
    stdin_bytes: Vec<u8>,
    watch: RunWatch<'_>,
) -> ContractResult<Result<ProgramRun, String>> {
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return Ok(Err(start.not_started(&err))),
    };
    let mut guard = ProcessTreeGuard::attach(&child)
        .map_err(|e| ContractError::Harness(format!("guard: {e}")))?;
    let stdin_task = child.stdin.take().map(|mut p| {
        AbortOnDrop::new(tokio::spawn(async move {
            let _ = p.write_all(&stdin_bytes).await;
            let _ = p.shutdown().await;
        }))
    });
    let stop = tokio_util::sync::CancellationToken::new();
    let mut out_r = StreamReader::new(
        (child.stdout.take())
            .map(|r| tokio::spawn(drain_stdout(r, watch.live.clone(), stop.clone()))),
    );
    let mut err_r = StreamReader::new(
        (child.stderr.take())
            .map(|r| tokio::spawn(drain_stream(r, watch.live.clone(), stop.clone()))),
    );

    let (code, timed_out, cancelled, wait_err) = tokio::select! {
        biased;
        () = watch.cancel.cancelled() => (None, false, true, None),
        res = tokio::time::timeout(watch.timeout, child.wait()) => match res {
            Ok(Ok(s)) => (s.code(), false, false, None),
            Ok(Err(e)) => (None, false, false, Some(e)),
            Err(_) => (None, true, false, None),
        },
    };
    if let Some(mut guard_task) = stdin_task
        && let Some(t) = guard_task.take()
    {
        t.abort();
        let _ = t.await;
    }
    // After a clean exit the streams end at once unless a child still holds them: one passing
    // the last lines on (a logger, `tee`) gets DRAIN_TIMEOUT to finish before the tree is
    // stopped, one left running in the background is stopped then.
    if !(timed_out || cancelled || wait_err.is_some()) {
        tokio::join!(
            out_r.ended_within(DRAIN_TIMEOUT),
            err_r.ended_within(DRAIN_TIMEOUT)
        );
    }
    terminate_process_tree(&mut child, &mut guard, watch.grace_period_ms).await;
    // With the tree gone the streams end. A process that left the tree and still holds one is
    // not waited for: the readers are told to stop and keep what they read.
    let (out_ended, err_ended) = tokio::join!(
        out_r.ended_within(DRAIN_TIMEOUT),
        err_r.ended_within(DRAIN_TIMEOUT)
    );
    if !(out_ended && err_ended) {
        stop.cancel();
        tokio::join!(
            out_r.ended_within(DRAIN_TIMEOUT),
            err_r.ended_within(DRAIN_TIMEOUT)
        );
    }
    let (out, err_b) = (out_r.into_read(), err_r.into_read());
    Ok(Ok(ProgramRun {
        code,
        timed_out,
        cancelled,
        wait_err,
        stdout: out.raw,
        stdout_masked: out.masked,
        stdout_too_long: out.too_long,
        stderr: err_b,
    }))
}

/// What a program printed on stdout: the raw bytes for the reader, at most [`MAX_STREAM`]
/// (`too_long` when it printed more), and the same bytes masked as one stream, so a key block
/// over several lines is masked too: only those are shown, streamed or kept.
#[derive(Default)]
struct StdoutRead {
    raw: Vec<u8>,
    masked: Vec<u8>,
    too_long: bool,
}

/// Reads a program's stdout ([`StdoutRead`]); with `live`, each whole line of the masked text
/// is emitted as `Stdout` as it comes.
async fn drain_stdout<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    live: Option<Live>,
    stop: tokio_util::sync::CancellationToken,
) -> StdoutRead {
    let (mut read, mut buf) = (StdoutRead::default(), [0_u8; 8192]);
    let mut mask = flow_engine::MaskedStream::default();
    let mut pending: Vec<u8> = Vec::new();
    while let Some(n) = read_until_stopped(&mut reader, &mut buf, &stop).await {
        let Some(slice) = buf.get(..n).filter(|s| !s.is_empty()) else {
            break;
        };
        let room = MAX_STREAM.saturating_sub(read.raw.len());
        read.too_long |= slice.len() > room;
        let kept = slice.get(..slice.len().min(room)).unwrap_or_default();
        read.raw.extend_from_slice(kept);
        let shown = mask.push(kept);
        read.masked.extend_from_slice(&shown);
        let Some(live) = &live else { continue };
        pending.extend_from_slice(&shown);
        // Whole lines only, so each chunk reads line by line as the reader reads them.
        if let Some(last) = pending.iter().rposition(|b| *b == b'\n') {
            let lines: Vec<u8> = pending.drain(..=last).collect();
            live.emit(
                LogStream::Stdout,
                String::from_utf8_lossy(&lines).into_owned(),
            )
            .await;
        }
    }
    let tail = mask.finish();
    read.masked.extend_from_slice(&tail);
    if let Some(live) = &live {
        pending.extend_from_slice(&tail);
        live.emit(
            LogStream::Stdout,
            String::from_utf8_lossy(&pending).into_owned(),
        )
        .await;
    }
    read
}

/// Reads a program's stderr masked (a key split across two writes too), at most
/// [`MAX_STREAM`] bytes kept; emitted live as `Stderr` when `live` is set.
async fn drain_stream<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    live: Option<Live>,
    stop: tokio_util::sync::CancellationToken,
) -> Vec<u8> {
    let (mut out, mut buf) = (Vec::new(), [0_u8; 4096]);
    let mut mask = flow_engine::MaskedStream::default();
    let mut decoder = Utf8ChunkDecoder::default();
    while let Some(n) = read_until_stopped(&mut reader, &mut buf, &stop).await {
        let Some(slice) = buf.get(..n).filter(|s| !s.is_empty()) else {
            break;
        };
        let chunk = mask.push(slice);
        keep_stderr_chunk(&mut out, &chunk, &mut decoder, live.as_ref()).await;
    }
    let tail = mask.finish();
    keep_stderr_chunk(&mut out, &tail, &mut decoder, live.as_ref()).await;
    if let Some(live) = &live {
        live.emit(LogStream::Stderr, decoder.finish()).await;
    }
    out
}

async fn keep_stderr_chunk(
    out: &mut Vec<u8>,
    chunk: &[u8],
    decoder: &mut Utf8ChunkDecoder,
    live: Option<&Live>,
) {
    if chunk.is_empty() {
        return;
    }
    if let Some(k) = chunk.get(..chunk.len().min(MAX_STREAM.saturating_sub(out.len()))) {
        out.extend_from_slice(k);
    }
    if let Some(live) = live {
        live.emit(LogStream::Stderr, decoder.push(chunk)).await;
    }
}

/// The next read of `reader` into `buf`: `None` at an error or once `stop` is cancelled, the
/// reader then ending with what it read so far.
async fn read_until_stopped<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut [u8],
    stop: &tokio_util::sync::CancellationToken,
) -> Option<usize> {
    tokio::select! {
        biased;
        () = stop.cancelled() => None,
        read = reader.read(buf) => read.ok(),
    }
}

/// A task reading one of a program's streams ([`drain_stdout`], [`drain_stream`]), and what it
/// returned once it ended.
struct StreamReader<T> {
    task: Option<AbortOnDrop<T>>,
    done: Option<T>,
}

impl<T: Default> StreamReader<T> {
    fn new(task: Option<JoinHandle<T>>) -> Self {
        Self {
            task: task.map(AbortOnDrop::new),
            done: None,
        }
    }

    /// Waits up to `wait` for the task to end; whether it has (or there is none).
    async fn ended_within(&mut self, wait: Duration) -> bool {
        if self.done.is_some() {
            return true;
        }
        let Some(handle) = self.task.as_mut().and_then(|t| t.0.as_mut()) else {
            return true;
        };
        let Ok(res) = tokio::time::timeout(wait, handle).await else {
            return false;
        };
        if let Some(task) = self.task.as_mut() {
            task.0 = None;
        }
        self.done = Some(res.unwrap_or_default());
        true
    }

    /// What the task returned; nothing when it never ended (it is aborted then).
    fn into_read(mut self) -> T {
        self.done.take().unwrap_or_default()
    }
}

async fn drain_bounded<R: tokio::io::AsyncRead + Unpin>(mut reader: R, cap: usize) -> Vec<u8> {
    let (mut out, mut buf) = (Vec::new(), [0_u8; 8192]);
    while let Ok(n) = reader.read(&mut buf).await {
        let Some(slice) = buf.get(..n).filter(|s| !s.is_empty()) else {
            break;
        };
        if let Some(k) = slice.get(..slice.len().min(cap.saturating_sub(out.len()))) {
            out.extend_from_slice(k);
        }
    }
    out
}

/// What a git command's reader task read, or the default when it did not end within
/// [`DRAIN_TIMEOUT`] (the `bool` is then `true`).
async fn drain_reader<T: Default>(task: Option<AbortOnDrop<T>>) -> (T, bool) {
    let Some(mut task) = task else {
        return (T::default(), false);
    };
    let Some(handle) = task.0.as_mut() else {
        return (T::default(), false);
    };
    if let Ok(res) = tokio::time::timeout(DRAIN_TIMEOUT, handle).await {
        task.0 = None;
        (res.unwrap_or_default(), false)
    } else {
        if let Some(handle) = task.take() {
            handle.abort();
            let _ = handle.await;
        }
        (T::default(), true)
    }
}

/// Keeps the node's log: what it printed on stdout, then on stderr, both masked.
async fn seal_log(
    assets: &dyn AssetStore,
    sink: &dyn RunEventSink,
    run_id: &RunId,
    node_id: &NodeId,
    stdout: &str,
    stderr: &[u8],
) -> Option<AssetHandle> {
    let mut log = stdout.as_bytes().to_vec();
    if !log.is_empty() && !log.ends_with(b"\n") {
        log.push(b'\n');
    }
    log.extend_from_slice(stderr);
    let handle = assets
        .put_bytes(
            &log,
            &format!("{}.log", node_id.as_str()),
            AssetKind::Log,
            "text/plain",
            node_id,
        )
        .await
        .ok()?;
    sink.emit(RunEvent::NodeLogSealed {
        run_id: run_id.clone(),
        node_id: node_id.clone(),
        log_asset: handle.clone(),
    })
    .await;
    Some(handle)
}

async fn git<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(
    cwd: &Path,
    args: I,
) -> ContractResult<Vec<u8>> {
    git_env(cwd, args, &[]).await
}

/// [`git`] with environment changes: `Some` sets a variable, `None` removes it.
async fn git_env<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<Vec<u8>> {
    git_env_with_timeout(cwd, args, envs, GIT_CMD_TIMEOUT).await
}

async fn git_env_with_timeout<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
    timeout: Duration,
) -> ContractResult<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in GIT_ENV {
        cmd.env_remove(key);
    }
    for (key, value) in envs {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    configure_process_group(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| ContractError::Git(format!("spawn git: {e}")))?;
    let mut guard = ProcessTreeGuard::attach(&child)
        .map_err(|e| ContractError::Git(format!("attach git process guard: {e}")))?;
    let out_task = child
        .stdout
        .take()
        .map(|r| AbortOnDrop::new(tokio::spawn(drain_bounded(r, MAX_GIT_STDOUT_BYTES))));
    let err_task = child
        .stderr
        .take()
        .map(|r| AbortOnDrop::new(tokio::spawn(drain_bounded(r, MAX_GIT_STDERR_BYTES))));

    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
            return Err(ContractError::Git(format!("wait git: {err}")));
        }
        Err(_) => {
            terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
            return Err(ContractError::Git(format!(
                "git timed out after {}s",
                timeout.as_secs()
            )));
        }
    };
    let ((stdout, oc), (stderr, ec)) = tokio::join!(drain_reader(out_task), drain_reader(err_task));
    if oc || ec {
        terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
    } else {
        guard.disarm();
    }
    if !status.success() {
        return Err(ContractError::Git(format!(
            "git failed ({:?}): {}",
            status.code(),
            String::from_utf8_lossy(&stderr).trim()
        )));
    }
    Ok(stdout)
}

/// The commit checked out in `worktree`.
async fn head_of(worktree: &Path) -> ContractResult<String> {
    let out = git(worktree, ["rev-parse", "HEAD"]).await?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

/// `worktree` back at `head`, with nothing left of what was written in it since.
async fn reset_to(worktree: &Path, head: &str) -> ContractResult<()> {
    git(worktree, ["reset", "--hard", head]).await?;
    git(worktree, ["clean", "-fd", "-e", ".prometheon"]).await?;
    Ok(())
}

/// Why a node's written files were not kept, as its note says it (after the count).
pub(crate) const NOT_KEPT_WHY: &str = "not kept, because this node doesn't change the project";

/// Files a note names before "and N more".
const NOT_KEPT_NAMED: usize = 5;

/// The note of a node that does not change the project on the files it wrote (`paths`, relative
/// to its checkout), thrown away after it ran: "It wrote 2 files that were not kept, because
/// this node doesn't change the project: out.txt, data.json", at most five named, then "and N
/// more". `None` when it wrote none.
#[must_use]
pub fn not_kept_note(paths: &[String]) -> Option<String> {
    let (first, rest) = (
        paths.iter().take(NOT_KEPT_NAMED),
        paths.len().checked_sub(NOT_KEPT_NAMED),
    );
    let named = first.map(String::as_str).collect::<Vec<_>>().join(", ");
    let count = match paths.len() {
        0 => return None,
        1 => "1 file that was".to_owned(),
        n => format!("{n} files that were"),
    };
    let more = match rest {
        Some(n) if n > 0 => format!(" and {n} more"),
        Some(_) | None => String::new(),
    };
    Some(format!("It wrote {count} {NOT_KEPT_WHY}: {named}{more}"))
}

/// Whether a line of a node's log is its [`not_kept_note`] (the daemon's own System line).
#[must_use]
pub fn is_not_kept_note(line: &str) -> bool {
    line.starts_with("It wrote ") && line.contains(NOT_KEPT_WHY)
}

/// The files a program wrote in `worktree` since its head (new or changed, not removed), by
/// their paths in it, the way Git lists them; none when Git cannot say.
async fn written_files(worktree: &Path) -> Vec<String> {
    let args = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ];
    let Ok(out) = git(worktree, args).await else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in out.split(|b| *b == 0) {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        let path = String::from_utf8_lossy(path).into_owned();
        if code.contains(&b'D') || path.starts_with(".prometheon/") || path.is_empty() {
            continue;
        }
        files.push(path);
    }
    files
}

async fn discard_git(worktree: &Path) -> ContractResult<()> {
    let top = PathBuf::from(
        String::from_utf8_lossy(&git(worktree, ["rev-parse", "--show-toplevel"]).await?).trim(),
    );
    git(&top, ["reset", "--hard", "HEAD"]).await?;
    git(&top, ["clean", "-fd", "-e", ".prometheon"]).await?;
    Ok(())
}

async fn commit_attributed(
    worktree: &Path,
    ws_root: &Path,
    node_id: &NodeId,
    label: &str,
    hidden_ref: &str,
    assets: &dyn AssetStore,
    env: &IdentityEnv,
) -> ContractResult<GitSnapshot> {
    let top = PathBuf::from(
        String::from_utf8_lossy(&git(worktree, ["rev-parse", "--show-toplevel"]).await?).trim(),
    );
    let diff_asset = if git(&top, ["status", "--porcelain"])
        .await?
        .iter()
        .all(u8::is_ascii_whitespace)
    {
        None
    } else {
        git(&top, ["add", "-A"]).await?;
        let diff = git(&top, ["diff", "--cached", "--stat", "--patch"]).await?;
        let asset = if diff.iter().all(u8::is_ascii_whitespace) {
            None
        } else {
            Some(
                assets
                    .put_bytes(&diff, "diff.patch", AssetKind::Text, "text/x-diff", node_id)
                    .await?,
            )
        };
        let cleaned: String = label
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '<' | '>'))
            .collect();
        let author = match cleaned.trim() {
            "" => node_id.as_str(),
            s => s,
        };
        let (cfg, msg) = (
            format!("user.name={author}"),
            format!("code({author}): apply changes ({})", node_id.as_str()),
        );
        // IDENTITY-FALLBACK: the commit is attributed to the code node (its label and
        // prometheon@local), never the user; whether to keep that is a separate product
        // decision. The rest of the configuration is `env`'s, with no identity variables.
        git_env(
            &top,
            [
                "-c",
                &cfg,
                "-c",
                "user.email=prometheon@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "-m",
                &msg,
            ],
            &env.vars(),
        )
        .await?;
        asset
    };
    let commit_sha = String::from_utf8_lossy(&git(&top, ["rev-parse", "HEAD"]).await?)
        .trim()
        .to_owned();
    git(&top, ["update-ref", "--no-deref", hidden_ref, &commit_sha]).await?;
    Ok(GitSnapshot {
        repo_root: ws_root.to_path_buf(),
        commit_sha,
        hidden_ref: hidden_ref.to_owned(),
        diff_asset,
        folder_heads: None,
    })
}

#[cfg(test)]
mod tests {
    /// The note names the files it threw away: one, several, and past five "and N more".
    #[test]
    fn the_note_names_the_files_not_kept() {
        let files = |n: usize| (1..=n).map(|i| format!("f{i}.txt")).collect::<Vec<_>>();
        assert_eq!(not_kept_note(&[]), None);
        let one = not_kept_note(&files(1));
        assert_eq!(
            one.as_deref(),
            Some(
                "It wrote 1 file that was not kept, because this node doesn't change the project: f1.txt"
            )
        );
        let seven = not_kept_note(&files(7)).unwrap_or_default();
        assert!(
            seven.starts_with("It wrote 7 files that were not kept")
                && seven.ends_with(": f1.txt, f2.txt, f3.txt, f4.txt, f5.txt and 2 more"),
            "{seven}"
        );
        assert!(is_not_kept_note(&seven));
        assert!(!is_not_kept_note("It wrote a poem"));
    }

    use std::{ffi::OsString, num::NonZeroU32};

    use flow_contracts::{RunKeyScope, SessionId, TurnId};

    use tokio::sync::Mutex;

    use super::*;

    #[test]
    fn a_code_node_gets_its_run_key_from_the_daemon_and_none_outside_a_session()
    -> Result<(), Box<dyn std::error::Error>> {
        // Shown under a daemon that has a run key of its own: without one, rerun in a child
        // test process that has `outer` (the environment of the other tests is left alone).
        if std::env::var_os(RUN_KEY_ENV_VAR).is_none() {
            let name = "code_executor::tests::\
                        a_code_node_gets_its_run_key_from_the_daemon_and_none_outside_a_session";
            let out = std::process::Command::new(std::env::current_exe()?)
                .args([name, "--exact", "--test-threads=1"])
                .env(RUN_KEY_ENV_VAR, "outer")
                .stdin(Stdio::null())
                .output()?;
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return Ok(());
        }
        let scope = RunKeyScope {
            session_id: SessionId::new("ses_1"),
            round: 1,
            turn_id: TurnId::new("trn_1"),
            card_id: None,
            revision: NonZeroU32::MIN,
        };
        let key = scope.node_key(&NodeId::from("check"), 1);
        // Listing the name hands nothing: only the daemon sets it.
        let listed = [RUN_KEY_ENV_VAR.to_owned()];
        let line = code_command_line(
            CodeRunner::Shell,
            &std::env::temp_dir().join("s.sh"),
            &[],
            CodeHostOs::current(),
        )?;
        let start = ProgramStart {
            uv_bin: Path::new("uv"),
            line: &line,
            runner: CodeRunner::Shell,
        };
        let run_key_of = |key: Option<&RunKey>| -> Option<OsString> {
            let cmd = build_cmd(&start, Path::new("."), &listed, key, &[]);
            let mut envs = cmd.as_std().get_envs();
            let found = envs.find(|(name, _)| *name == OsStr::new(RUN_KEY_ENV_VAR));
            found.and_then(|(_, value)| value.map(OsStr::to_owned))
        };
        assert_eq!(run_key_of(Some(&key)), Some(key.to_string().into()));
        assert_eq!(run_key_of(None), None);
        Ok(())
    }

    /// The command of each runner (§8 of the Code node contract), read from the built command:
    /// the launcher, its words, the file, then the fixed words; inputs only in the environment
    /// and Python unbuffered.
    #[test]
    fn each_runner_starts_the_file_with_its_own_launcher_and_the_fixed_words_after_it()
    -> Result<(), String> {
        let file = std::env::temp_dir().join("count.py");
        let shown = file.to_string_lossy().into_owned();
        let args = vec!["--fast".to_owned()];
        let inputs = [("PROMETHEON_IN_N".to_owned(), "10".to_owned())];
        let unix = CodeHostOs::current() == CodeHostOs::Unix;
        let (python, shell) = if unix {
            ("python3", "sh")
        } else {
            ("python", "cmd")
        };
        let shell_words = if unix { vec![] } else { vec!["/C"] };
        for (runner, program, words) in [
            (
                CodeRunner::Uv,
                "uv",
                vec!["run", "--no-project", "--script"],
            ),
            (CodeRunner::Node, "node", vec![]),
            (CodeRunner::Python, python, vec![]),
            (CodeRunner::Shell, shell, shell_words),
            (CodeRunner::Direct, shown.as_str(), vec![]),
        ] {
            let line = code_command_line(runner, &file, &args, CodeHostOs::current())?;
            let start = ProgramStart {
                uv_bin: Path::new("uv"),
                line: &line,
                runner,
            };
            let cmd = build_cmd(&start, Path::new("."), &[], None, &inputs);
            let std = cmd.as_std();
            let got: Vec<String> = (std.get_args())
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let mut want: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            if runner == CodeRunner::Shell && !unix {
                // One raw argument for `cmd /S /C`, each word quoted.
                want = vec!["/S".to_owned(), "/C".to_owned()];
                want.push(format!("\"\"{shown}\" \"--fast\"\""));
            } else {
                if runner != CodeRunner::Direct {
                    want.push(shown.clone());
                }
                want.push("--fast".to_owned());
            }
            assert_eq!(
                (std.get_program().to_string_lossy().into_owned(), got),
                (program.to_owned(), want),
                "{runner:?}"
            );
            let envs: BTreeMap<String, Option<String>> = (std.get_envs())
                .map(|(k, v)| {
                    let v = v.map(|v| v.to_string_lossy().into_owned());
                    (k.to_string_lossy().into_owned(), v)
                })
                .collect();
            assert_eq!(envs.get("PROMETHEON_IN_N"), Some(&Some("10".to_owned())));
            let unbuffered = matches!(runner, CodeRunner::Python | CodeRunner::Uv);
            assert_eq!(
                envs.contains_key("PYTHONUNBUFFERED"),
                unbuffered,
                "{runner:?}"
            );
        }
        Ok(())
    }

    /// A Data answer with a long number after a key variable's name still passes its check.
    #[test]
    fn a_data_answer_with_a_number_after_a_key_name_stays_json() -> Result<(), String> {
        let name = "DEPLOY_TOKEN";
        let raw = format!("{{\"{name}\": {}, \"count\": 3}}\n", "1234567890".repeat(2));
        let fields = [DataFieldDef {
            name: "count".to_owned(),
            field_type: flow_contracts::projects_agents::DataFieldType::Number,
            required: true,
            description: None,
        }];
        let parsed = parse_and_check_code_output(&raw, OutputKind::Data, Some(&fields))?;
        assert_eq!(parsed.json[name], flow_engine::SECRET_REMOVED_MARK);
        Ok(())
    }

    #[derive(Default)]
    struct VecSink(Mutex<Vec<RunEvent>>);

    #[async_trait]
    impl RunEventSink for VecSink {
        async fn emit(&self, event: RunEvent) {
            self.0.lock().await.push(event);
        }
    }

    #[tokio::test]
    async fn drain_stream_masks_stderr_key_split_across_two_writes()
    -> Result<(), Box<dyn std::error::Error>> {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../../../definitions/secret-patterns.json"))?;
        let prefix = doc["key_shapes"][0]["prefix"]
            .as_str()
            .ok_or("missing prefix")?;
        let min_len = usize::try_from(doc["key_shapes"][0]["min_length"].as_u64().ok_or("min")?)?;
        let body = format!("7{}", "m9n8p7q6".repeat(min_len.div_ceil(8) + 1));
        let key = format!("{prefix}{body}");
        let (first_half, second_half) = key.split_at(prefix.len() + 7);

        let (mut writer, reader) = tokio::io::duplex(256);
        let sink = Arc::new(VecSink::default());
        let live = Some(Live {
            run_id: RunId::from("run_1"),
            node_id: NodeId::from("code_1"),
            sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
        });
        let task = tokio::spawn(drain_stream(
            reader,
            live,
            tokio_util::sync::CancellationToken::new(),
        ));

        writer
            .write_all(format!("err: {first_half}").as_bytes())
            .await?;
        tokio::time::sleep(Duration::from_millis(25)).await;
        writer
            .write_all(format!("{second_half} tail {prefix}").as_bytes())
            .await?;
        drop(writer);

        let sealed = String::from_utf8(task.await?)?;
        assert_eq!(
            sealed,
            format!("err: {} tail {prefix}", flow_engine::SECRET_REMOVED_MARK)
        );
        assert!(flow_engine::collect_secret_pattern_hits(&sealed).is_empty());

        let events = sink.0.lock().await.clone();
        let mut joined = String::new();
        for ev in &events {
            if let RunEvent::NodeLogChunk { text, .. } = ev {
                assert!(!text.is_empty());
                assert!(!text.contains(&body[..8]));
                assert!(flow_engine::collect_secret_pattern_hits(text).is_empty());
                joined.push_str(text);
            }
        }
        assert_eq!(joined, sealed);
        Ok(())
    }

    #[test]
    fn utf8_chunk_decoder_reassembles_split_multibyte_chars_and_marks_invalid_bytes() {
        let mut decoder = Utf8ChunkDecoder::default();
        let sample = "héllo ─ 世界 🚀";
        let mut out = String::new();
        for &byte in sample.as_bytes() {
            out.push_str(&decoder.push(&[byte]));
        }
        out.push_str(&decoder.finish());
        assert_eq!(out, sample);

        // Invalid byte emits U+FFFD without corrupting valid trailing multi-byte sequence.
        let mut mixed = String::new();
        mixed.push_str(&decoder.push(&[0xFF, 0xF0, 0x9F]));
        mixed.push_str(&decoder.push(&[0x9A, 0x80]));
        mixed.push_str(&decoder.finish());
        assert_eq!(mixed, "\u{FFFD}🚀");

        // Incomplete sequence at EOF flushes U+FFFD on finish.
        assert_eq!(decoder.push(&[0xE2, 0x82]), "");
        assert_eq!(decoder.finish(), "\u{FFFD}");

        // Large all-invalid binary chunk decodes linearly without leftover state.
        let binary = vec![0xFF_u8; 4096];
        let decoded = decoder.push(&binary);
        assert_eq!(decoded.chars().count(), 4096);
        assert!(decoded.chars().all(|c| c == '\u{FFFD}'));
        assert!(decoder.pending.is_empty());
    }

    #[tokio::test]
    async fn drain_stream_preserves_multibyte_utf8_split_across_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut writer, reader) = tokio::io::duplex(16);
        let sink = Arc::new(VecSink::default());
        let live = Some(Live {
            run_id: RunId::from("run_utf8"),
            node_id: NodeId::from("code_utf8"),
            sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
        });
        let task = tokio::spawn(drain_stream(
            reader,
            live,
            tokio_util::sync::CancellationToken::new(),
        ));
        let text = "héllo ─ 世界 🚀\n";
        for &byte in text.as_bytes() {
            writer.write_all(&[byte]).await?;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        drop(writer);
        let sealed = String::from_utf8(task.await?)?;
        assert_eq!(sealed, text);

        let mut streamed = String::new();
        for ev in sink.0.lock().await.iter() {
            if let RunEvent::NodeLogChunk { text, .. } = ev {
                streamed.push_str(text);
            }
        }
        assert_eq!(streamed, text);
        Ok(())
    }

    #[tokio::test]
    async fn git_env_with_timeout_kills_stalled_git_invocation()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let err = git_env_with_timeout(
            tmp.path(),
            ["-c", "alias.hang=!sleep 30", "hang"],
            &[],
            Duration::from_millis(120),
        )
        .await
        .err()
        .ok_or("expected git timeout error")?;
        assert!(
            err.to_string().contains("timed out"),
            "unexpected error: {err}"
        );
        Ok(())
    }
}
