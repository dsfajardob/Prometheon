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
    AssetHandle, AssetKind, AssetStore, CodeLanguage, CodeNodeStdinPayload, ContractError,
    ContractResult, FlowValue, GitSnapshot, LogStream, NodeExecutionRequest, NodeExecutionResult,
    NodeExecutor, NodeId, NodeKind, OutputKind, PortId, QuotaStatus, RUN_KEY_ENV_VAR, RunEvent,
    RunEventSink, RunId, RunKey, TokenUsage, WorktreeDriver, WorktreeMergeOutcome, now_utc_ms,
    ports,
};
use flow_contracts::{
    EnvCatalogFile, EnvScope, HarnessRegistry, OutputContract, PluginRunKind, RunTicket,
    ToolEndpoint, ToolGrantSet, projects_agents::DataFieldDef, session_runtime::InvocationKind,
};
use flow_engine::{
    code_output::{ParsedCodeOutput, parse_code_output},
    custom_program::is_valid_env_var_name,
    executors::{LeaseTrackingWorktreeDriver, RunFolder, acquire_folders, checkpoint_folders},
    output_checks::data_field_findings,
};
use flow_git_cas::IdentityEnv;
use flow_harnesses::{
    DEFAULT_GRACE_PERIOD_MS, ProcessTreeGuard, configure_process_group, terminate_process_tree,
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

/// Parses a code node's `stdout` for `output_kind` and, when `output_kind` is [`OutputKind::Data`]
/// with declared `data_fields`, checks the output against [`data_field_findings`].
pub(crate) fn parse_and_check_code_output(
    stdout: &str,
    output_kind: OutputKind,
    data_fields: Option<&[DataFieldDef]>,
) -> Result<ParsedCodeOutput, String> {
    let parsed =
        parse_code_output(stdout, output_kind).map_err(|e| format!("invalid stdout: {e}"))?;
    if output_kind == OutputKind::Data
        && let Some(fields) = data_fields.filter(|f| !f.is_empty())
    {
        let raw = serde_json::from_str::<serde_json::Value>(stdout.trim())
            .unwrap_or_else(|_| parsed.json.clone());
        let findings = data_field_findings(fields, &raw);
        if !findings.is_empty() {
            let joined = findings
                .iter()
                .map(|f| f.message.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            return Err(format!("invalid output: {joined}"));
        }
    }
    Ok(parsed)
}

/// A code node's stdout masked before it is read: a JSON answer stays JSON (a number after a
/// key name becomes the string mark), anything else is masked as text.
fn masked_stdout(raw: &str) -> std::borrow::Cow<'_, str> {
    flow_engine::mask_json_text(raw)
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
            program: _,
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
        if let Some(bad) = env_names.iter().find(|n| !is_valid_env_var_name(n)) {
            return Err(ContractError::InvalidInput(format!(
                "invalid env var '{bad}'"
            )));
        }
        if req.cancel.is_cancelled() {
            return Err(ContractError::Cancelled);
        }
        // Still only what it got before (the runtime basics and what it declares), now through
        // the run environment filter: the project's rules apply, and no billing rule (no CLI).
        let inherits: Vec<String> = (RUNTIME_ENV.iter().map(|n| (*n).to_owned()))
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
        let root = &req.workspace.workspace_root;
        let passed = (workspace_process_env(catalog, registry, root, &node).await)
            .map_err(ContractError::Other)?
            .passed;

        let nid = &req.node.id;
        let scratch = req
            .workspace
            .run_scratch_dir(&req.run_id, nid)
            .ok_or_else(|| ContractError::InvalidInput("invalid run_id or node_id".into()))?;
        tokio::fs::create_dir_all(&scratch).await?;

        let (workdir, wt_path, base_snap) = self.acquire_workdir(&req).await?;
        if let (true, Some((_, rest))) = (self.workspace_is_git, req.workspace_inputs.split_first())
        {
            for (other, snap) in rest {
                if self.worktree_driver.merge_snapshot(&workdir, snap).await?
                    == WorktreeMergeOutcome::Conflict
                {
                    return Ok(self
                        .fail(
                            &req,
                            wt_path,
                            None,
                            false,
                            format!("merge conflict from '{other}'"),
                        )
                        .await);
                }
            }
        }

        // A node that writes code works on each other folder in its own worktree of it.
        let handed: Vec<_> = std::iter::once((NodeId::from("workspace"), base_snap.clone()))
            .chain(req.workspace_inputs.iter().skip(1).cloned())
            .collect();
        let folders = if writes_code {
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

        let ng_snap = (!self.workspace_is_git && !writes_code)
            .then(|| scratch.join(format!("snap_{}", req.iteration)));
        if let Some(ref snap) = ng_snap {
            let (src, dst) = (workdir.clone(), snap.clone());
            tokio::task::spawn_blocking(move || snapshot_nongit(&src, &dst))
                .await
                .map_err(|e| ContractError::Other(e.to_string()))??;
        }

        let ext = match language {
            CodeLanguage::Python => "py",
            CodeLanguage::Shell if cfg!(windows) => "cmd",
            CodeLanguage::Shell => "sh",
        };
        let script_path = scratch.join(format!("code_iter_{}.{ext}", req.iteration));
        tokio::fs::write(&script_path, script).await?;
        let prompt = if let Some(FlowValue::Text(t)) =
            req.inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT))
        {
            Some(t.clone())
        } else {
            None
        };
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
            named: None,
        })
        .map_err(|e| ContractError::InvalidInput(format!("stdin JSON: {e}")))?;
        stdin.push(b'\n');

        let timeout = Duration::from_secs(u64::from(timeout_secs));
        let key = req.run_key.as_ref();
        let mut cmd = build_cmd(&self.uv_bin, language, &script_path, &workdir, &passed, key);
        let ticket = self.wire_plugin_tools(&req, &workdir, &mut cmd, timeout);
        let child_res = self.spawn_and_wait(&req, cmd, stdin, timeout).await;
        drop(ticket);
        if !writes_code {
            match (wt_path.as_deref(), ng_snap.as_ref()) {
                (Some(wt), _) => discard_git(wt).await?,
                (None, Some(snap)) => {
                    let (dst, src) = (workdir.clone(), snap.clone());
                    tokio::task::spawn_blocking(move || restore_nongit(&dst, &src))
                        .await
                        .map_err(|e| ContractError::Other(e.to_string()))??;
                }
                (None, None) => {}
            }
        }

        let (code, timed_out, cancelled, wait_err, raw_stdout, stderr) = child_res?;
        let stdout = masked_stdout(&raw_stdout);
        let log_asset = seal_stderr(
            self.asset_store.as_ref(),
            self.event_sink.as_ref(),
            &req.run_id,
            nid,
            &stderr,
        )
        .await;
        if cancelled {
            return Err(ContractError::Cancelled);
        }

        let parsed = if let Some(err) = wait_err {
            Err(err.to_string())
        } else if timed_out {
            Err(format!("code node '{nid}' timed out after {timeout_secs}s"))
        } else if code != Some(0) {
            Err(format!(
                "code node '{nid}' exited with status {}",
                code.unwrap_or(-1)
            ))
        } else {
            parse_and_check_code_output(&stdout, output_kind, data_fields.as_deref())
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
                writes_code,
                output_kind,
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

    async fn spawn_and_wait(
        &self,
        req: &NodeExecutionRequest,
        mut cmd: Command,
        stdin_bytes: Vec<u8>,
        timeout: Duration,
    ) -> ContractResult<(
        Option<i32>,
        bool,
        bool,
        Option<std::io::Error>,
        String,
        Vec<u8>,
    )> {
        let mut child = cmd
            .spawn()
            .map_err(|e| ContractError::Harness(format!("spawn: {e}")))?;
        let mut guard = ProcessTreeGuard::attach(&child)
            .map_err(|e| ContractError::Harness(format!("guard: {e}")))?;
        let stdin_task = child.stdin.take().map(|mut p| {
            AbortOnDrop::new(tokio::spawn(async move {
                let _ = p.write_all(&stdin_bytes).await;
                let _ = p.shutdown().await;
            }))
        });
        let out_t = child
            .stdout
            .take()
            .map(|r| AbortOnDrop::new(tokio::spawn(drain_stream(r, None))));
        let live = (
            req.run_id.clone(),
            req.node.id.clone(),
            Arc::clone(&self.event_sink),
        );
        let err_t = child
            .stderr
            .take()
            .map(|r| AbortOnDrop::new(tokio::spawn(drain_stream(r, Some(live)))));

        let (code, timed_out, cancelled, wait_err) = tokio::select! {
            biased;
            () = req.cancel.cancelled() => (None, false, true, None),
            res = tokio::time::timeout(timeout, child.wait()) => match res {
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
        if timed_out || cancelled || wait_err.is_some() {
            terminate_process_tree(&mut child, &mut guard, self.grace_period_ms).await;
        }
        let ((out_b, _oc), (err_b, _ec)) = tokio::join!(drain_reader(out_t), drain_reader(err_t));
        if !timed_out && !cancelled && wait_err.is_none() {
            terminate_process_tree(&mut child, &mut guard, self.grace_period_ms).await;
        }
        Ok((
            code,
            timed_out,
            cancelled,
            wait_err,
            String::from_utf8_lossy(&out_b).into_owned(),
            err_b,
        ))
    }

    async fn finalize_workspace(
        &self,
        req: &NodeExecutionRequest,
        wt: Option<&Path>,
        mut base: GitSnapshot,
        writes_code: bool,
        output_kind: OutputKind,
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
        if base.commit_sha.trim().is_empty() {
            String::from_utf8_lossy(&git(wt, ["rev-parse", "HEAD"]).await?)
                .trim()
                .clone_into(&mut base.commit_sha);
        }
        Ok((base, None))
    }
}

/// The node's command, with only the variables named in `inherited` of the daemon's environment
/// and the run key the daemon gives it.
fn build_cmd(
    uv_bin: &Path,
    lang: CodeLanguage,
    script_path: &Path,
    workdir: &Path,
    inherited: &[String],
    run_key: Option<&RunKey>,
) -> Command {
    let mut cmd = match lang {
        CodeLanguage::Python => {
            let mut c = Command::new(uv_bin);
            c.args(["run", "--no-project", "--script"]).arg(script_path);
            c
        }
        CodeLanguage::Shell => {
            #[cfg(unix)]
            let mut c = Command::new("sh");
            #[cfg(windows)]
            let mut c = {
                let mut w = Command::new("cmd");
                w.arg("/C");
                w
            };
            c.arg(script_path);
            c
        }
    };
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
    // Set by the daemon after its runtime variables, so no listed name stands in for it.
    if let Some(key) = run_key {
        cmd.env(RUN_KEY_ENV_VAR, key.to_string());
    }
    configure_process_group(&mut cmd);
    cmd
}

async fn emit_stderr_chunk(
    out: &mut Vec<u8>,
    chunk: &[u8],
    decoder: &mut Utf8ChunkDecoder,
    live: Option<&(RunId, NodeId, Arc<dyn RunEventSink>)>,
) {
    if let Some(k) = chunk.get(..chunk.len().min(MAX_STREAM.saturating_sub(out.len()))) {
        out.extend_from_slice(k);
    }
    if let Some((run_id, node_id, sink)) = live {
        let text = decoder.push(chunk);
        if !text.is_empty() {
            sink.emit(RunEvent::NodeLogChunk {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                stream: LogStream::Stderr,
                text,
                timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
            })
            .await;
        }
    }
}

async fn drain_stream<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    live: Option<(RunId, NodeId, Arc<dyn RunEventSink>)>,
) -> Vec<u8> {
    let (mut out, mut buf) = (Vec::new(), [0_u8; 4096]);
    let mut mask = live.is_some().then(flow_engine::MaskedStream::default);
    let mut decoder = Utf8ChunkDecoder::default();
    while let Ok(n) = reader.read(&mut buf).await {
        let Some(slice) = buf.get(..n).filter(|s| !s.is_empty()) else {
            break;
        };
        if let Some(m) = &mut mask {
            let chunk = m.push(slice);
            if !chunk.is_empty() {
                emit_stderr_chunk(&mut out, &chunk, &mut decoder, live.as_ref()).await;
            }
        } else if let Some(k) = slice.get(..slice.len().min(MAX_STREAM.saturating_sub(out.len()))) {
            out.extend_from_slice(k);
        }
    }
    if let Some(mut m) = mask {
        let tail = m.finish();
        if !tail.is_empty() {
            emit_stderr_chunk(&mut out, &tail, &mut decoder, live.as_ref()).await;
        }
    }
    let tail_text = decoder.finish();
    if !tail_text.is_empty()
        && let Some((run_id, node_id, sink)) = live.as_ref()
    {
        sink.emit(RunEvent::NodeLogChunk {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            stream: LogStream::Stderr,
            text: tail_text,
            timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
        })
        .await;
    }
    out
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

async fn drain_reader(task: Option<AbortOnDrop<Vec<u8>>>) -> (Vec<u8>, bool) {
    let Some(mut task) = task else {
        return (Vec::new(), false);
    };
    let Some(handle) = task.0.as_mut() else {
        return (Vec::new(), false);
    };
    if let Ok(res) = tokio::time::timeout(DRAIN_TIMEOUT, handle).await {
        task.0 = None;
        (res.unwrap_or_default(), false)
    } else {
        if let Some(handle) = task.take() {
            handle.abort();
            let _ = handle.await;
        }
        (Vec::new(), true)
    }
}

async fn seal_stderr(
    assets: &dyn AssetStore,
    sink: &dyn RunEventSink,
    run_id: &RunId,
    node_id: &NodeId,
    stderr: &[u8],
) -> Option<AssetHandle> {
    let handle = assets
        .put_bytes(
            stderr,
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

fn snapshot_nongit(ws_root: &Path, snap_dir: &Path) -> ContractResult<()> {
    if snap_dir.exists() {
        std::fs::remove_dir_all(snap_dir)?;
    }
    copy_tree_sync(ws_root, snap_dir, true)
}

fn restore_nongit(ws_root: &Path, snap_dir: &Path) -> ContractResult<()> {
    for entry in std::fs::read_dir(ws_root)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == OsStr::new(".prometheon") || name == OsStr::new(".git") {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    copy_tree_sync(snap_dir, ws_root, false)?;
    let _ = std::fs::remove_dir_all(snap_dir);
    Ok(())
}

fn copy_tree_sync(src: &Path, dst: &Path, skip_meta: bool) -> ContractResult<()> {
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        std::fs::create_dir_all(dst.join(&rel))?;
        for entry in std::fs::read_dir(src.join(&rel))? {
            let entry = entry?;
            let name = entry.file_name();
            if skip_meta
                && rel.as_os_str().is_empty()
                && (name == OsStr::new(".prometheon") || name == OsStr::new(".git"))
            {
                continue;
            }
            let rel_child = rel.join(&name);
            let ft = entry.file_type()?;
            if ft.is_dir() {
                stack.push(rel_child);
            } else if ft.is_file() {
                std::fs::copy(entry.path(), dst.join(&rel_child))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
        let run_key_of = |key: Option<&RunKey>| -> Option<OsString> {
            let (bin, script) = (Path::new("uv"), Path::new("s.sh"));
            let cmd = build_cmd(
                bin,
                CodeLanguage::Shell,
                script,
                Path::new("."),
                &listed,
                key,
            );
            let mut envs = cmd.as_std().get_envs();
            let found = envs.find(|(name, _)| *name == OsStr::new(RUN_KEY_ENV_VAR));
            found.and_then(|(_, value)| value.map(OsStr::to_owned))
        };
        assert_eq!(run_key_of(Some(&key)), Some(key.to_string().into()));
        assert_eq!(run_key_of(None), None);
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
        let parsed =
            parse_and_check_code_output(&masked_stdout(&raw), OutputKind::Data, Some(&fields))?;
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
        let live = Some((
            RunId::from("run_1"),
            NodeId::from("code_1"),
            Arc::clone(&sink) as Arc<dyn RunEventSink>,
        ));
        let task = tokio::spawn(drain_stream(reader, live));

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
        let live = Some((
            RunId::from("run_utf8"),
            NodeId::from("code_utf8"),
            Arc::clone(&sink) as Arc<dyn RunEventSink>,
        ));
        let task = tokio::spawn(drain_stream(reader, live));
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
