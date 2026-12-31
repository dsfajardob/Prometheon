use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, ContractError, ContractResult, EnvChanges, FlowValue,
    GitSnapshot, HarnessAdapter, HarnessCommandLine, HarnessRequest, LogStream,
    NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeId, NodeKind, PortId, QuotaStatus,
    RawLogChunk, RunEvent, RunEventSink, RunId, ScratchFile, TokenUsage, WorktreeDriver,
    WorktreeMergeOutcome, ports, traits::NodeExecutionFailure,
};
use tokio::sync::mpsc;

use super::{LeaseTrackingWorktreeDriver, RunFolder, acquire_folders, checkpoint_folders};
use crate::{
    project_rules::{node_prompt_variables, render_agent_main_prompt, render_node_prompt},
    replay_keys::{hand_long_prompt_as_file, hand_long_texts_as_files, input_folder, inputs_dir},
};

/// Stateful streaming UTF-8 decoder holding 1–3 incomplete trailing code-point bytes across
/// chunk boundaries so split multi-byte characters round-trip losslessly, flushing `\u{FFFD}`
/// only on truly invalid bytes or truncated trailing bytes at EOF.
#[derive(Default)]
struct Utf8ChunkDecoder {
    pending: [u8; 3],
    pending_len: usize,
}

impl Utf8ChunkDecoder {
    fn push(&mut self, input: &[u8]) -> String {
        if input.is_empty() {
            return String::new();
        }
        let combined;
        let mut slice = if self.pending_len > 0 {
            let mut buf = Vec::with_capacity(self.pending_len + input.len());
            buf.extend_from_slice(&self.pending[..self.pending_len]);
            buf.extend_from_slice(input);
            self.pending_len = 0;
            combined = buf;
            combined.as_slice()
        } else {
            input
        };

        let mut out = String::with_capacity(slice.len());
        loop {
            match std::str::from_utf8(slice) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0
                        && let Some(prefix) = slice.get(..valid_len)
                        && let Ok(valid) = std::str::from_utf8(prefix)
                    {
                        out.push_str(valid);
                    }
                    let rest = slice.get(valid_len..).unwrap_or_default();
                    if let Some(invalid_len) = err.error_len() {
                        out.push('\u{FFFD}');
                        slice = rest.get(invalid_len..).unwrap_or_default();
                        if slice.is_empty() {
                            break;
                        }
                    } else {
                        let hold = rest.len().min(self.pending.len());
                        if let (Some(dst), Some(src)) =
                            (self.pending.get_mut(..hold), rest.get(..hold))
                        {
                            dst.copy_from_slice(src);
                            self.pending_len = hold;
                        }
                        break;
                    }
                }
            }
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.pending_len > 0 {
            self.pending_len = 0;
            "\u{FFFD}".to_owned()
        } else {
            String::new()
        }
    }
}

const fn log_stream_slot(stream: LogStream) -> usize {
    match stream {
        LogStream::Stdout => 0,
        LogStream::Stderr => 1,
        LogStream::System => 2,
    }
}

const fn log_stream_from_slot(slot: usize) -> LogStream {
    match slot {
        0 => LogStream::Stdout,
        1 => LogStream::Stderr,
        _ => LogStream::System,
    }
}

async fn forward_log_chunks(
    mut log_rx: mpsc::Receiver<RawLogChunk>,
    log_sink: Arc<dyn RunEventSink>,
    log_run_id: RunId,
) {
    let mut decoders: BTreeMap<NodeId, [(Utf8ChunkDecoder, u64); 3]> = BTreeMap::new();
    while let Some(chunk) = log_rx.recv().await {
        let slot = log_stream_slot(chunk.stream);
        let text = {
            let entry = decoders.entry(chunk.node_id.clone()).or_default();
            entry[slot].1 = chunk.timestamp_unix_ms;
            entry[slot].0.push(&chunk.bytes)
        };
        if !text.is_empty() {
            log_sink
                .emit(RunEvent::NodeLogChunk {
                    run_id: log_run_id.clone(),
                    node_id: chunk.node_id,
                    stream: chunk.stream,
                    text,
                    timestamp_unix_ms: chunk.timestamp_unix_ms,
                })
                .await;
        }
    }
    for (node_id, mut slots) in decoders {
        for (slot_idx, (decoder, last_ts)) in slots.iter_mut().enumerate() {
            let tail = decoder.finish();
            if !tail.is_empty() {
                log_sink
                    .emit(RunEvent::NodeLogChunk {
                        run_id: log_run_id.clone(),
                        node_id: node_id.clone(),
                        stream: log_stream_from_slot(slot_idx),
                        text: tail,
                        timestamp_unix_ms: *last_ts,
                    })
                    .await;
            }
        }
    }
}

#[derive(Default)]
struct FailureState {
    worktree_path: Option<PathBuf>,
    log_asset: Option<AssetHandle>,
    token_usage: TokenUsage,
    quota_status: QuotaStatus,
    rolled_back_to_ref: Option<String>,
    rollback: bool,
}

struct HarnessSpec<'a> {
    cli_bin: &'a str,
    args_template: &'a [String],
    prompt_template: &'a str,
    output_globs: &'a [String],
    harness_id: Option<&'a flow_contracts::HarnessId>,
    env: Option<&'a EnvChanges>,
    scratch_files: Option<&'a [ScratchFile]>,
    stdin: Option<&'a str>,
    static_vars: Option<&'a BTreeMap<String, String>>,
}

impl<'a> HarnessSpec<'a> {
    fn from_node(node: &'a flow_contracts::FlowNode) -> ContractResult<Self> {
        match &node.kind {
            NodeKind::Harness {
                cli_bin,
                args_template,
                prompt_template,
                output_globs,
                agent_id: _,
                harness_id,
                env,
                scratch_files,
                stdin,
                static_vars,
            } => Ok(Self {
                cli_bin: cli_bin.as_str(),
                args_template: args_template.as_slice(),
                prompt_template: prompt_template.as_str(),
                output_globs: output_globs.as_slice(),
                harness_id: harness_id.as_ref(),
                env: env.as_ref(),
                scratch_files: scratch_files.as_deref(),
                stdin: stdin.as_deref(),
                static_vars: static_vars.as_ref(),
            }),
            NodeKind::Agent { .. } => Err(ContractError::Other(format!(
                "internal error: unbound Agent node '{}' reached AgentExecutor (binding was skipped)",
                node.id
            ))),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => Err(ContractError::InvalidInput(format!(
                "AgentExecutor cannot execute non-Harness node '{}'",
                node.id
            ))),
        }
    }
}

struct CommandBuildContext<'a> {
    run_id: &'a RunId,
    node_id: &'a NodeId,
    iteration: u32,
    workdir: &'a Path,
    inputs: &'a BTreeMap<PortId, FlowValue>,
    materialized_inputs: Option<(&'a Path, &'a [PathBuf])>,
}

struct CommandTemplate<'a> {
    cli_bin: &'a str,
    args_template: &'a [String],
    prompt_template: &'a str,
    env: Option<&'a EnvChanges>,
    scratch_files: Option<&'a [ScratchFile]>,
    stdin: Option<&'a str>,
    static_vars: Option<&'a BTreeMap<String, String>>,
}

impl<'a> From<&HarnessSpec<'a>> for CommandTemplate<'a> {
    fn from(spec: &HarnessSpec<'a>) -> Self {
        Self {
            cli_bin: spec.cli_bin,
            args_template: spec.args_template,
            prompt_template: spec.prompt_template,
            env: spec.env,
            scratch_files: spec.scratch_files,
            stdin: spec.stdin,
            static_vars: spec.static_vars,
        }
    }
}

enum WorkspaceAcquireOutcome {
    Ready {
        base_dir: PathBuf,
        worktree_path: Option<PathBuf>,
    },
    Failed {
        worktree_path: Option<PathBuf>,
        failure: NodeExecutionFailure,
    },
}

/// [`NodeExecutor`] for CLI harness-backed `Agent` (`NodeKind::Harness`) nodes.
pub struct AgentExecutor {
    worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
    asset_store: Arc<dyn AssetStore>,
    harness_adapter: Arc<dyn HarnessAdapter>,
    event_sink: Arc<dyn RunEventSink>,
    workspace_is_git: bool,
    workspace_git_head: Option<String>,
    node_output_subdirs: BTreeMap<NodeId, String>,
    folders: Vec<RunFolder>,
}

impl AgentExecutor {
    #[must_use]
    pub fn new(
        worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
        asset_store: Arc<dyn AssetStore>,
        harness_adapter: Arc<dyn HarnessAdapter>,
        event_sink: Arc<dyn RunEventSink>,
    ) -> Self {
        Self {
            worktree_driver,
            asset_store,
            harness_adapter,
            event_sink,
            workspace_is_git: true,
            workspace_git_head: None,
            node_output_subdirs: BTreeMap::new(),
            folders: Vec::new(),
        }
    }

    /// The run's other writable Git folders, each worked on in a worktree of its own.
    #[must_use]
    pub fn with_folders(mut self, folders: Vec<RunFolder>) -> Self {
        self.folders = folders;
        self
    }

    #[must_use]
    pub fn with_workspace_config(
        mut self,
        workspace_is_git: bool,
        workspace_git_head: Option<String>,
        node_output_subdirs: BTreeMap<NodeId, String>,
    ) -> Self {
        self.workspace_is_git = workspace_is_git;
        self.workspace_git_head = workspace_git_head;
        self.node_output_subdirs = node_output_subdirs;
        self
    }

    async fn failed_result(
        &self,
        req: &NodeExecutionRequest,
        state: FailureState,
        failure: NodeExecutionFailure,
    ) -> NodeExecutionResult {
        let rolled_back_to_ref = if state.rollback {
            match (
                state.worktree_path.as_deref(),
                req.prev_clean_snapshot.as_ref(),
            ) {
                (Some(wt_path), Some(prev_snap)) => match self
                    .worktree_driver
                    .rollback(wt_path, &prev_snap.hidden_ref)
                    .await
                {
                    Ok(()) => Some(prev_snap.hidden_ref.clone()),
                    Err(err) => {
                        tracing::warn!(
                            run_id = %req.run_id,
                            node_id = %req.node.id,
                            hidden_ref = %prev_snap.hidden_ref,
                            error = %err,
                            "failed to rollback worktree after execution error"
                        );
                        None
                    }
                },
                (None, _) | (_, None) => None,
            }
        } else {
            state.rolled_back_to_ref
        };

        NodeExecutionResult {
            token_usage: state.token_usage,
            quota_status: state.quota_status,
            log_asset: state.log_asset,
            worktree_path: state.worktree_path,
            rolled_back_to_ref,
            failure: Some(failure),
            ..NodeExecutionResult::default()
        }
    }

    async fn acquire_workspace(
        &self,
        req: &NodeExecutionRequest,
        ws_inputs: &[(NodeId, GitSnapshot)],
    ) -> ContractResult<WorkspaceAcquireOutcome> {
        if !self.workspace_is_git {
            return Ok(WorkspaceAcquireOutcome::Ready {
                base_dir: req.workspace.workspace_root.clone(),
                worktree_path: None,
            });
        }

        let default_snap;
        let (first_source, base_snap, further_inputs) =
            if let Some(((src, snap), rest)) = ws_inputs.split_first() {
                (Some(src), snap, rest)
            } else {
                default_snap = GitSnapshot {
                    repo_root: req.workspace.workspace_root.clone(),
                    commit_sha: self.workspace_git_head.clone().unwrap_or_default(),
                    hidden_ref: String::new(),
                    diff_asset: None,
                    folder_heads: None,
                };
                (None, &default_snap, &[][..])
            };
        let dest = req
            .workspace
            .run_worktree(&req.run_id, &req.node.id)
            .ok_or_else(|| {
                ContractError::InvalidInput(format!(
                    "invalid run_id '{}' or node_id '{}' for workspace worktree path",
                    req.run_id, req.node.id
                ))
            })?;
        let reuse_existing = req.iteration > 1
            && further_inputs.is_empty()
            && self
                .worktree_driver
                .can_reuse_worktree(&req.run_id, &req.node.id, &base_snap.commit_sha)
                .await;
        let path = self
            .worktree_driver
            .acquire(&req.run_id, &req.node.id, base_snap, &dest, reuse_existing)
            .await?;

        if let Some(first_src) = first_source {
            let mut merged_sources = vec![first_src.as_str()];
            for (other_src, other_snap) in further_inputs {
                match self.worktree_driver.merge_snapshot(&path, other_snap).await {
                    Ok(WorktreeMergeOutcome::Clean) => {
                        merged_sources.push(other_src.as_str());
                    }
                    Ok(WorktreeMergeOutcome::Conflict) => {
                        let left = merged_sources.join(", ");
                        return Ok(WorkspaceAcquireOutcome::Failed {
                            worktree_path: Some(path),
                            failure: NodeExecutionFailure::Execution(format!(
                                "the work of {left} and {other_src} conflicts"
                            )),
                        });
                    }
                    Err(err) => {
                        return Ok(WorkspaceAcquireOutcome::Failed {
                            worktree_path: Some(path),
                            failure: NodeExecutionFailure::Contract(err),
                        });
                    }
                }
            }
        }

        let worktree_path = Some(path.clone());
        Ok(WorkspaceAcquireOutcome::Ready {
            base_dir: path,
            worktree_path,
        })
    }

    async fn resolve_output_workdir(
        base_dir: PathBuf,
        output_subdir: Option<&str>,
    ) -> ContractResult<Result<PathBuf, NodeExecutionFailure>> {
        let Some(sub) = output_subdir else {
            return Ok(Ok(base_dir));
        };
        // A link on the way would put the agent's work outside the project.
        let mut target = base_dir;
        for part in Path::new(sub).components() {
            target.push(part);
            let meta = tokio::fs::symlink_metadata(&target).await;
            if meta.is_ok_and(|m| m.file_type().is_symlink()) {
                let why = format!(
                    "The output path '{sub}' goes through a link. Choose a folder inside the project."
                );
                return Ok(Err(NodeExecutionFailure::Execution(why)));
            }
        }
        tokio::fs::create_dir_all(&target).await?;
        Ok(Ok(target))
    }

    async fn materialize_inputs(
        &self,
        inputs: &BTreeMap<PortId, FlowValue>,
        scratch_dir: &Path,
    ) -> ContractResult<(BTreeMap<PortId, FlowValue>, Vec<PathBuf>)> {
        // The brief names a long text's file; the whole value stays in `req.inputs`, as hashed.
        let (shown_inputs, handed_files) =
            hand_long_texts_as_files(inputs, scratch_dir).map_err(ContractError::InvalidInput)?;
        let mut materialized = Vec::with_capacity(handed_files.len());
        for (port_id, value) in inputs {
            if let FlowValue::Asset(handle) = value {
                let dest_dir = input_folder(scratch_dir, port_id);
                tokio::fs::create_dir_all(&dest_dir).await?;
                let safe_filename = Path::new(&handle.filename)
                    .file_name()
                    .unwrap_or_else(|| OsStr::new("asset.bin"));
                let dest_path = dest_dir.join(safe_filename);
                self.asset_store
                    .materialize(&handle.hash, &dest_path)
                    .await?;
                materialized.push(dest_path);
            }
        }
        // Written whole beside the assets; an error names the port and the file, never the text.
        for file in handed_files {
            let failed = |err: std::io::Error| {
                let (port, path) = (&file.port, file.path.display());
                ContractError::Other(format!(
                    "could not write the file {path} of port '{port}': {err}"
                ))
            };
            if let Some(dir) = file.path.parent() {
                tokio::fs::create_dir_all(dir).await.map_err(failed)?;
            }
            tokio::fs::write(&file.path, &file.text)
                .await
                .map_err(failed)?;
            materialized.push(file.path);
        }
        Ok((shown_inputs, materialized))
    }

    async fn finalize_execution(
        &self,
        req: &NodeExecutionRequest,
        worktree_path: Option<PathBuf>,
        folder_trees: &[super::FolderTree<'_>],
        log_asset: Option<AssetHandle>,
        outcome: flow_contracts::HarnessOutcome,
    ) -> NodeExecutionResult {
        let quota_exhausted = is_quota_exhausted(&outcome.quota_status);

        // A non-zero exit fails the node even after a JSON result: no CLI documents a non-zero
        // status as success, and the result it printed then is its error (`is_error`).
        if outcome.exit_code != 0 && !quota_exhausted {
            return self
                .failed_result(
                    req,
                    FailureState {
                        worktree_path,
                        log_asset,
                        token_usage: outcome.token_usage,
                        quota_status: outcome.quota_status,
                        rolled_back_to_ref: None,
                        rollback: true,
                    },
                    NodeExecutionFailure::Execution(format!(
                        "harness node {} exited with status {}",
                        req.node.id, outcome.exit_code
                    )),
                )
                .await;
        }

        let mut outputs = BTreeMap::new();
        let mut checkpoint_ref = None;
        let mut rolled_back_to_ref = None;

        // Each other folder is checkpointed under its own hidden ref, unless the node rolls back
        // (its folders roll back with its worktree).
        let hidden_ref = format!(
            "refs/flows/{}/{}/iter_{}",
            req.run_id, req.node.id, req.iteration
        );
        let rolls_back =
            quota_exhausted && req.prev_clean_snapshot.is_some() && worktree_path.is_some();
        let trees = if rolls_back { &[][..] } else { folder_trees };
        let folder_heads = match checkpoint_folders(self.worktree_driver.as_ref(), req, trees).await
        {
            Ok(heads) => heads,
            Err(err) => {
                return self
                    .failed_result(
                        req,
                        FailureState {
                            worktree_path,
                            log_asset,
                            token_usage: outcome.token_usage,
                            quota_status: outcome.quota_status,
                            rolled_back_to_ref: None,
                            rollback: false,
                        },
                        NodeExecutionFailure::Contract(err),
                    )
                    .await;
            }
        };

        if let Some(wt_path) = worktree_path.as_deref() {
            if quota_exhausted && let Some(prev_snap) = req.prev_clean_snapshot.clone() {
                if let Err(err) = self
                    .worktree_driver
                    .rollback(wt_path, &prev_snap.hidden_ref)
                    .await
                {
                    return self
                        .failed_result(
                            req,
                            FailureState {
                                worktree_path,
                                log_asset,
                                token_usage: outcome.token_usage,
                                quota_status: outcome.quota_status,
                                rolled_back_to_ref: None,
                                rollback: false,
                            },
                            NodeExecutionFailure::Contract(err),
                        )
                        .await;
                }
                rolled_back_to_ref = Some(prev_snap.hidden_ref.clone());
                outputs.insert(
                    PortId::from(ports::HARNESS_OUT_WORKSPACE),
                    FlowValue::Workspace(prev_snap),
                );
            } else {
                let mut snap = match self.worktree_driver.checkpoint(wt_path, &hidden_ref).await {
                    Ok(snap) => snap,
                    Err(err) => {
                        return self
                            .failed_result(
                                req,
                                FailureState {
                                    worktree_path,
                                    log_asset,
                                    token_usage: outcome.token_usage,
                                    quota_status: outcome.quota_status,
                                    rolled_back_to_ref: None,
                                    rollback: false,
                                },
                                NodeExecutionFailure::Contract(err),
                            )
                            .await;
                    }
                };
                req.workspace.workspace_root.clone_into(&mut snap.repo_root);
                snap.folder_heads = folder_heads;
                checkpoint_ref = Some(hidden_ref);
                outputs.insert(
                    PortId::from(ports::HARNESS_OUT_WORKSPACE),
                    FlowValue::Workspace(snap),
                );
            }
        } else {
            outputs.insert(
                PortId::from(ports::HARNESS_OUT_WORKSPACE),
                FlowValue::Workspace(GitSnapshot {
                    repo_root: req.workspace.workspace_root.clone(),
                    commit_sha: String::new(),
                    hidden_ref: String::new(),
                    diff_asset: None,
                    folder_heads,
                }),
            );
        }

        let mut first_captured_asset = None;
        for captured_path in &outcome.captured_files {
            let (kind, mime) = classify_captured_file(captured_path);
            let handle = match self
                .asset_store
                .put_file(captured_path, kind, mime, &req.node.id)
                .await
            {
                Ok(handle) => handle,
                Err(err) => {
                    return self
                        .failed_result(
                            req,
                            FailureState {
                                worktree_path,
                                log_asset,
                                token_usage: outcome.token_usage,
                                quota_status: outcome.quota_status,
                                rolled_back_to_ref,
                                rollback: false,
                            },
                            NodeExecutionFailure::Contract(err),
                        )
                        .await;
                }
            };
            if first_captured_asset.is_none() {
                first_captured_asset = Some(handle);
            }
        }
        if let Some(asset_handle) = first_captured_asset {
            outputs.insert(
                PortId::from(ports::HARNESS_OUT_ASSET),
                FlowValue::Asset(asset_handle),
            );
        }

        if let Some(json_val) = outcome.stdout_json {
            outputs.insert(
                PortId::from(ports::HARNESS_OUT_RESULT),
                FlowValue::Json(json_val),
            );
        }
        outputs.insert(
            PortId::from(ports::HARNESS_OUT_TEXT),
            FlowValue::Text(outcome.stdout_text),
        );

        NodeExecutionResult {
            outputs,
            token_usage: outcome.token_usage,
            quota_status: outcome.quota_status,
            log_asset,
            worktree_path,
            checkpoint_ref,
            rolled_back_to_ref,
            failure: None,
        }
    }
}

#[async_trait]
impl NodeExecutor for AgentExecutor {
    async fn execute(&self, mut req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        // Validate node kind up front before touching the filesystem or worktrees.
        let _ = HarnessSpec::from_node(&req.node)?;

        let scratch_dir = req
            .workspace
            .run_scratch_dir(&req.run_id, &req.node.id)
            .ok_or_else(|| {
                ContractError::InvalidInput(format!(
                    "invalid run_id '{}' or node_id '{}' for workspace scratch path",
                    req.run_id, req.node.id
                ))
            })?;
        let logs_dir = req.workspace.run_logs_dir(&req.run_id).ok_or_else(|| {
            ContractError::InvalidInput(format!(
                "invalid run_id '{}' for workspace logs path",
                req.run_id
            ))
        })?;
        let log_file = logs_dir.join(format!("{}.log", req.node.id.as_str()));

        tokio::fs::create_dir_all(&scratch_dir).await?;
        tokio::fs::create_dir_all(&logs_dir).await?;

        let mut ws_inputs = std::mem::take(&mut req.workspace_inputs);
        if ws_inputs.is_empty()
            && let Some(snap) = extract_workspace_input(&req.inputs)
        {
            ws_inputs.push((NodeId::from("workspace"), snap.clone()));
        }
        let output_subdir = self
            .node_output_subdirs
            .get(&req.node.id)
            .map(String::as_str)
            .filter(|sub| flow_contracts::is_safe_relative_path(sub));

        let (base_dir, worktree_path) = match self.acquire_workspace(&req, &ws_inputs).await? {
            WorkspaceAcquireOutcome::Ready {
                base_dir,
                worktree_path,
            } => (base_dir, worktree_path),
            WorkspaceAcquireOutcome::Failed {
                worktree_path,
                failure,
            } => {
                return Ok(self
                    .failed_result(
                        &req,
                        FailureState {
                            worktree_path,
                            ..FailureState::default()
                        },
                        failure,
                    )
                    .await);
            }
        };

        let driver = self.worktree_driver.as_ref();
        let folder_trees = match acquire_folders(driver, &req, &self.folders, &ws_inputs).await {
            Ok(trees) => trees,
            Err(failure) => {
                return Ok(self
                    .failed_result(
                        &req,
                        FailureState {
                            worktree_path,
                            ..FailureState::default()
                        },
                        failure,
                    )
                    .await);
            }
        };

        let workdir = match Self::resolve_output_workdir(base_dir, output_subdir).await? {
            Ok(dir) => dir,
            Err(failure) => {
                return Ok(self
                    .failed_result(
                        &req,
                        FailureState {
                            worktree_path,
                            ..FailureState::default()
                        },
                        failure,
                    )
                    .await);
            }
        };

        let (shown_inputs, materialized_inputs) =
            self.materialize_inputs(&req.inputs, &scratch_dir).await?;
        let inputs_dir = inputs_dir(&scratch_dir);

        let (log_tx, log_rx) = mpsc::channel::<RawLogChunk>(256);
        let log_sink = Arc::clone(&self.event_sink);
        let log_run_id = req.run_id.clone();
        let log_forwarder = tokio::spawn(forward_log_chunks(log_rx, log_sink, log_run_id));

        let harness_req = {
            let spec = HarnessSpec::from_node(&req.node)?;
            let mut command_line = build_node_command_line(
                &CommandBuildContext {
                    run_id: &req.run_id,
                    node_id: &req.node.id,
                    iteration: req.iteration,
                    workdir: &workdir,
                    inputs: &shown_inputs,
                    materialized_inputs: (!materialized_inputs.is_empty())
                        .then_some((inputs_dir.as_path(), materialized_inputs.as_slice())),
                },
                &CommandTemplate::from(&spec),
            );
            hand_long_prompt_as_file(&mut command_line, &scratch_dir);
            // A session unit's node hands its process its run key, by the daemon, never by a name.
            if let Some(key) = &req.run_key {
                command_line.set_run_key(key);
            }
            let harness_id = spec.harness_id.cloned();
            let output_globs = spec.output_globs.to_vec();
            HarnessRequest {
                run_id: req.run_id.clone(),
                node_id: req.node.id.clone(),
                iteration: req.iteration,
                harness_id,
                command_line,
                output_globs,
                workdir,
                scratch_dir,
                log_file: log_file.clone(),
                inputs: std::mem::take(&mut req.inputs),
                tool_access: None,
            }
        };

        let exec_result = self
            .harness_adapter
            .execute(harness_req, log_tx, req.cancel.clone())
            .await;

        let _ = log_forwarder.await;

        let log_asset = seal_log_file_if_present(
            self.asset_store.as_ref(),
            self.event_sink.as_ref(),
            &req.run_id,
            &req.node.id,
            &log_file,
        )
        .await;

        let outcome = match exec_result {
            Ok(outcome) => outcome,
            Err(ContractError::Cancelled) => return Err(ContractError::Cancelled),
            Err(err) => {
                return Ok(self
                    .failed_result(
                        &req,
                        FailureState {
                            worktree_path,
                            log_asset,
                            rollback: true,
                            ..FailureState::default()
                        },
                        NodeExecutionFailure::Contract(err),
                    )
                    .await);
            }
        };

        Ok(self
            .finalize_execution(&req, worktree_path, &folder_trees, log_asset, outcome)
            .await)
    }
}

async fn seal_log_file_if_present(
    asset_store: &dyn AssetStore,
    event_sink: &dyn RunEventSink,
    run_id: &RunId,
    node_id: &NodeId,
    log_file: &Path,
) -> Option<AssetHandle> {
    if !tokio::fs::try_exists(log_file).await.unwrap_or(false) {
        return None;
    }
    match asset_store
        .put_file(log_file, AssetKind::Log, "text/plain", node_id)
        .await
    {
        Ok(log_asset) => {
            event_sink
                .emit(RunEvent::NodeLogSealed {
                    run_id: run_id.clone(),
                    node_id: node_id.clone(),
                    log_asset: log_asset.clone(),
                })
                .await;
            Some(log_asset)
        }
        Err(err) => {
            tracing::warn!(
                %run_id,
                %node_id,
                error = %err,
                "failed to seal node log file into CAS"
            );
            None
        }
    }
}

#[must_use]
fn extract_workspace_input(inputs: &BTreeMap<PortId, FlowValue>) -> Option<&GitSnapshot> {
    if let Some(FlowValue::Workspace(snap)) = inputs.get(&PortId::from(ports::HARNESS_IN_WORKSPACE))
    {
        return Some(snap);
    }
    if let Some(FlowValue::Workspace(snap)) = inputs.get(&PortId::from(ports::HARNESS_IN_FEEDBACK))
    {
        return Some(snap);
    }
    None
}

#[must_use]
const fn is_quota_exhausted(status: &QuotaStatus) -> bool {
    match status {
        QuotaStatus::Exhausted { .. } => true,
        QuotaStatus::Healthy | QuotaStatus::Warning { .. } => false,
    }
}

#[must_use]
pub(crate) fn classify_captured_file(path: &Path) -> (AssetKind, &'static str) {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);

    match ext.as_deref() {
        Some("png") => (AssetKind::Image, "image/png"),
        Some("jpg" | "jpeg") => (AssetKind::Image, "image/jpeg"),
        Some("webp") => (AssetKind::Image, "image/webp"),
        Some("svg") => (AssetKind::Image, "image/svg+xml"),
        Some("mp4") => (AssetKind::Video, "video/mp4"),
        Some("webm") => (AssetKind::Video, "video/webm"),
        Some("glb") => (AssetKind::Model3d, "model/gltf-binary"),
        Some("gltf") => (AssetKind::Model3d, "model/gltf+json"),
        Some("rs" | "ts" | "tsx" | "js" | "py" | "toml" | "yaml" | "yml" | "diff" | "patch") => {
            (AssetKind::Code, "text/plain")
        }
        Some("json") => (AssetKind::Code, "application/json"),
        Some("txt" | "md") => (AssetKind::Text, "text/plain"),
        Some("log") => (AssetKind::Log, "text/plain"),
        Some(_) | None => (AssetKind::Binary, "application/octet-stream"),
    }
}

#[must_use]
fn build_node_command_line(
    ctx: &CommandBuildContext<'_>,
    template: &CommandTemplate<'_>,
) -> HarnessCommandLine {
    let mut vars = node_prompt_variables(template.static_vars, ctx.inputs);

    let workdir_str = ctx.workdir.to_string_lossy().into_owned();
    vars.insert("iteration", ctx.iteration.to_string());
    vars.insert("workdir", workdir_str.clone());
    vars.insert("project.root_path", workdir_str);
    vars.insert("node_id", ctx.node_id.as_str().to_owned());
    vars.insert("run_id", ctx.run_id.as_str().to_owned());

    let copied_inputs = ctx
        .materialized_inputs
        .filter(|(_, files)| !files.is_empty());
    let inputs_dir_str = copied_inputs.map(|(dir, _)| {
        let dir_str = dir.to_string_lossy().into_owned();
        vars.insert("inputs_dir", dir_str.clone());
        dir_str
    });

    let mut rendered_prompt = render_node_prompt(template.prompt_template, &vars);
    if let (Some(dir_str), Some((_, files))) = (inputs_dir_str.as_deref(), copied_inputs) {
        // A file the prompt names (a long text's note) is not listed again; only a prompt that
        // names the folder itself goes without the list.
        let paths: Vec<String> = files
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let prompt_names_dir = rendered_prompt.contains(dir_str)
            && paths
                .iter()
                .fold(rendered_prompt.clone(), |p, f| p.replace(f.as_str(), ""))
                .contains(dir_str);
        if !prompt_names_dir {
            let unnamed: Vec<&str> = paths
                .iter()
                .map(String::as_str)
                .filter(|f| !rendered_prompt.contains(*f))
                .collect();
            if !unnamed.is_empty() {
                if !rendered_prompt.is_empty() && !rendered_prompt.ends_with('\n') {
                    rendered_prompt.push('\n');
                }
                rendered_prompt.push_str("Input files: ");
                for (idx, path) in unnamed.into_iter().enumerate() {
                    if idx > 0 {
                        rendered_prompt.push_str(", ");
                    }
                    rendered_prompt.push_str(path);
                }
            }
        }
    }
    vars.insert("prompt", rendered_prompt);

    let args = template
        .args_template
        .iter()
        .map(|arg| render_agent_main_prompt(arg, &vars))
        .collect();
    let rendered_scratch_files = template
        .scratch_files
        .unwrap_or(&[])
        .iter()
        .map(|sf| ScratchFile {
            relative_path: sf.relative_path.clone(),
            contents: render_agent_main_prompt(&sf.contents, &vars),
        })
        .collect();
    let rendered_stdin = template.stdin.map(|s| render_agent_main_prompt(s, &vars));

    HarnessCommandLine {
        program: template.cli_bin.to_owned(),
        args,
        env: template.env.cloned().unwrap_or_default(),
        scratch_files: rendered_scratch_files,
        stdin: rendered_stdin,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use flow_contracts::{
        Blake3Hash, FlowNode, HarnessOutcome, NodePosition, SessionId, WorkspacePaths,
        session_runtime::{BreakpointTarget, HeldBreakpointState},
    };
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::{
        coordinator::NoopEventSink,
        replay_keys::{HANDOFF_INLINE_MAX_CHARS, LONG_PROMPT_FILE},
        session_engine::breakpoints::BreakpointPlan,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// A run in a folder that is not a Git repository: no Git and no store are used, and the
    /// CLI only keeps the request it is handed.
    #[derive(Default)]
    struct Fakes(std::sync::Mutex<Option<HarnessRequest>>);

    fn unused<T>() -> ContractResult<T> {
        Err(ContractError::Other(
            "not used by a run in a folder".to_owned(),
        ))
    }

    #[async_trait]
    impl WorktreeDriver for Fakes {
        async fn acquire(
            &self,
            _: &RunId,
            _: &NodeId,
            _: &GitSnapshot,
            _: &Path,
            _: bool,
        ) -> ContractResult<PathBuf> {
            unused()
        }
        async fn checkpoint(&self, _: &Path, _: &str) -> ContractResult<GitSnapshot> {
            unused()
        }
        async fn rollback(&self, _: &Path, _: &str) -> ContractResult<()> {
            unused()
        }
        async fn release(&self, _: &RunId, _: &NodeId) -> ContractResult<()> {
            unused()
        }
        async fn prune_expired_leases(&self) -> ContractResult<()> {
            unused()
        }
    }

    #[async_trait]
    impl AssetStore for Fakes {
        async fn put_file(
            &self,
            _: &Path,
            _: AssetKind,
            _: &str,
            _: &NodeId,
        ) -> ContractResult<AssetHandle> {
            unused()
        }
        async fn put_bytes(
            &self,
            _: &[u8],
            _: &str,
            _: AssetKind,
            _: &str,
            _: &NodeId,
        ) -> ContractResult<AssetHandle> {
            unused()
        }
        async fn open_read(&self, _: &Blake3Hash) -> ContractResult<tokio::fs::File> {
            unused()
        }
        fn blob_path(&self, _: &Blake3Hash) -> ContractResult<PathBuf> {
            unused()
        }
        async fn materialize(&self, _: &Blake3Hash, _: &Path) -> ContractResult<()> {
            unused()
        }
    }

    #[async_trait]
    impl HarnessAdapter for Fakes {
        async fn execute(
            &self,
            req: HarnessRequest,
            _: mpsc::Sender<RawLogChunk>,
            _: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            if let Ok(mut seen) = self.0.lock() {
                *seen = Some(req);
            }
            Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Healthy,
                stdout_json: None,
                stdout_text: String::new(),
                captured_files: Vec::new(),
            })
        }
    }

    /// A bound agent whose CLI reads its prompt, rendered from `template`, on stdin.
    fn agent(id: &str, template: &str) -> FlowNode {
        let kind = NodeKind::Harness {
            cli_bin: "fake-cli".to_owned(),
            args_template: Vec::new(),
            prompt_template: template.to_owned(),
            output_globs: Vec::new(),
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: Some("{{prompt}}".to_owned()),
            static_vars: None,
        };
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: None,
        }
    }

    fn files_under(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                found.extend(files_under(&path)?);
            } else {
                found.push(path);
            }
        }
        Ok(found)
    }

    /// What a held breakpoint shows of `node` (it writes nothing), the request its CLI is then
    /// handed in `run-1`, and its `.flow-inputs` folder.
    async fn hold_then_run(
        workspace: &WorkspacePaths,
        node: FlowNode,
        inputs: &BTreeMap<PortId, FlowValue>,
    ) -> TestResult<(HeldBreakpointState, HarnessRequest, PathBuf)> {
        let fakes = Arc::new(Fakes::default());
        let worktrees = Arc::new(LeaseTrackingWorktreeDriver::new(Arc::<Fakes>::clone(
            &fakes,
        )));
        let sink = Arc::new(NoopEventSink);
        let executor = AgentExecutor::new(
            worktrees,
            Arc::<Fakes>::clone(&fakes),
            Arc::<Fakes>::clone(&fakes),
            sink,
        )
        .with_workspace_config(false, None, BTreeMap::new());
        let run = RunId::from("run-1");
        let scratch = workspace.run_scratch_dir(&run, &node.id).ok_or("scratch")?;
        let plan = BreakpointPlan {
            session_id: SessionId::from("s1"),
            turn_id: None,
            card_id: None,
            targets: Vec::new(),
            step_mode: true,
            output_contracts: BTreeMap::new(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        };
        let target = BreakpointTarget::Node {
            node_id: node.id.clone(),
        };
        let held = plan.held_state(crate::session_engine::breakpoints::HeldStateInput {
            target,
            node: &node,
            inputs,
            scratch_dir: Some(&scratch),
            iteration: 1,
            merges_workspaces: false,
            now_ms: 0,
        });
        assert!(!scratch.exists(), "a held breakpoint writes nothing");
        let cancel = CancellationToken::new();
        let req = NodeExecutionRequest::new(
            run,
            workspace.clone(),
            node,
            1,
            inputs.clone(),
            cancel,
            None,
        );
        executor.execute(req).await?;
        let seen = fakes.0.lock().map_err(|_| "lock")?.take();
        Ok((
            held,
            seen.ok_or("the CLI never started")?,
            inputs_dir(&scratch),
        ))
    }

    #[test]
    fn a_note_in_the_prompt_leaves_the_other_input_files_listed_and_the_folder_lists_none() {
        let dir = Path::new("/s/.flow-inputs");
        let (asset, spilled) = (dir.join("asset/ref.png"), dir.join("prompt/prompt.md"));
        let files = [asset.clone(), spilled.clone()];
        let note = format!("Read it from the file {}", spilled.display());
        let inputs = BTreeMap::from([(PortId::from("prompt"), FlowValue::Text(note.clone()))]);
        let (run, node, args) = (
            RunId::from("r"),
            NodeId::from("n"),
            ["{{prompt}}".to_owned()],
        );
        let prompt = |template: &str| {
            let cmd = build_node_command_line(
                &CommandBuildContext {
                    run_id: &run,
                    node_id: &node,
                    iteration: 1,
                    workdir: dir,
                    inputs: &inputs,
                    materialized_inputs: Some((dir, files.as_slice())),
                },
                &CommandTemplate {
                    cli_bin: "fake-cli",
                    args_template: &args,
                    prompt_template: template,
                    env: None,
                    scratch_files: None,
                    stdin: None,
                    static_vars: None,
                },
            );
            cmd.args.concat()
        };
        let listed = format!("{note}\nInput files: {}", asset.display());
        assert_eq!(prompt("{{prompt}}"), listed);
        let named = format!("{note} in {}", dir.display());
        assert_eq!(prompt("{{prompt}} in {{inputs_dir}}"), named);
    }

    /// A CLI that takes its prompt as the operand after `--` (Codex, OpenCode) is never handed
    /// a prompt past the handoff limit on its command line: the whole prompt goes to a file in
    /// the run's scratch folder and the operand names it. A short prompt stays.
    #[tokio::test]
    async fn a_long_prompt_on_the_command_line_is_handed_as_a_file_in_the_run_scratch_folder()
    -> TestResult {
        let tmp = tempfile::tempdir()?;
        let workspace = WorkspacePaths::of(tmp.path());
        let mut node = agent("argv", "{{a}}\n{{b}}");
        if let NodeKind::Harness {
            args_template,
            stdin,
            ..
        } = &mut node.kind
        {
            *args_template = ["run", "--", "{{prompt}}"].map(str::to_owned).to_vec();
            *stdin = None;
        }
        // Each part fits the brief; the whole prompt does not.
        let half = "x".repeat(HANDOFF_INLINE_MAX_CHARS / 2 + 1);
        let text = |s: &str| FlowValue::Text(s.to_owned());
        let inputs = BTreeMap::from([
            (PortId::from("a"), text(&half)),
            (PortId::from("b"), text(&half)),
        ]);
        let (_, seen, _) = hold_then_run(&workspace, node.clone(), &inputs).await?;
        let prompt = format!("{half}\n{half}");
        let file = seen.scratch_dir.join(LONG_PROMPT_FILE);
        let note = format!(
            "Your task is long ({} characters); do what it says. Read it from the file {}",
            prompt.chars().count(),
            file.display()
        );
        assert_eq!(seen.command_line.args, ["run", "--", note.as_str()]);
        let staged: Vec<_> = (seen.command_line.scratch_files.iter())
            .map(|f| (f.relative_path.as_str(), f.contents.as_str()))
            .collect();
        assert_eq!(staged, [(LONG_PROMPT_FILE, prompt.as_str())]);
        let short = BTreeMap::from([
            (PortId::from("a"), text("Fix")),
            (PortId::from("b"), text("it")),
        ]);
        node.id = NodeId::from("argv-short");
        let (_, seen, _) = hold_then_run(&workspace, node, &short).await?;
        assert_eq!(seen.command_line.args, ["run", "--", "Fix\nit"]);
        assert!(seen.command_line.scratch_files.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn a_long_text_reaches_the_cli_as_a_note_naming_its_file_in_the_run_scratch_folder()
    -> TestResult {
        let tmp = tempfile::tempdir()?;
        let workspace = WorkspacePaths::of(tmp.path());
        // Counted in characters: 12,000 two-byte ones stay in the brief, one more is a file.
        let long = "é".repeat(HANDOFF_INLINE_MAX_CHARS + 1);
        let fits = "é".repeat(HANDOFF_INLINE_MAX_CHARS);
        let text = |s: &str| FlowValue::Text(s.to_owned());
        let port = |s: &str| PortId::from(s);
        let inputs = BTreeMap::from([(port("prompt"), text(&long)), (port("spec"), text(&fits))]);
        let writer = agent("writer", "{{prompt}}\n{{spec}}");
        let (held, seen, dir) = hold_then_run(&workspace, writer, &inputs).await?;
        let file = dir.join("prompt").join("prompt.md");
        let note = format!(
            "This value is long (12001 characters). Read it from the file {}",
            file.display()
        );
        let brief = format!("{note}\n{fits}");
        assert_eq!(seen.command_line.stdin.as_deref(), Some(brief.as_str()));
        assert_eq!((held.brief, held.resolved_prompt), (note, brief));
        assert_eq!(std::fs::read_to_string(&file)?, long);
        // The whole value is what was hashed and recorded: a spill changes no handoff hash.
        assert_eq!(seen.inputs, inputs);

        // A port that is not a plain name gets a safe folder; out of the brief, it is listed.
        let odd = BTreeMap::from([
            (port("prompt"), text("short")),
            (port("../../x"), text(&long)),
        ]);
        let (_, seen, odd_dir) =
            hold_then_run(&workspace, agent("other", "{{prompt}}"), &odd).await?;
        let written = files_under(tmp.path())?;
        let spilled = written
            .iter()
            .find(|p| p.starts_with(&odd_dir))
            .ok_or("no file")?;
        assert_eq!(
            spilled.parent().and_then(Path::parent),
            Some(odd_dir.as_path())
        );
        assert_eq!(std::fs::read_to_string(spilled)?, long);
        let listed = format!("short\nInput files: {}", spilled.display());
        assert_eq!(seen.command_line.stdin, Some(listed));
        // Nothing else anywhere: not in the person's folder, not beside the run's scratch.
        assert_eq!(written.len(), 2, "{written:?}");
        assert!(written.contains(&file));
        Ok(())
    }

    #[test]
    fn builds_command_line_with_expanded_prompt_args_scratch_and_stdin_templates() {
        let inputs = BTreeMap::from([
            (
                PortId::from("prompt"),
                FlowValue::Text("Fix auth".to_owned()),
            ),
            (PortId::from("topic"), FlowValue::Text("JWT".to_owned())),
        ]);
        let args = [
            "--prompt".to_owned(),
            "{{prompt}}".to_owned(),
            "--edit".to_owned(),
            "notes-{{node_id}}-{{iteration}}.txt".to_owned(),
        ];
        let scratch = [ScratchFile {
            relative_path: "mcp.json".to_owned(),
            contents: "run={{run_id}} iter={{iteration}}".to_owned(),
        }];
        let mut env = EnvChanges::default();
        env.set.insert("MODE".to_owned(), "ci".to_owned());
        let run_id = RunId::from("run-1");
        let node_id = NodeId::from("coder");
        let cmd = build_node_command_line(
            &CommandBuildContext {
                run_id: &run_id,
                node_id: &node_id,
                iteration: 2,
                workdir: Path::new("/tmp/work"),
                inputs: &inputs,
                materialized_inputs: None,
            },
            &CommandTemplate {
                cli_bin: "fake-harness",
                args_template: &args,
                prompt_template: "Task: {{prompt}} about {{topic}} (iter {{iteration}})",
                env: Some(&env),
                scratch_files: Some(&scratch),
                stdin: Some("stdin={{prompt}}"),
                static_vars: None,
            },
        );

        assert_eq!(cmd.program, "fake-harness");
        assert_eq!(
            cmd.args,
            vec![
                "--prompt",
                "Task: Fix auth about JWT (iter 2)",
                "--edit",
                "notes-coder-2.txt"
            ]
        );
        assert_eq!(cmd.env, env);
        assert_eq!(cmd.scratch_files[0].contents, "run=run-1 iter=2");
        assert_eq!(
            cmd.stdin.as_deref(),
            Some("stdin=Task: Fix auth about JWT (iter 2)")
        );
    }

    #[test]
    fn static_vars_brief_with_iteration_placeholder_renders_once_and_runtime_vars_win() {
        let static_vars = BTreeMap::from([
            (
                "brief".to_owned(),
                "Document literal {{iteration}} and {{workdir}} syntax".to_owned(),
            ),
            ("project.name".to_owned(), "Proj {{iteration}}".to_owned()),
            ("max_iterations".to_owned(), "4".to_owned()),
            ("iteration".to_owned(), "999".to_owned()),
            ("topic".to_owned(), "static-topic".to_owned()),
        ]);
        let inputs = BTreeMap::from([(
            PortId::from("topic"),
            FlowValue::Text("runtime-topic".to_owned()),
        )]);
        let args = [
            "--sys".to_owned(),
            "Rules for {{project.name}}".to_owned(),
            "--query".to_owned(),
            "{{prompt}}".to_owned(),
        ];
        let run_id = RunId::from("run-once");
        let node_id = NodeId::from("writer");
        let cmd = build_node_command_line(
            &CommandBuildContext {
                run_id: &run_id,
                node_id: &node_id,
                iteration: 3,
                workdir: Path::new("/tmp/ws"),
                inputs: &inputs,
                materialized_inputs: None,
            },
            &CommandTemplate {
                cli_bin: "fake-harness",
                args_template: &args,
                prompt_template: "Round {{iteration}}/{{max_iterations}} on {{topic}}: {{brief}}",
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: Some(&static_vars),
            },
        );

        assert_eq!(
            cmd.args,
            vec![
                "--sys",
                "Rules for Proj {{iteration}}",
                "--query",
                "Round 3/4 on runtime-topic: Document literal {{iteration}} and {{workdir}} syntax",
            ]
        );
    }

    #[tokio::test]
    async fn log_forwarder_preserves_multibyte_utf8_split_one_byte_at_a_time()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::Mutex;

        struct CollectingSink(Mutex<Vec<RunEvent>>);

        #[async_trait]
        impl RunEventSink for CollectingSink {
            async fn emit(&self, event: RunEvent) {
                if let Ok(mut guard) = self.0.lock() {
                    guard.push(event);
                }
            }
        }

        let sink = Arc::new(CollectingSink(Mutex::new(Vec::new())));
        let (tx, rx) = mpsc::channel::<RawLogChunk>(64);
        let forwarder = tokio::spawn(forward_log_chunks(
            rx,
            Arc::clone(&sink) as Arc<dyn RunEventSink>,
            RunId::from("run-utf8"),
        ));

        let sample = "héllo ─ 世界 🚀 ✓";
        for (idx, &byte) in sample.as_bytes().iter().enumerate() {
            tx.send(RawLogChunk {
                node_id: NodeId::from("agent-1"),
                stream: LogStream::Stdout,
                bytes: vec![byte],
                timestamp_unix_ms: u64::try_from(idx).unwrap_or(0),
            })
            .await?;
        }
        // Separate stream with an invalid byte and a truncated 2-byte prefix of a 4-byte emoji.
        tx.send(RawLogChunk {
            node_id: NodeId::from("agent-1"),
            stream: LogStream::Stderr,
            bytes: vec![b'a', 0xFF, b'b', 0xF0, 0x9F],
            timestamp_unix_ms: 99,
        })
        .await?;
        drop(tx);
        forwarder.await?;

        let events = sink
            .0
            .lock()
            .map_err(|_| "poisoned")?
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        let mut stdout = String::new();
        let mut stderr = String::new();
        for ev in events {
            if let RunEvent::NodeLogChunk { stream, text, .. } = ev {
                match stream {
                    LogStream::Stdout => stdout.push_str(&text),
                    LogStream::Stderr => stderr.push_str(&text),
                    LogStream::System => {}
                }
            }
        }
        assert_eq!(stdout, sample);
        assert!(!stdout.contains('\u{FFFD}'));
        assert_eq!(stderr, "a\u{FFFD}b\u{FFFD}");
        Ok(())
    }
}
