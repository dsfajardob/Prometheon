use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, ContractError, ContractResult, EnvChanges, FlowValue,
    GitSnapshot, HarnessAdapter, HarnessCommandLine, HarnessRequest, NodeExecutionRequest,
    NodeExecutionResult, NodeExecutor, NodeId, NodeKind, PortId, QuotaStatus, RawLogChunk,
    RunEvent, RunEventSink, RunId, ScratchFile, TokenUsage, WorktreeDriver, WorktreeMergeOutcome,
    ports, traits::NodeExecutionFailure,
};
use tokio::sync::mpsc;

use super::{LeaseTrackingWorktreeDriver, RunFolder, acquire_folders, checkpoint_folders};
use crate::{
    project_rules::{node_prompt_variables, render_agent_main_prompt, render_node_prompt},
    replay_keys::{hand_long_prompt_as_file, hand_long_texts_as_files, input_folder, inputs_dir},
};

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

    #[allow(clippy::too_many_arguments)]
    async fn failed_result(
        &self,
        req: &NodeExecutionRequest,
        worktree_path: Option<PathBuf>,
        log_asset: Option<AssetHandle>,
        token_usage: TokenUsage,
        quota_status: QuotaStatus,
        rolled_back_to_ref: Option<String>,
        rollback: bool,
        failure: NodeExecutionFailure,
    ) -> NodeExecutionResult {
        let rolled_back_to_ref = if rollback {
            match (worktree_path.as_deref(), req.prev_clean_snapshot.as_ref()) {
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
            rolled_back_to_ref
        };

        NodeExecutionResult {
            token_usage,
            quota_status,
            log_asset,
            worktree_path,
            rolled_back_to_ref,
            failure: Some(failure),
            ..NodeExecutionResult::default()
        }
    }
}

#[async_trait]
impl NodeExecutor for AgentExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let (
            cli_bin,
            args_template,
            prompt_template,
            output_globs,
            harness_id,
            env,
            scratch_files,
            stdin,
            static_vars,
        ) = match &req.node.kind {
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
            } => (
                cli_bin.clone(),
                args_template.clone(),
                prompt_template.clone(),
                output_globs.clone(),
                harness_id.clone(),
                env.clone(),
                scratch_files.clone(),
                stdin.clone(),
                static_vars.clone(),
            ),
            NodeKind::Agent { .. } => {
                return Err(ContractError::Other(format!(
                    "internal error: unbound Agent node '{}' reached AgentExecutor (binding was skipped)",
                    req.node.id
                )));
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {
                return Err(ContractError::InvalidInput(format!(
                    "AgentExecutor cannot execute non-Harness node '{}'",
                    req.node.id
                )));
            }
        };

        let node_id = req.node.id.clone();
        let iteration = req.iteration;

        let scratch_dir = req
            .workspace
            .run_scratch_dir(&req.run_id, &node_id)
            .ok_or_else(|| {
                ContractError::InvalidInput(format!(
                    "invalid run_id '{}' or node_id '{}' for workspace scratch path",
                    req.run_id, node_id
                ))
            })?;
        let logs_dir = req.workspace.run_logs_dir(&req.run_id).ok_or_else(|| {
            ContractError::InvalidInput(format!(
                "invalid run_id '{}' for workspace logs path",
                req.run_id
            ))
        })?;
        let log_file = logs_dir.join(format!("{}.log", node_id.as_str()));

        tokio::fs::create_dir_all(&scratch_dir).await?;
        tokio::fs::create_dir_all(&logs_dir).await?;

        let mut ws_inputs = req.workspace_inputs.clone();
        if ws_inputs.is_empty()
            && let Some(snap) = extract_workspace_input(&req.inputs)
        {
            ws_inputs.push((NodeId::from("workspace"), snap));
        }
        let output_subdir = self
            .node_output_subdirs
            .get(&node_id)
            .map(String::as_str)
            .filter(|sub| flow_contracts::is_safe_relative_path(sub));

        let mut worktree_path: Option<PathBuf> = None;
        let base_dir = if self.workspace_is_git {
            let (first_source, base_snap, further_inputs) = match ws_inputs.split_first() {
                Some(((src, snap), rest)) => (Some(src.clone()), snap.clone(), rest),
                None => (
                    None,
                    GitSnapshot {
                        repo_root: req.workspace.workspace_root.clone(),
                        commit_sha: self.workspace_git_head.clone().unwrap_or_default(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    },
                    &[][..],
                ),
            };
            let dest = req
                .workspace
                .run_worktree(&req.run_id, &node_id)
                .ok_or_else(|| {
                    ContractError::InvalidInput(format!(
                        "invalid run_id '{}' or node_id '{}' for workspace worktree path",
                        req.run_id, node_id
                    ))
                })?;
            let reuse_existing = iteration > 1
                && further_inputs.is_empty()
                && self
                    .worktree_driver
                    .can_reuse_worktree(&req.run_id, &node_id, &base_snap.commit_sha)
                    .await;
            let path = self
                .worktree_driver
                .acquire(&req.run_id, &node_id, &base_snap, &dest, reuse_existing)
                .await?;
            worktree_path = Some(path.clone());

            if let Some(first_src) = first_source {
                let mut merged_sources = vec![first_src.as_str().to_owned()];
                for (other_src, other_snap) in further_inputs {
                    match self.worktree_driver.merge_snapshot(&path, other_snap).await {
                        Ok(WorktreeMergeOutcome::Clean) => {
                            merged_sources.push(other_src.as_str().to_owned());
                        }
                        Ok(WorktreeMergeOutcome::Conflict) => {
                            let left = merged_sources.join(", ");
                            return Ok(self
                                .failed_result(
                                    &req,
                                    worktree_path,
                                    None,
                                    TokenUsage::default(),
                                    QuotaStatus::Healthy,
                                    None,
                                    false,
                                    NodeExecutionFailure::Execution(format!(
                                        "the work of {left} and {other_src} conflicts"
                                    )),
                                )
                                .await);
                        }
                        Err(err) => {
                            return Ok(self
                                .failed_result(
                                    &req,
                                    worktree_path,
                                    None,
                                    TokenUsage::default(),
                                    QuotaStatus::Healthy,
                                    None,
                                    false,
                                    NodeExecutionFailure::Contract(err),
                                )
                                .await);
                        }
                    }
                }
            }
            path
        } else {
            req.workspace.workspace_root.clone()
        };

        let driver = self.worktree_driver.as_ref();
        let folder_trees = match acquire_folders(driver, &req, &self.folders, &ws_inputs).await {
            Ok(trees) => trees,
            Err(failure) => {
                let (usage, healthy) = (TokenUsage::default(), QuotaStatus::Healthy);
                let failed = self.failed_result(
                    &req,
                    worktree_path,
                    None,
                    usage,
                    healthy,
                    None,
                    false,
                    failure,
                );
                return Ok(failed.await);
            }
        };

        let workdir = if let Some(sub) = output_subdir {
            // A link on the way would put the agent's work outside the project.
            let mut target = base_dir.clone();
            for part in Path::new(sub).components() {
                target.push(part);
                let meta = tokio::fs::symlink_metadata(&target).await;
                if meta.is_ok_and(|m| m.file_type().is_symlink()) {
                    let why = format!(
                        "The output path '{sub}' goes through a link. Choose a folder inside the project."
                    );
                    return Ok(self
                        .failed_result(
                            &req,
                            worktree_path,
                            None,
                            TokenUsage::default(),
                            QuotaStatus::Healthy,
                            None,
                            false,
                            NodeExecutionFailure::Execution(why),
                        )
                        .await);
                }
            }
            tokio::fs::create_dir_all(&target).await?;
            target
        } else {
            base_dir
        };

        // The brief names a long text's file; the whole value stays in `req.inputs`, as hashed.
        let (shown_inputs, handed_files) = hand_long_texts_as_files(&req.inputs, &scratch_dir)
            .map_err(ContractError::InvalidInput)?;
        let inputs_dir = inputs_dir(&scratch_dir);
        let mut materialized_inputs = Vec::new();
        for (port_id, value) in &req.inputs {
            match value {
                FlowValue::Asset(handle) => {
                    let dest_dir = input_folder(&scratch_dir, port_id);
                    tokio::fs::create_dir_all(&dest_dir).await?;
                    let safe_filename = Path::new(&handle.filename)
                        .file_name()
                        .unwrap_or_else(|| OsStr::new("asset.bin"));
                    let dest_path = dest_dir.join(safe_filename);
                    self.asset_store
                        .materialize(&handle.hash, &dest_path)
                        .await?;
                    materialized_inputs.push(dest_path);
                }
                FlowValue::Text(_)
                | FlowValue::Json(_)
                | FlowValue::Workspace(_)
                | FlowValue::Skip => {}
            }
        }
        // Written whole beside the assets; an error names the port and the file, never the text.
        for file in &handed_files {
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
            materialized_inputs.push(file.path.clone());
        }

        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(256);
        let log_sink = Arc::clone(&self.event_sink);
        let log_run_id = req.run_id.clone();
        let log_forwarder = tokio::spawn(async move {
            while let Some(chunk) = log_rx.recv().await {
                let text = String::from_utf8_lossy(&chunk.bytes).into_owned();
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
        });

        let mut command_line = build_node_command_line(
            &req.run_id,
            &node_id,
            iteration,
            &workdir,
            &shown_inputs,
            (!materialized_inputs.is_empty())
                .then_some((inputs_dir.as_path(), materialized_inputs.as_slice())),
            cli_bin,
            &args_template,
            &prompt_template,
            env,
            scratch_files.as_deref(),
            stdin.as_deref(),
            static_vars.as_ref(),
        );
        hand_long_prompt_as_file(&mut command_line, &scratch_dir);
        // A session unit's node hands its process its run key, by the daemon, never by a name.
        if let Some(key) = &req.run_key {
            command_line.set_run_key(key);
        }

        let harness_req = HarnessRequest {
            run_id: req.run_id.clone(),
            node_id: node_id.clone(),
            iteration,
            harness_id,
            command_line,
            output_globs,
            workdir,
            scratch_dir,
            log_file: log_file.clone(),
            inputs: req.inputs.clone(),
            tool_access: None,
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
            &node_id,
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
                        worktree_path,
                        log_asset,
                        TokenUsage::default(),
                        QuotaStatus::Healthy,
                        None,
                        true,
                        NodeExecutionFailure::Contract(err),
                    )
                    .await);
            }
        };

        let quota_exhausted = is_quota_exhausted(&outcome.quota_status);

        if outcome.exit_code != 0 && !quota_exhausted && outcome.stdout_json.is_none() {
            return Ok(self
                .failed_result(
                    &req,
                    worktree_path,
                    log_asset,
                    outcome.token_usage,
                    outcome.quota_status,
                    None,
                    true,
                    NodeExecutionFailure::Execution(format!(
                        "harness node {} exited with status {}",
                        node_id, outcome.exit_code
                    )),
                )
                .await);
        }

        let mut outputs = BTreeMap::new();
        let mut checkpoint_ref = None;
        let mut rolled_back_to_ref = None;

        // Each other folder is checkpointed under its own hidden ref, unless the node rolls back
        // (its folders roll back with its worktree).
        let hidden_ref = format!("refs/flows/{}/{}/iter_{}", req.run_id, node_id, iteration);
        let rolls_back =
            quota_exhausted && req.prev_clean_snapshot.is_some() && worktree_path.is_some();
        let trees = if rolls_back {
            &[][..]
        } else {
            &folder_trees[..]
        };
        let folder_heads = match checkpoint_folders(driver, &req, trees).await {
            Ok(heads) => heads,
            Err(err) => {
                let failed = self.failed_result(
                    &req,
                    worktree_path,
                    log_asset,
                    outcome.token_usage,
                    outcome.quota_status,
                    None,
                    false,
                    NodeExecutionFailure::Contract(err),
                );
                return Ok(failed.await);
            }
        };

        if let Some(wt_path) = worktree_path.as_deref() {
            if quota_exhausted && let Some(prev_snap) = req.prev_clean_snapshot.clone() {
                if let Err(err) = self
                    .worktree_driver
                    .rollback(wt_path, &prev_snap.hidden_ref)
                    .await
                {
                    return Ok(self
                        .failed_result(
                            &req,
                            worktree_path,
                            log_asset,
                            outcome.token_usage,
                            outcome.quota_status,
                            None,
                            false,
                            NodeExecutionFailure::Contract(err),
                        )
                        .await);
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
                        return Ok(self
                            .failed_result(
                                &req,
                                worktree_path,
                                log_asset,
                                outcome.token_usage,
                                outcome.quota_status,
                                None,
                                false,
                                NodeExecutionFailure::Contract(err),
                            )
                            .await);
                    }
                };
                snap.repo_root = req.workspace.workspace_root.clone();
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
                .put_file(captured_path, kind, mime, &node_id)
                .await
            {
                Ok(handle) => handle,
                Err(err) => {
                    return Ok(self
                        .failed_result(
                            &req,
                            worktree_path,
                            log_asset,
                            outcome.token_usage,
                            outcome.quota_status,
                            rolled_back_to_ref,
                            false,
                            NodeExecutionFailure::Contract(err),
                        )
                        .await);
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

        Ok(NodeExecutionResult {
            outputs,
            token_usage: outcome.token_usage,
            quota_status: outcome.quota_status,
            log_asset,
            worktree_path,
            checkpoint_ref,
            rolled_back_to_ref,
            failure: None,
        })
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
fn extract_workspace_input(inputs: &BTreeMap<PortId, FlowValue>) -> Option<GitSnapshot> {
    if let Some(FlowValue::Workspace(snap)) = inputs.get(&PortId::from(ports::HARNESS_IN_WORKSPACE))
    {
        return Some(snap.clone());
    }
    if let Some(FlowValue::Workspace(snap)) = inputs.get(&PortId::from(ports::HARNESS_IN_FEEDBACK))
    {
        return Some(snap.clone());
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
#[allow(clippy::too_many_arguments)]
fn build_node_command_line(
    run_id: &RunId,
    node_id: &NodeId,
    iteration: u32,
    workdir: &Path,
    inputs: &BTreeMap<PortId, FlowValue>,
    materialized_inputs: Option<(&Path, &[PathBuf])>,
    cli_bin: String,
    args_template: &[String],
    prompt_template: &str,
    env: Option<EnvChanges>,
    scratch_files: Option<&[ScratchFile]>,
    stdin: Option<&str>,
    static_vars: Option<&BTreeMap<String, String>>,
) -> HarnessCommandLine {
    let mut vars = node_prompt_variables(static_vars, inputs);

    let workdir_str = workdir.to_string_lossy().into_owned();
    vars.insert("iteration", iteration.to_string());
    vars.insert("workdir", workdir_str.clone());
    vars.insert("project.root_path", workdir_str);
    vars.insert("node_id", node_id.as_str().to_owned());
    vars.insert("run_id", run_id.as_str().to_owned());

    let copied_inputs = materialized_inputs.filter(|(_, files)| !files.is_empty());
    let inputs_dir_str = copied_inputs.map(|(dir, _)| {
        let dir_str = dir.to_string_lossy().into_owned();
        vars.insert("inputs_dir", dir_str.clone());
        dir_str
    });

    let mut rendered_prompt = render_node_prompt(prompt_template, &vars);
    if let (Some(dir_str), Some((_, files))) = (inputs_dir_str.as_deref(), copied_inputs) {
        // A file the prompt names (a long text's note) is not listed again; only a prompt that
        // names the folder itself goes without the list.
        let paths: Vec<String> = (files.iter())
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let bare = (paths.iter()).fold(rendered_prompt.clone(), |p, f| p.replace(f.as_str(), ""));
        let unnamed: Vec<&str> = (paths.iter().map(String::as_str))
            .filter(|f| !rendered_prompt.contains(*f))
            .collect();
        if !bare.contains(dir_str) && !unnamed.is_empty() {
            if !rendered_prompt.is_empty() && !rendered_prompt.ends_with('\n') {
                rendered_prompt.push('\n');
            }
            rendered_prompt.push_str("Input files: ");
            rendered_prompt.push_str(&unnamed.join(", "));
        }
    }
    vars.insert("prompt", rendered_prompt);

    let args = args_template
        .iter()
        .map(|arg| render_agent_main_prompt(arg, &vars))
        .collect();
    let rendered_scratch_files = scratch_files
        .unwrap_or(&[])
        .iter()
        .map(|sf| ScratchFile {
            relative_path: sf.relative_path.clone(),
            contents: render_agent_main_prompt(&sf.contents, &vars),
        })
        .collect();
    let rendered_stdin = stdin.map(|s| render_agent_main_prompt(s, &vars));

    HarnessCommandLine {
        program: cli_bin,
        args,
        env: env.unwrap_or_default(),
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
        let held = plan.held_state(target, &node, inputs, Some(&scratch), 1, false, 0);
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
            let files = Some((dir, files.as_slice()));
            let cli = "fake-cli".to_owned();
            let cmd = build_node_command_line(
                &run, &node, 1, dir, &inputs, files, cli, &args, template, None, None, None, None,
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
        let cmd = build_node_command_line(
            &RunId::from("run-1"),
            &NodeId::from("coder"),
            2,
            Path::new("/tmp/work"),
            &inputs,
            None,
            "fake-harness".to_owned(),
            &args,
            "Task: {{prompt}} about {{topic}} (iter {{iteration}})",
            Some(env.clone()),
            Some(&scratch),
            Some("stdin={{prompt}}"),
            None,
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
        let cmd = build_node_command_line(
            &RunId::from("run-once"),
            &NodeId::from("writer"),
            3,
            Path::new("/tmp/ws"),
            &inputs,
            None,
            "fake-harness".to_owned(),
            &args,
            "Round {{iteration}}/{{max_iterations}} on {{topic}}: {{brief}}",
            None,
            None,
            None,
            Some(&static_vars),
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
}
