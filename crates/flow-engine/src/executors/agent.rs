use std::{
    collections::{BTreeMap, HashMap},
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

use super::LeaseTrackingWorktreeDriver;
use crate::project_rules::render_agent_main_prompt;

/// [`NodeExecutor`] for CLI harness-backed `Agent` (`NodeKind::Harness`) nodes.
pub struct AgentExecutor {
    worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
    asset_store: Arc<dyn AssetStore>,
    harness_adapter: Arc<dyn HarnessAdapter>,
    event_sink: Arc<dyn RunEventSink>,
    workspace_is_git: bool,
    workspace_git_head: Option<String>,
    node_output_subdirs: BTreeMap<NodeId, String>,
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
        }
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
            | NodeKind::Router { .. } => {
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

        let workdir = if let Some(sub) = output_subdir {
            let target = base_dir.join(sub);
            tokio::fs::create_dir_all(&target).await?;
            target
        } else {
            base_dir
        };

        let inputs_dir = scratch_dir.join(".flow-inputs");
        let mut materialized_inputs = Vec::new();
        for (port_id, value) in &req.inputs {
            match value {
                FlowValue::Asset(handle) => {
                    let dest_dir = inputs_dir.join(port_id.as_str());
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

        let command_line = build_node_command_line(
            &req.run_id,
            &node_id,
            iteration,
            &workdir,
            &req.inputs,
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
                let hidden_ref =
                    format!("refs/flows/{}/{}/iter_{}", req.run_id, node_id, iteration);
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
    let mut vars: HashMap<&str, String> = HashMap::new();

    if let Some(sv) = static_vars {
        for (key, value) in sv {
            vars.insert(key.as_str(), value.clone());
        }
    }

    for (port_id, value) in inputs {
        match value {
            FlowValue::Text(text) => {
                vars.insert(port_id.as_str(), text.clone());
            }
            FlowValue::Json(_)
            | FlowValue::Asset(_)
            | FlowValue::Workspace(_)
            | FlowValue::Skip => {}
        }
    }

    if let Some(FlowValue::Text(prompt_text)) = inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT))
    {
        vars.entry("brief").or_insert_with(|| prompt_text.clone());
        vars.entry("requirement")
            .or_insert_with(|| prompt_text.clone());
    }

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

    let mut rendered_prompt = render_agent_main_prompt(prompt_template, &vars);
    if rendered_prompt.is_empty()
        && let Some(input_prompt) = vars.get("prompt")
    {
        rendered_prompt = input_prompt.clone();
    }
    if let (Some(dir_str), Some((_, files))) = (inputs_dir_str.as_deref(), copied_inputs)
        && !rendered_prompt.contains(dir_str)
    {
        let paths = files
            .iter()
            .map(|path| path.to_string_lossy())
            .collect::<Vec<_>>()
            .join(", ");
        if !rendered_prompt.is_empty() && !rendered_prompt.ends_with('\n') {
            rendered_prompt.push('\n');
        }
        rendered_prompt.push_str("Input files: ");
        rendered_prompt.push_str(&paths);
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
    use super::*;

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
