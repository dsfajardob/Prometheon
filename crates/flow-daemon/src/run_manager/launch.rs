//! Run launch orchestration: workspace resolution, flow binding, runtime wiring, and task execution.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AssetStore, ContractError, EventStore,
    FieldValidationError, FlowGraph, FlowId, FlowTemplateId, FlowValue, HarnessAdapter,
    HarnessDescriptor, HarnessId, LogStream, NodeId, NodeKind, NodeRunStatus, OutputContract,
    OutputKind, Project, ProjectFlowBinding, RunEvent, RunEventSink, RunId, RunStatus, SessionId,
    StartRunResponse, ValidationDiagnostic, ValidationError, WorkspacePaths, WorktreeDriver,
    is_safe_relative_path,
    session_runtime::{CutRunReason, PermitBypassReason, SessionGuardLimits},
    traits::ExecutionPermitPool,
};
use flow_engine::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, ProjectAgentChanges,
    RunAgentChanges, RunFolder, ValidationContext,
    asset_worker::{AgentKind, agent_kind},
    bind_flow_config, bind_flow_graph,
    branch_gate::QueueWaits,
    coordinator::{CutRunProbe, PermitGatedHarness, RunCheckpoint, RunControls, RunEnd},
    executors::{NodeKindKey, SubFlowExecutor},
    project_rules::{BriefAttachment, attach_files_to_briefs},
    session_engine::slice_compiler::ExternalTalk,
    trial_flow, validate_authored_flow, validate_flow, validate_flow_diagnostics,
    validate_step_diagnostics,
};
use flow_git_cas::worktree::probe_git_workspace;
use futures_util::future::BoxFuture;
use tokio::sync::{RwLock, Semaphore, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::build_harness_overviews,
    agent_executor::{
        AgentExecutor, InvocationBridge, PlannedNode, ReworkMediaContext, SessionPromptContext,
        SessionRunContext, apply_art_direction, apply_multi_agent,
        apply_session_context_with_media, apply_talk_roster, grant_asset_tools,
        grant_question_asking, grant_step_app_tools, grant_talk_lines, plan_answer_only_peers,
        plan_nodes, planned_output_kinds, refresh_main_parts, resolve_planned_asset_generation,
        resolve_planned_vision, set_system_prompts, talk_lines,
    },
    code_executor::CodeExecutor,
    db::{WorkspaceDb, now_unix_ms},
    error::{DaemonError, Spec002ApiError},
    flow_configs::read_disabled_nodes_for_flow,
    node_review_gates::NodeReviewHook,
    plugin_context::{ContextNode, ContextRun, PluginHold, pinned_plugin_context},
    recovery::CasCutProbe,
    replay_db::RunKeying,
    run_art::{materialize_run_art_dirs, project_art_direction, run_has_asset_node},
    session_storage::run_docs_snapshot,
    trial_runs::{field_err, map_trial_bind_errors, start_trial_repo, store_trial_check},
    workspace_stores::{WorkspaceStore, is_blank_or_relative_path},
};

use super::{
    ActiveRunHandle, DoneGuard, PickUp, RunLaunch, RunManager, RunRegistry, Serial, StartRunError,
    events::DaemonEventSink,
    library_injection::{
        InjectionOutput, LibraryInjectionContext, NodeToolWiring, PluginRunScope,
        apply_local_model_server, apply_workspace_library_injection_boxed, node_permit_facts,
        place_output_paths, project_agent_overrides, read_project_agent_changes, run_folders,
    },
    lifecycle::sweep_leases_for_run,
    validation::{
        diagnostic_to_field_error, diagnostic_to_validation_error, is_legacy_unauthored_only_code,
        plain_config_disabled_ids, plain_graph_disabled_ids, plain_run_refusal,
        validate_run_workspace,
    },
};

struct RunMediaPrep {
    catalog: Option<flow_contracts::catalog::ModelCatalogOverridesFile>,
    rework: Option<ReworkMediaContext>,
    has_session_assets: bool,
}

/// Loads user catalog overrides and, for non-trial session runs, existing session catalog assets
/// plus open review comments for rework briefs. Boxed to keep `start_run`'s stack frame small.
fn prepare_run_media_context<'a>(
    data_dir: Option<&'a Path>,
    db: &'a WorkspaceDb,
    session: Option<&'a SessionRunContext>,
    is_trial: bool,
) -> BoxFuture<'a, RunMediaPrep> {
    Box::pin(async move {
        let catalog = match data_dir {
            Some(dir) => crate::catalog_routes::read_catalog(dir).await.ok(),
            None => None,
        };
        let Some(ctx) = session.filter(|_| !is_trial) else {
            return RunMediaPrep {
                catalog,
                rework: None,
                has_session_assets: false,
            };
        };
        let assets: Vec<flow_contracts::AssetCatalogRecord> = db
            .list_session_assets(&ctx.session_id, None, flow_contracts::ASSETS_IN_BRIEF_MAX)
            .await
            .map_or_else(|_| Vec::new(), |page| page.assets)
            .into_iter()
            .filter(|rec| {
                ctx.card
                    .as_ref()
                    .is_none_or(|c| rec.card_id.as_ref().is_none_or(|rc| rc == &c.id))
            })
            .collect();
        let has_session_assets = !assets.is_empty();
        let rework = if ctx.feedback.is_some() {
            let comments = if let Some(card) = ctx.card.as_ref() {
                db.list_review_comments(&ctx.session_id, &card.id)
                    .await
                    .unwrap_or_default()
            } else {
                let round = ctx.key_scope.as_ref().map_or(1, |k| k.round);
                let step = crate::sessions_db::CommentSubject::Step {
                    turn_id: &ctx.turn_id,
                    round,
                };
                db.list_review_comments(&ctx.session_id, step)
                    .await
                    .unwrap_or_default()
            };
            (!comments.is_empty() || assets.iter().any(|a| a.source_path.is_some())).then_some(
                ReworkMediaContext {
                    comments,
                    assets,
                    asset_generation: BTreeMap::new(),
                },
            )
        } else {
            None
        };
        RunMediaPrep {
            catalog,
            rework,
            has_session_assets,
        }
    })
}

/// The files the person attached at launch: a picture by its workspace CAS address, which the
/// node hands over as a read-only copy when it starts. The bytes decide, as in the upload: only
/// a stored PNG, JPEG, GIF or WebP is a picture, whatever kind the browser gave the file.
async fn launch_attachments(
    session: Option<&flow_contracts::Session>,
    assets: &dyn AssetStore,
) -> Vec<BriefAttachment> {
    let files = session.map_or(&[][..], crate::sessions_routes::attached_by_person);
    let mut attached = Vec::with_capacity(files.len());
    for file in files {
        let picture = match &file.hash {
            Some(hash)
                if crate::run_media::stored_picture_mime(assets, hash)
                    .await
                    .is_some() =>
            {
                Some(hash.clone())
            }
            Some(_) | None => None,
        };
        attached.push(BriefAttachment {
            name: file.name.clone(),
            picture,
        });
    }
    attached
}

/// Phase 1: resolves and validates the explicit workspace folder for any [`RunLaunch`] variant.
async fn resolve_launch_workspace(
    launch: &RunLaunch,
    data_dir: Option<&Path>,
) -> Result<WorkspacePaths, StartRunError> {
    const MULTI_WS_MSG: &str = "flow declares multiple distinct workspace folders; launch through a project to select the workspace root";
    const MISSING_WS_MSG: &str = "run requires an explicit workspace folder; none was provided";

    match launch {
        RunLaunch::Config { workspace_root, .. } => {
            validate_run_workspace(workspace_root, data_dir).await
        }
        RunLaunch::Trial {
            workspace_root,
            brief,
            ..
        } => {
            if brief.trim().is_empty() {
                return Err(StartRunError::Spec002(field_err(
                    "brief",
                    "required",
                    "Provide a non-empty trial brief",
                )));
            }
            validate_run_workspace(workspace_root, data_dir).await
        }
        RunLaunch::Graph {
            flow,
            workspace_root,
            ..
        } => {
            let ws_inputs: BTreeSet<&Path> = flow
                .nodes
                .iter()
                .filter_map(|node| {
                    if let NodeKind::Input {
                        value: FlowValue::Workspace(snap),
                    } = &node.kind
                    {
                        Some(snap.repo_root.as_path())
                    } else {
                        None
                    }
                })
                .collect();
            if let Some(raw_root) = workspace_root {
                let ws = validate_run_workspace(raw_root, data_dir).await?;
                for candidate in ws_inputs {
                    if !is_blank_or_relative_path(candidate)
                        && tokio::fs::canonicalize(candidate)
                            .await
                            .unwrap_or_else(|_| candidate.to_path_buf())
                            != ws.workspace_root
                    {
                        return Err(DaemonError::Unprocessable(MULTI_WS_MSG.to_owned()).into());
                    }
                }
                Ok(ws)
            } else {
                let mut resolved: Option<WorkspacePaths> = None;
                for candidate in ws_inputs {
                    let ws = validate_run_workspace(candidate, data_dir).await?;
                    if resolved
                        .as_ref()
                        .is_some_and(|prev| prev.workspace_root != ws.workspace_root)
                    {
                        return Err(DaemonError::Unprocessable(MULTI_WS_MSG.to_owned()).into());
                    }
                    resolved = Some(ws);
                }
                resolved.ok_or_else(|| DaemonError::Unprocessable(MISSING_WS_MSG.to_owned()).into())
            }
        }
    }
}

type TrialMeta = (AgentId, String, OutputContract);
type PluginOfferHandles = (crate::tool_service::PluginOfferGuard, Vec<PluginHold>);
type SubflowWiring = (
    Arc<crate::subflow_driver::RunSubFlows>,
    Option<flow_contracts::FlowContextSnapshot>,
    Option<String>,
);

struct BoundLaunchFlow {
    flow: FlowGraph,
    is_trial: bool,
    is_git_workspace: bool,
    workspace_git_head: Option<String>,
    project_ctx: Option<(Project, Vec<ProjectFlowBinding>)>,
    project_all: Option<AgentOverride>,
    project_rows: Vec<(AgentId, AgentOverride)>,
    agents_btree: BTreeMap<AgentId, AgentProfile>,
    node_overrides: BTreeMap<NodeId, AgentOverride>,
    trial_meta: Option<TrialMeta>,
    session: Option<Box<SessionRunContext>>,
    authored_session_flow: Option<Box<FlowGraph>>,
    plain_node_kinds: BTreeMap<NodeId, OutputKind>,
    node_output_subdirs: BTreeMap<NodeId, String>,
    run_folders: Vec<RunFolder>,
    inside_folders: Vec<(String, PathBuf)>,
    external_talk: ExternalTalk,
}

struct PreparedRunWiring {
    planned: BTreeMap<NodeId, PlannedNode>,
    answer_only_peers: BTreeMap<NodeId, PlannedNode>,
    talk: BTreeMap<NodeId, Vec<flow_engine::consultations::ResolvedTalkLine>>,
    injection: InjectionOutput,
    offers: PluginOfferHandles,
}

struct PreparedSessionRuntime {
    store: Arc<WorkspaceStore>,
    run_guard: crate::workspace_stores::ActiveWorkspaceRunGuard,
    db: WorkspaceDb,
    session_id: Option<SessionId>,
    top_session_id: Option<SessionId>,
    subflows: Option<SubflowWiring>,
    asset_store: Arc<crate::db::PersistingAssetStore>,
    check_assets: Arc<dyn AssetStore>,
    worktree_driver: Arc<dyn WorktreeDriver>,
    started_at_ms: u64,
    cancel: CancellationToken,
    pause_drain: CancellationToken,
    done_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
    active: Arc<AtomicBool>,
    queue_watch: Option<crate::concurrency_pool::RunQueueWatch>,
    permit_facts: BTreeMap<NodeId, flow_engine::coordinator::NodePermitFacts>,
    sink: Arc<DaemonEventSink>,
    controls: Option<RunControls>,
    review_hook: Option<Arc<NodeReviewHook>>,
    keying: Option<Arc<RunKeying>>,
    session_bridge: Option<crate::agent_executor::BridgeSession>,
    supports_vision: BTreeMap<NodeId, Option<bool>>,
    output_kinds: BTreeMap<NodeId, OutputKind>,
    run_art: Option<crate::run_art::RunArt>,
    run_docs: Option<crate::session_storage::RunDocs>,
    read_only_dirs: Vec<PathBuf>,
    clis: Vec<(HarnessId, AgentId)>,
}

struct RunExecutionTask {
    run_id: RunId,
    flow: FlowGraph,
    exec_workspace: WorkspacePaths,
    coordinator: FlowCoordinator,
    controls: Option<RunControls>,
    checkpoint: Option<RunCheckpoint>,
    cancel: CancellationToken,
    done_tx: watch::Sender<bool>,
    active: Arc<AtomicBool>,
    run_guard: crate::workspace_stores::ActiveWorkspaceRunGuard,
    run_docs: Option<crate::session_storage::RunDocs>,
    run_art: Option<crate::run_art::RunArt>,
    run_media_cleanup: crate::run_media::RunMediaCleanupGuard,
    queue_watch: Option<crate::concurrency_pool::RunQueueWatch>,
    sink: Arc<DaemonEventSink>,
    db: WorkspaceDb,
    worktree_driver: Arc<dyn WorktreeDriver>,
    check_assets: Arc<dyn AssetStore>,
    trial_exec: Option<crate::trial_runs::TrialExec>,
    offers: PluginOfferHandles,
    registry: Arc<RwLock<RunRegistry>>,
    stopping: Arc<AtomicBool>,
}

/// Executes a launched flow in its spawned background task, reconciles terminal status & trial
/// checks, sweeps worktree leases, and updates the run registry.
async fn execute_and_reconcile_run(task: RunExecutionTask) {
    let RunExecutionTask {
        run_id,
        flow,
        exec_workspace,
        coordinator,
        controls,
        checkpoint,
        cancel,
        done_tx,
        active,
        run_guard,
        run_docs,
        run_art,
        run_media_cleanup,
        queue_watch,
        sink,
        db,
        worktree_driver,
        check_assets,
        trial_exec,
        offers,
        registry,
        stopping,
    } = task;

    let _done_guard = DoneGuard { done_tx, active };
    let _run_guard = run_guard;
    let _run_docs = run_docs;
    let _queue_watch = queue_watch;
    let flusher_stop = CancellationToken::new();
    let flusher_handle = sink.spawn_coalesce_flusher(flusher_stop.clone());

    let exec_run_id = run_id.clone();
    let outcome = match &controls {
        None => {
            coordinator
                .execute_flow(exec_run_id, exec_workspace, flow, cancel)
                .await
        }
        Some(controls) => {
            let end = match &checkpoint {
                Some(from) => {
                    // The nodes it picks up from are this run's too, so a second
                    // interruption never runs them again.
                    for snapshot in from.completed.values() {
                        sink.reconcile_final_node(&run_id, snapshot).await;
                    }
                    coordinator
                        .execute_flow_from_checkpoint(
                            exec_run_id,
                            exec_workspace,
                            flow,
                            controls,
                            from,
                        )
                        .await
                }
                None => {
                    coordinator
                        .execute_session_run(exec_run_id, exec_workspace, flow, controls)
                        .await
                }
            };
            match end {
                Ok(RunEnd::Finished(report)) => Ok(report),
                Ok(RunEnd::Cut { mut cut_runs, .. }) => {
                    // The stopping daemon cut it, not the person: it resumes after the
                    // restart.
                    if stopping.load(Ordering::SeqCst) {
                        for cut in &mut cut_runs {
                            cut.cut_reason = CutRunReason::Shutdown;
                        }
                    }
                    for cut in &cut_runs {
                        if let Err(err) = db.save_cut_run(cut).await {
                            tracing::warn!(%run_id, error = %err, "a cut run was not kept");
                        }
                    }
                    Err(EngineError::Cancelled)
                }
                // A pause drained it: the nodes it finished are kept, so a resume
                // picks up from them.
                Ok(RunEnd::Drained { nodes, .. }) => {
                    let done = nodes.values().filter(|n| {
                        matches!(n.status, NodeRunStatus::Succeeded | NodeRunStatus::Skipped)
                    });
                    for snapshot in done {
                        sink.reconcile_final_node(&run_id, snapshot).await;
                    }
                    Err(EngineError::Cancelled)
                }
                Err(err) => Err(err),
            }
        }
    };

    drop(run_art);
    run_media_cleanup.finish().await;
    flusher_stop.cancel();
    let _ = flusher_handle.await;
    sink.flush_logs().await;

    let recorded_terminal_ts = sink.recorded_terminal_timestamp().await;
    let finished_at_ms = recorded_terminal_ts.unwrap_or_else(now_unix_ms);

    let failure_reason = sink.event_write_failure().map(str::to_owned);
    match outcome {
        Ok(report) => {
            for snapshot in report.nodes.values() {
                sink.reconcile_final_node(&run_id, snapshot).await;
            }
            let (status, err_msg) = match failure_reason.as_deref() {
                Some(reason) => (RunStatus::Failed, Some(reason)),
                None => (report.status, None),
            };
            if status == RunStatus::Succeeded
                && let Some(ref trial) = trial_exec
            {
                store_trial_check(&db, &run_id, trial, &report.nodes, check_assets.as_ref()).await;
            }
            let branches_opt = (trial_exec.is_none()
                && status == RunStatus::Succeeded
                && !report.result_branches.is_empty())
            .then_some(report.result_branches.as_slice());
            if let Err(err) = db
                .update_run_terminal(
                    &run_id,
                    status,
                    finished_at_ms,
                    report.total_tokens,
                    err_msg,
                    branches_opt,
                )
                .await
            {
                tracing::warn!(%run_id, error = %err, "failed to reconcile terminal run row");
            }
            if sink.take_deferred_succeeded() {
                sink.publish_event(RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status,
                    timestamp_unix_ms: finished_at_ms,
                    error: err_msg.map(str::to_owned),
                })
                .await;
            }
        }
        Err(err) => {
            let (status, err_msg) = match (failure_reason.as_deref(), err) {
                (Some(reason), _) => (RunStatus::Failed, Some(reason.to_owned())),
                (None, EngineError::Cancelled) => (RunStatus::Cancelled, None),
                (None, other) => (RunStatus::Failed, Some(other.to_string())),
            };
            if recorded_terminal_ts.is_none() {
                sink.emit(RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status,
                    timestamp_unix_ms: finished_at_ms,
                    error: err_msg,
                })
                .await;
            } else if let Some(reason) = failure_reason {
                let total_tokens = sink.total_tokens().await;
                if let Err(db_err) = db
                    .update_run_terminal(
                        &run_id,
                        RunStatus::Failed,
                        finished_at_ms,
                        total_tokens,
                        Some(&reason),
                        None,
                    )
                    .await
                {
                    tracing::warn!(%run_id, error = %db_err, "failed to mark run failed after event store error");
                }
            }
        }
    }

    sweep_leases_for_run(&db, worktree_driver.as_ref(), &run_id).await;
    drop(offers);

    let mut reg = registry.write().await;
    let handle = reg.handles.remove(&run_id);
    let unread = handle.filter(|h| !h.end_read.load(Ordering::SeqCst));
    if let Some(end) = unread.and_then(|h| h.attempt_end()) {
        reg.ended.insert(run_id, end);
    }
}

/// Borrowed workspace/project inputs shared across the launch-variant binders.
struct BindContext<'a> {
    workspace: &'a WorkspacePaths,
    project_ctx: Option<&'a (Project, Vec<ProjectFlowBinding>)>,
    disabled_nodes: &'a BTreeSet<NodeId>,
    project_changes: ProjectAgentChanges<'a>,
}

/// Borrowed store/workspace handles shared across session runtime setup stages.
struct RuntimeContext<'a> {
    workspace: &'a WorkspacePaths,
    data_dir: Option<&'a Path>,
    run_id: &'a RunId,
    store: &'a Arc<WorkspaceStore>,
    db: &'a WorkspaceDb,
}

/// Output of binding a `RunLaunch::Config` flow file.
struct BoundConfigFlow {
    flow: FlowGraph,
    agents_btree: BTreeMap<AgentId, AgentProfile>,
    plain_node_kinds: BTreeMap<NodeId, OutputKind>,
}

/// Output of binding a `RunLaunch::Graph` authored flow.
struct BoundGraphFlow {
    flow: FlowGraph,
    authored_session_flow: Option<Box<FlowGraph>>,
    plain_node_kinds: BTreeMap<NodeId, OutputKind>,
}

/// Outputs produced while wiring session/talk prompts, media catalog, and art direction.
struct SessionPromptOutputs {
    session_id: Option<SessionId>,
    subflow_round_and_report: Option<(u32, Option<String>)>,
    session_bridge: Option<crate::agent_executor::BridgeSession>,
    supports_vision: BTreeMap<NodeId, Option<bool>>,
    /// The output each planned node is checked for ([`planned_output_kinds`]).
    output_kinds: BTreeMap<NodeId, OutputKind>,
    run_art: Option<crate::run_art::RunArt>,
    art_dirs: Vec<PathBuf>,
}

async fn collect_disabled_nodes(
    workspace: &WorkspacePaths,
    launch: &RunLaunch,
    project_ctx: Option<&(Project, Vec<ProjectFlowBinding>)>,
    is_trial: bool,
) -> BTreeSet<NodeId> {
    let mut disabled_nodes = match launch {
        RunLaunch::Graph { flow, .. } => {
            read_disabled_nodes_for_flow(&workspace.settings_file, &flow.id).await
        }
        RunLaunch::Config { config, .. } => {
            read_disabled_nodes_for_flow(&workspace.settings_file, &config.flow_id).await
        }
        RunLaunch::Trial { .. } => BTreeSet::new(),
    };
    if !is_trial
        && let Some(proj_off) = project_ctx
            .and_then(|(proj, _)| proj.settings.as_ref())
            .and_then(|s| s.disabled_node_ids.as_ref())
    {
        disabled_nodes.extend(proj_off.iter().cloned());
    }
    disabled_nodes
}

fn collect_node_overrides(
    launch: &RunLaunch,
    plugin: Option<&flow_contracts::PluginRunRef>,
) -> BTreeMap<NodeId, AgentOverride> {
    match launch {
        RunLaunch::Graph { flow, .. } => flow
            .nodes
            .iter()
            .filter_map(|n| {
                let NodeKind::Agent {
                    overrides: Some(ov),
                    ..
                } = &n.kind
                else {
                    return None;
                };
                Some((n.id.clone(), ov.clone()))
            })
            .collect(),
        // The binder runs a flow file's agent with its node's overrides: the planned agent,
        // and so the environment chosen for it, follows them.
        RunLaunch::Config { config, .. } => (config.agents.iter())
            .filter_map(|a| Some((a.node_id.clone(), a.overrides.clone()?)))
            .collect(),
        // A plugin's trial run starts no sub-agents: the person confirmed its cost from an
        // estimate of its prompt alone. The same switch is set on the trial flow's own node
        // below, which the binder reads.
        RunLaunch::Trial { .. } if plugin.is_some() => BTreeMap::from([(
            NodeId::from(flow_engine::TRIAL_AGENT_NODE_ID),
            AgentOverride {
                sub_agents: Some(false),
                ..AgentOverride::default()
            },
        )]),
        RunLaunch::Trial { .. } => BTreeMap::new(),
    }
}

fn bypass_disabled_config_nodes(
    config: flow_contracts::FlowConfigFile,
    effective_disabled: &BTreeSet<NodeId>,
) -> Result<flow_contracts::FlowConfigFile, StartRunError> {
    use flow_contracts::FlowEngineBackend as _;
    let bad_cfg = |err: ContractError| {
        StartRunError::Spec002(Spec002ApiError::unprocessable(
            format!("Flow '{}' is not ready to run", config.name),
            vec![FieldValidationError {
                field: "flow".to_owned(),
                code: "invalid_flow_config".to_owned(),
                message: err.to_string(),
            }],
        ))
    };
    let compiled = flow_engine::TurnRoundFlowEngine
        .compile_config_to_graph(&config)
        .map_err(bad_cfg)?;
    let bypassed = flow_engine::bypass_disabled_nodes(&compiled, effective_disabled);
    let mut extracted = flow_engine::TurnRoundFlowEngine
        .extract_config_file(&bypassed, config.is_template)
        .map_err(bad_cfg)?;
    if extracted.agents.is_empty() && extracted.code_nodes.as_ref().is_none_or(Vec::is_empty) {
        return Err(StartRunError::Spec002(Spec002ApiError::unprocessable(
            format!("Flow '{}' has no enabled agents to run", config.name),
            vec![FieldValidationError {
                field: "agents".to_owned(),
                code: "no_enabled_agents".to_owned(),
                message: "At least one agent must remain enabled".to_owned(),
            }],
        )));
    }
    extracted.appetite = config.appetite;
    extracted.definition_version = config.definition_version;
    Ok(extracted)
}

fn finalize_bound_flow(
    flow: &mut FlowGraph,
    bind_ctx: &BindContext<'_>,
    workspace_git_head: Option<&str>,
    is_trial: bool,
    agents_btree: &BTreeMap<AgentId, AgentProfile>,
    inactive: &BTreeMap<AgentId, flow_contracts::PluginId>,
    external_talk: &mut ExternalTalk,
) -> Result<BTreeMap<NodeId, String>, StartRunError> {
    // An agent of a plugin that is not on any more (or whose files changed) does not run.
    let off_plugin_fields: Vec<FieldValidationError> = (flow.nodes.iter())
        .filter_map(|node| {
            let NodeKind::Harness {
                agent_id: Some(aid),
                ..
            } = &node.kind
            else {
                return None;
            };
            inactive.get(aid).map(|plugin_name| FieldValidationError {
                field: format!("nodes.{}", node.id),
                code: "plugin_not_on".to_owned(),
                message: format!(
                    "The agent '{aid}' comes from the plugin '{plugin_name}', which is not on. Turn the plugin on or choose another agent."
                ),
            })
        })
        .collect();
    if let Some(first) = off_plugin_fields.first() {
        return Err(StartRunError::Spec002(Spec002ApiError::unprocessable(
            first.message.clone(),
            off_plugin_fields,
        )));
    }
    external_talk.peers.retain(|p| {
        p.agent_id
            .as_ref()
            .is_some_and(|aid| !inactive.contains_key(aid))
    });

    for node in &mut flow.nodes {
        if let NodeKind::Input {
            value: FlowValue::Workspace(snap),
        } = &mut node.kind
        {
            snap.repo_root
                .clone_from(&bind_ctx.workspace.workspace_root);
            if let Some(head_sha) = workspace_git_head
                && (snap.commit_sha.trim().is_empty() || snap.commit_sha.trim() == "HEAD")
            {
                head_sha.clone_into(&mut snap.commit_sha);
            }
        }
    }

    let mut node_output_subdirs = BTreeMap::new();
    if !is_trial
        && let Some(sub) = bind_ctx
            .project_ctx
            .map(|(project, _)| project.asset_output_subdir.trim())
            .filter(|sub| is_safe_relative_path(sub))
    {
        for node in &flow.nodes {
            if let NodeKind::Harness {
                agent_id: Some(id), ..
            } = &node.kind
                && agents_btree.get(id).is_some_and(|p| {
                    // An asset worker names its own folder (`output_path`): never nested.
                    p.output_contract.kind() == OutputKind::Asset
                        && agent_kind(&p.runtime) != AgentKind::AssetWorker
                })
            {
                node_output_subdirs.insert(node.id.clone(), sub.to_owned());
            }
        }
    }
    Ok(node_output_subdirs)
}

fn index_agents(agents_list: Vec<AgentProfile>) -> BTreeMap<AgentId, AgentProfile> {
    agents_list.into_iter().map(|p| (p.id.clone(), p)).collect()
}

async fn build_sink_and_controls(
    rt: &RuntimeContext<'_>,
    bound: &mut BoundLaunchFlow,
    wiring: &mut PreparedRunWiring,
    started_at_ms: u64,
    cancel: &CancellationToken,
    pause_drain: &CancellationToken,
) -> (
    Arc<DaemonEventSink>,
    Option<RunControls>,
    Option<Arc<NodeReviewHook>>,
) {
    let session_id = bound.session.as_ref().map(|ctx| ctx.session_id.clone());
    let mut sink_val = DaemonEventSink::new(
        rt.run_id.clone(),
        session_id,
        &bound.flow,
        rt.db.clone(),
        cancel.clone(),
    );
    if let Some(c) = &bound.session {
        let cid = c.card.as_ref().map(|k| k.id.clone());
        let bodies = flow_engine::loop_body_nodes_map(&bound.flow);
        sink_val.session_unit = Some((c.turn_id.clone(), cid, bound.flow.clone(), bodies));
    }
    let sink = Arc::new(sink_val);
    for (node_id, text) in std::mem::take(&mut wiring.injection.plugin_notes) {
        let event = RunEvent::NodeLogChunk {
            run_id: rt.run_id.clone(),
            node_id,
            stream: LogStream::System,
            text,
            timestamp_unix_ms: started_at_ms,
        };
        sink.emit(event).await;
    }
    // A session's step run can be cut by stop now: the nodes it cuts are kept to resume.
    let controls = bound.session.as_ref().map(|ctx| RunControls {
        session_id: ctx.session_id.clone(),
        stop_now: cancel.clone(),
        pause_drain: pause_drain.clone(),
        guard_limits: SessionGuardLimits::default(),
        cut_probe: Some(Arc::new(CasCutProbe {
            store: Arc::clone(rt.store),
        }) as Arc<dyn CutRunProbe>),
        breakpoints: (ctx.breakpoints.as_ref())
            .map(|b| b.for_run(rt.run_id, (pause_drain.clone(), cancel.clone()))),
    });
    set_system_prompts(&mut wiring.planned, &wiring.injection.composed_prompts);
    for (id, parts) in std::mem::take(&mut wiring.injection.consult_prompts) {
        if let Some(node) = wiring.planned.get_mut(&id) {
            node.consult_system_parts = Some(parts);
        }
    }
    for (id, servers) in std::mem::take(&mut wiring.injection.mcp) {
        if let Some(node) = wiring.planned.get_mut(&id) {
            node.mcp_servers = servers;
        }
    }
    // A session step run's human review nodes wait at a gate the person decides.
    let review_hook = bound.session.as_deref_mut().map(|ctx| {
        Arc::new(NodeReviewHook {
            store: Arc::clone(rt.store),
            session_id: ctx.session_id.clone(),
            turn_id: ctx.turn_id.clone(),
            card_id: ctx.card.as_ref().map(|c| c.id.clone()),
            labels: (bound.flow.nodes.iter())
                .map(|n| (n.id.clone(), n.label.clone()))
                .collect(),
            no_send_back: std::mem::take(&mut ctx.no_send_back),
            resume: std::mem::take(&mut ctx.resume),
        })
    });
    (sink, controls, review_hook)
}

async fn collect_read_only_dirs(
    workspace: &WorkspacePaths,
    run_id: &RunId,
    project: Option<&Project>,
    session_bridge: Option<&crate::agent_executor::BridgeSession>,
    handover_session: Option<&SessionId>,
    art_dirs: Vec<PathBuf>,
) -> (Option<crate::session_storage::RunDocs>, Vec<PathBuf>) {
    let mut read_only_dirs: Vec<PathBuf> = Vec::new();
    let push_unique = |dirs: &mut Vec<PathBuf>, dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    // The project's read-only folders, as stored and as the system resolves them (on macOS
    // `/tmp` is `/private/tmp`); a folder that is missing is passed as stored.
    let read_only = (project.iter().flat_map(|p| &p.linked_folders))
        .filter(|f| f.access == flow_contracts::FolderAccessMode::ReadOnly);
    for folder in read_only {
        if !read_only_dirs.contains(&folder.path) {
            read_only_dirs.push(folder.path.clone());
        }
        if let Ok(canonical) = tokio::fs::canonicalize(&folder.path).await {
            push_unique(&mut read_only_dirs, canonical);
        }
    }
    // A session step reads its session's documents from a fresh copy (as stored and as the
    // system resolves it), removed when the run ends; whatever it writes there is dropped.
    let run_docs = match session_bridge {
        Some(bridge) => run_docs_snapshot(workspace, &bridge.session_id, run_id).await,
        None => None,
    };
    if let Some(docs) = &run_docs {
        read_only_dirs.push(docs.dir.clone());
        if let Ok(canonical) = tokio::fs::canonicalize(&docs.dir).await {
            read_only_dirs.push(canonical);
        }
    }
    // A run of a session's tree reads what its sessions inside handed over beside the code.
    if let Some(top) = handover_session {
        for dir in crate::handover_assets::tree_handover_read_only(workspace, top).await {
            push_unique(&mut read_only_dirs, dir);
        }
    }
    for dir in art_dirs {
        push_unique(&mut read_only_dirs, dir);
    }
    (run_docs, read_only_dirs)
}

impl RunManager {
    /// Single entry point starting any flow run: validates the workspace, validates the flow,
    /// resolves any project belonging to that workspace root, binds agent nodes once using cached
    /// CLI provider binaries, and then opens the workspace store and spawns [`FlowCoordinator`].
    pub async fn start_run(&self, launch: RunLaunch) -> Result<StartRunResponse, StartRunError> {
        // Boxed: a caller's future holds a pointer, not the whole start of a run.
        Box::pin(self.start_run_from(launch, None, None, ExternalTalk::default())).await
    }

    /// [`Self::start_run`]; a session step run with `checkpoint` picks up from the run it
    /// replaces: its finished nodes are not run again and its cut nodes continue their work.
    /// In a Git workspace its node worktrees are leased from `base` (the head of the session's
    /// card or session branch) instead of the checkout's `HEAD` when it is given.
    /// `external_talk` carries talk lines and answer-only peers outside the slice graph.
    pub async fn start_run_from(
        &self,
        launch: RunLaunch,
        checkpoint: Option<RunCheckpoint>,
        base: Option<String>,
        external_talk: ExternalTalk,
    ) -> Result<StartRunResponse, StartRunError> {
        let from = checkpoint.map_or(PickUp::Start, PickUp::Cut);
        let started = self.start_run_picking_up(launch, from, base, external_talk);
        Ok(Box::pin(started).await?.0)
    }

    /// [`Self::start_run_picking_up`], built and boxed in its own frame: a session driver's
    /// start of a run is on its deepest call chain and keeps only a pointer (a debug build keeps
    /// every future it builds in its frame).
    pub fn start_run_picking_up_boxed(
        &self,
        launch: RunLaunch,
        from: PickUp,
        base: Option<String>,
        external_talk: ExternalTalk,
    ) -> BoxFuture<'_, Result<(StartRunResponse, Vec<NodeId>), StartRunError>> {
        Box::pin(self.start_launch(launch, from, base, external_talk, None))
    }

    /// [`Self::start_run_from`], picking up as `from` says, with the nodes a retry after a plain
    /// failure took from their records ([`PickUp::AfterFailure`]; none otherwise).
    pub async fn start_run_picking_up(
        &self,
        launch: RunLaunch,
        from: PickUp,
        base: Option<String>,
        external_talk: ExternalTalk,
    ) -> Result<(StartRunResponse, Vec<NodeId>), StartRunError> {
        self.start_run_picking_up_boxed(launch, from, base, external_talk)
            .await
    }

    /// Starts one run of a plugin's batch (D-093): a trial run of `launch` (a
    /// [`RunLaunch::Trial`] without `lab` or `review`) that takes a place from the run pool like
    /// any run, starts no sub-agents (the user confirmed its count, and a sub-agent would be a CLI
    /// start nobody confirmed), and is marked with its plugin, batch and key
    /// (`TrialRunSummary::plugin`).
    pub async fn start_plugin_trial(
        &self,
        launch: RunLaunch,
        plugin: flow_contracts::PluginRunRef,
    ) -> Result<StartRunResponse, StartRunError> {
        let started = self.start_launch(
            launch,
            PickUp::Start,
            None,
            ExternalTalk::default(),
            Some(plugin),
        );
        Ok(Box::pin(started).await?.0)
    }

    /// Phase 2: binds any [`RunLaunch`] variant into a validated [`FlowGraph`], enforces off-plugin
    /// guards, rewrites workspace input snapshots, and computes output subdirs & extra Git folders.
    async fn bind_launch_flow(
        &self,
        workspace: &WorkspacePaths,
        data_dir: Option<&Path>,
        launch: RunLaunch,
        base: Option<String>,
        mut external_talk: ExternalTalk,
        plugin: Option<&flow_contracts::PluginRunRef>,
    ) -> Result<BoundLaunchFlow, StartRunError> {
        let is_trial = matches!(&launch, RunLaunch::Trial { .. });
        let git_workspace = if is_trial {
            None
        } else {
            probe_git_workspace(&workspace.workspace_root).await
        };
        let is_git_workspace = git_workspace.is_some();
        let workspace_git_head = git_workspace.map(|info| base.unwrap_or(info.head_commit));
        let (agents_list, project_ctx) = self
            .resolve_workspace_project(&workspace.workspace_root, true)
            .await?;
        let disabled_nodes =
            collect_disabled_nodes(workspace, &launch, project_ctx.as_ref(), is_trial).await;
        if let Some(why) = plain_run_refusal(&launch, &disabled_nodes) {
            return Err(DaemonError::Unprocessable(why).into());
        }
        // What the project changes in its agents lies over each node's own change; a trial runs
        // the agent as it is saved.
        let (project_all, project_rows) = if is_trial {
            (None, Vec::new())
        } else {
            read_project_agent_changes(&workspace.settings_file).await
        };
        let project_changes = ProjectAgentChanges {
            all_agents: project_all.as_ref(),
            by_agent: &project_rows,
        };
        let inactive = match data_dir {
            Some(dir) => crate::plugin_definitions::inactive_agent_ids(dir, &agents_list).await,
            None => BTreeMap::new(),
        };
        let detections = self.detection_cache.get().await;
        let node_overrides = collect_node_overrides(&launch, plugin);

        let bind_ctx = BindContext {
            workspace,
            project_ctx: project_ctx.as_ref(),
            disabled_nodes: &disabled_nodes,
            project_changes,
        };
        let mut trial_meta = None;
        let mut session = None;
        let mut authored_session_flow = None;
        let mut plain_node_kinds = BTreeMap::new();
        let (mut flow, agents_btree) = match launch {
            RunLaunch::Config {
                config,
                workspace_root: _,
                brief,
            } => {
                let BoundConfigFlow {
                    flow,
                    agents_btree,
                    plain_node_kinds: kinds,
                } = self.bind_config_launch(*config, &bind_ctx, agents_list, detections, &brief)?;
                plain_node_kinds = kinds;
                (flow, agents_btree)
            }
            RunLaunch::Graph {
                flow,
                workspace_root: _,
                session: launched_for,
            } => {
                let agents_btree = index_agents(agents_list);
                session = launched_for;
                let BoundGraphFlow {
                    flow,
                    authored_session_flow: authored,
                    plain_node_kinds: kinds,
                } = self.bind_graph_launch(
                    *flow,
                    &bind_ctx,
                    &agents_btree,
                    &detections,
                    session.as_deref(),
                    &mut external_talk,
                )?;
                authored_session_flow = authored;
                plain_node_kinds = kinds;
                (flow, agents_btree)
            }
            RunLaunch::Trial {
                agent_id,
                workspace_root: _,
                brief,
                agent,
            } => {
                let mut agents_btree = index_agents(agents_list);
                let (bound, meta) = self.bind_trial_launch(
                    (agent_id, brief, agent),
                    workspace,
                    &mut agents_btree,
                    &detections,
                    plugin,
                )?;
                trial_meta = Some(meta);
                (bound, agents_btree)
            }
        };

        let node_output_subdirs = finalize_bound_flow(
            &mut flow,
            &bind_ctx,
            workspace_git_head.as_deref(),
            is_trial,
            &agents_btree,
            &inactive,
            &mut external_talk,
        )?;

        // The project's other writable Git folders: each node works on them in run worktrees,
        // or inside its own worktree for a folder its own branch holds.
        let (run_folders, inside_folders) = match project_ctx.as_ref().filter(|_| !is_trial) {
            Some((project, _)) => {
                let bases = session.as_ref().map(|c| &c.folder_bases);
                run_folders(project, &workspace.workspace_root, bases).await
            }
            None => (Vec::new(), Vec::new()),
        };

        validate_flow(&flow).map_err(DaemonError::Validation)?;

        Ok(BoundLaunchFlow {
            flow,
            is_trial,
            is_git_workspace,
            workspace_git_head,
            project_ctx,
            project_all,
            project_rows,
            agents_btree,
            node_overrides,
            trial_meta,
            session,
            authored_session_flow,
            plain_node_kinds,
            node_output_subdirs,
            run_folders,
            inside_folders,
            external_talk,
        })
    }

    fn bind_config_launch(
        &self,
        config: flow_contracts::FlowConfigFile,
        bind_ctx: &BindContext<'_>,
        agents_list: Vec<AgentProfile>,
        detections: Vec<flow_contracts::HarnessDetection>,
        brief: &str,
    ) -> Result<BoundConfigFlow, StartRunError> {
        let Some((project, bindings)) = bind_ctx.project_ctx else {
            return Err(DaemonError::NotFound(format!(
                "project for workspace '{}' not found",
                bind_ctx.workspace.workspace_root.display()
            ))
            .into());
        };
        let template_id = FlowTemplateId::new(config.flow_id.as_str());
        let fallback_binding;
        let binding =
            if let Some(found) = bindings.iter().find(|b| b.flow_template_id == template_id) {
                found
            } else {
                fallback_binding = ProjectFlowBinding {
                    project_id: project.id.clone(),
                    flow_template_id: template_id,
                    slot_assignments: HashMap::new(),
                    updated_at_utc_ms: project.updated_at_utc_ms,
                };
                &fallback_binding
            };
        // Move profiles into HashMap for bind_flow_config, then into BTreeMap — zero profile clones.
        let agents_hash: HashMap<AgentId, AgentProfile> =
            agents_list.into_iter().map(|p| (p.id.clone(), p)).collect();
        let harnesses = build_harness_overviews(self.harness_registry.descriptors(), detections);
        let effective_disabled = plain_config_disabled_ids(&config, bind_ctx.disabled_nodes);
        let effective_config = if effective_disabled.is_empty() {
            config
        } else {
            bypass_disabled_config_nodes(config, &effective_disabled)?
        };
        let mut bound = bind_flow_config(
            &effective_config,
            binding,
            &agents_hash,
            &harnesses,
            self.harness_registry.as_ref(),
            project,
            brief,
            RunAgentChanges {
                project: bind_ctx.project_changes,
                session: None,
            },
        )
        .map_err(|fields| {
            StartRunError::Spec002(Spec002ApiError::unprocessable(
                format!("Flow '{}' is not ready to run", effective_config.name),
                fields,
            ))
        })?;
        bound.id = FlowId::from(format!("{}_{}", effective_config.flow_id, project.id));
        let plain_node_kinds = effective_config
            .agents
            .into_iter()
            .filter_map(|a| {
                let task_kind = a.turn_id.as_ref().and_then(|tid| {
                    a.turn_tasks
                        .as_deref()?
                        .iter()
                        .find(|t| &t.turn_id == tid)?
                        .output_kind
                });
                Some((a.node_id, task_kind.or(a.output_kind)?))
            })
            .collect();
        let agents_btree: BTreeMap<AgentId, AgentProfile> = agents_hash.into_iter().collect();
        Ok(BoundConfigFlow {
            flow: bound,
            agents_btree,
            plain_node_kinds,
        })
    }

    fn bind_graph_launch(
        &self,
        mut flow: FlowGraph,
        bind_ctx: &BindContext<'_>,
        agents_btree: &BTreeMap<AgentId, AgentProfile>,
        detections: &[flow_contracts::HarnessDetection],
        session: Option<&SessionRunContext>,
        external_talk: &mut ExternalTalk,
    ) -> Result<BoundGraphFlow, StartRunError> {
        validate_authored_flow(&flow).map_err(DaemonError::Validation)?;
        let project = bind_ctx.project_ctx.map(|(proj, _)| proj);
        let binding = bind_ctx.project_ctx.and_then(|(_, bindings)| {
            flow_engine::project_rules::apply_slot_assignments(&mut flow, bindings)
        });
        if let Some(b) = binding {
            for peer in &mut external_talk.peers {
                if let Some(assigned) = b.slot_assignments.get(peer.node_id.as_str()) {
                    peer.agent_id = Some(assigned.clone());
                }
            }
        }
        let harnesses: BTreeMap<HarnessId, HarnessDescriptor> = self
            .harness_registry
            .descriptors()
            .into_iter()
            .map(|desc| (desc.harness_id.clone(), desc))
            .collect();
        let installed_harnesses: BTreeSet<HarnessId> = detections
            .iter()
            .filter(|det| det.installed)
            .map(|det| det.harness_id.clone())
            .collect();
        let ctx = ValidationContext {
            agents: agents_btree,
            harnesses: &harnesses,
            installed_harnesses: &installed_harnesses,
            disabled_nodes: bind_ctx.disabled_nodes,
        };
        // A session step's slice reads the nodes of its earlier steps by name.
        let diag = match session.and_then(|s| s.session_flow.as_deref()) {
            Some(whole) => validate_step_diagnostics(&flow, whole, &ctx),
            None => validate_flow_diagnostics(&flow, &ctx),
        };
        let has_ui_meta = flow.ui_meta.is_some();
        let raw_blocking: Vec<ValidationDiagnostic> = diag
            .errors
            .into_iter()
            .filter(|err| has_ui_meta || !is_legacy_unauthored_only_code(&err.code))
            .collect();
        if !raw_blocking.is_empty() {
            let validation_errors: Vec<ValidationError> = raw_blocking
                .iter()
                .filter_map(|d| diagnostic_to_validation_error(d, &flow))
                .collect();
            let fields: Vec<FieldValidationError> = raw_blocking
                .into_iter()
                .map(diagnostic_to_field_error)
                .collect();
            return Err(StartRunError::Diagnostics {
                validation_errors,
                fields,
            });
        }
        let mut authored_session_flow = None;
        let mut plain_node_kinds = BTreeMap::new();
        if session.is_some() {
            authored_session_flow = Some(Box::new(flow.clone()));
        } else {
            let effective_disabled = plain_graph_disabled_ids(&flow, bind_ctx.disabled_nodes);
            if !effective_disabled.is_empty() {
                flow = flow_engine::bypass_disabled_nodes(&flow, &effective_disabled);
            }
            plain_node_kinds = crate::agent_executor::node_kinds(&flow);
        }
        let bound = bind_flow_graph(
            flow,
            &bind_ctx.workspace.workspace_root,
            project,
            binding,
            agents_btree,
            detections,
            self.harness_registry.as_ref(),
            None,
            RunAgentChanges {
                project: bind_ctx.project_changes,
                session: session.map(|c| &c.node_overrides),
            },
        )
        .map_err(DaemonError::Validation)?;
        Ok(BoundGraphFlow {
            flow: bound,
            authored_session_flow,
            plain_node_kinds,
        })
    }

    fn bind_trial_launch(
        &self,
        (agent_id, brief, agent): (AgentId, String, Option<Box<AgentProfile>>),
        workspace: &WorkspacePaths,
        agents_btree: &mut BTreeMap<AgentId, AgentProfile>,
        detections: &[flow_contracts::HarnessDetection],
        plugin: Option<&flow_contracts::PluginRunRef>,
    ) -> Result<(FlowGraph, TrialMeta), StartRunError> {
        if let Some(agent) = agent {
            agents_btree.insert(agent_id.clone(), *agent);
        }
        let mut authored = trial_flow(&agent_id, &brief);
        // A plugin's trial run keeps sub-agents off so it stays within its tool limits.
        let no_sub_agents = plugin.is_some();
        for node in &mut authored.nodes {
            if let (true, NodeKind::Agent { overrides, .. }) = (no_sub_agents, &mut node.kind) {
                overrides.get_or_insert_default().sub_agents = Some(false);
            }
        }
        validate_authored_flow(&authored).map_err(DaemonError::Validation)?;
        let bound = bind_flow_graph(
            authored,
            &workspace.workspace_root,
            None,
            None,
            agents_btree,
            detections,
            self.harness_registry.as_ref(),
            None,
            RunAgentChanges::default(),
        )
        .map_err(map_trial_bind_errors)?;
        let contract = agents_btree
            .get(&agent_id)
            .map_or(OutputContract::Any, |p| p.output_contract.clone());
        Ok((bound, (agent_id, brief, contract)))
    }

    /// Phase 3: plans nodes & answer-only peers, wires talk/asset/step/question tool grants,
    /// runs workspace library & plugin injection, and configures local model servers.
    async fn prepare_run_wiring(
        &self,
        workspace: &WorkspacePaths,
        data_dir: Option<&Path>,
        run_id: &RunId,
        bound: &mut BoundLaunchFlow,
    ) -> Result<PreparedRunWiring, StartRunError> {
        let project_changes = ProjectAgentChanges {
            all_agents: bound.project_all.as_ref(),
            by_agent: &bound.project_rows,
        };
        let changes = RunAgentChanges {
            project: project_changes,
            session: bound.session.as_ref().map(|c| &c.node_overrides),
        };
        // A node whose layers give its CLI a model of another CLI does not start.
        let harnesses = flow_engine::descriptors_by_id(self.harness_registry.as_ref());
        let refused = flow_engine::models_of_other_clis(
            &bound.flow,
            &bound.agents_btree,
            &harnesses,
            |nid, aid| changes.layers(nid, Some(aid), bound.node_overrides.get(nid)),
        );
        if !refused.is_empty() {
            return Err(StartRunError::Diagnostics {
                validation_errors: Vec::new(),
                fields: refused,
            });
        }
        let mut planned = plan_nodes(
            &bound.flow,
            &bound.agents_btree,
            &bound.node_overrides,
            self.harness_registry.as_ref(),
            changes,
        );
        let project_ov = project_agent_overrides(&workspace.settings_file, &planned).await;
        place_output_paths(
            &mut planned,
            &bound.node_overrides,
            &project_ov,
            bound.session.as_ref().map(|c| &c.node_overrides),
        )?;
        let mut answer_only_peers = if bound.is_trial {
            BTreeMap::new()
        } else {
            plan_answer_only_peers(
                &bound.external_talk.peers,
                &bound.agents_btree,
                self.harness_registry.as_ref(),
                changes,
            )
        };
        // Talk lines grant their tools before the command lines are built; a trial run has none.
        let mut talk = if bound.is_trial {
            BTreeMap::new()
        } else {
            talk_lines(
                &bound.flow,
                &planned,
                &bound.external_talk.lines,
                &answer_only_peers,
            )
        };
        grant_talk_lines(&mut planned, &answer_only_peers, &mut talk);
        if !bound.is_trial {
            grant_asset_tools(&mut bound.flow, &mut planned, bound.session.is_some());
        }
        grant_step_app_tools(&bound.flow, &mut planned);
        let question_parts = Box::new(match bound.authored_session_flow.take() {
            Some(authored) => {
                let ui = authored.ui_meta.as_ref();
                let flow_policy = ui.and_then(|m| m.question_policy);
                // A peer that only answers never asks; where agents of the flow do, it hands
                // open points on to them instead of settling them (night-20261230 #24).
                let steps = ui.map_or(&[][..], |m| m.turns.as_slice());
                let peer_part = if (steps.iter())
                    .any(|step| flow_engine::step_asks_the_person(&authored, step))
                {
                    flow_engine::question_instructions_others_ask()
                } else {
                    flow_engine::question_instructions(
                        flow_engine::effective_question_policy(flow_policy, None),
                        false,
                    )
                };
                for peer in answer_only_peers.values_mut() {
                    peer.prompt.system_parts.push(peer_part.clone());
                    if peer.snapshot.system_prompt.trim().is_empty() {
                        peer.snapshot.system_prompt.clone_from(&peer_part.content);
                    } else {
                        peer.snapshot.system_prompt =
                            format!("{}\n\n{}", peer.snapshot.system_prompt, peer_part.content);
                    }
                }
                grant_question_asking(&authored, &mut planned)
            }
            None => BTreeMap::new(),
        });
        let mut injection = if bound.is_trial {
            InjectionOutput::default()
        } else {
            apply_workspace_library_injection_boxed(
                &mut bound.flow,
                LibraryInjectionContext {
                    workspace,
                    data_dir,
                    run_id,
                    agents: &bound.agents_btree,
                    node_overrides: &bound.node_overrides,
                    project: bound.project_ctx.as_ref().map(|(proj, _)| proj),
                    harness_registry: self.harness_registry.as_ref(),
                    tools: NodeToolWiring {
                        planned: &planned,
                        question_parts: &question_parts,
                        endpoint: &self.invocation_runner.endpoint,
                        helper: &self.invocation_runner.helper,
                        plugins: &self.invocation_runner.tools.plugin_offers,
                        inflight: &self.invocation_runner.tools.plugin_inflight,
                    },
                    scope: PluginRunScope {
                        session: bound.session.as_ref().map(|c| (&c.session_id, &c.turn_id)),
                        changes,
                        is_git_workspace: bound.is_git_workspace,
                        folders: (&bound.run_folders, &bound.inside_folders),
                    },
                },
            )
            .await
        };
        drop(question_parts);
        // The plugins offered to its nodes end with the run, or here on an early return.
        let svc = &self.invocation_runner.tools;
        let offers = (
            crate::tool_service::PluginOfferGuard {
                offers: Arc::clone(&svc.plugin_offers),
                run: run_id.clone(),
            },
            // The plugins this run uses stay held (no uninstall under it) until it ends.
            std::mem::take(&mut injection.plugin_holds),
        );
        if let Some(dir) = data_dir {
            apply_local_model_server(
                &mut bound.flow,
                workspace,
                dir,
                run_id,
                &bound.agents_btree,
                (&bound.node_overrides, changes),
                self.harness_registry.as_ref(),
            )
            .await?;
        }

        Ok(PreparedRunWiring {
            planned,
            answer_only_peers,
            talk,
            injection,
            offers,
        })
    }

    /// Phase 4: opens the workspace store, builds the event sink, controls, review hooks, keying,
    /// pinned context, media/art direction, and read-only folder snapshots.
    async fn prepare_session_runtime(
        &self,
        workspace: &WorkspacePaths,
        data_dir: Option<&Path>,
        run_id: &RunId,
        bound: &mut BoundLaunchFlow,
        wiring: &mut PreparedRunWiring,
    ) -> Result<PreparedSessionRuntime, StartRunError> {
        let (store, run_guard) = self
            .workspaces
            .open_for_run(&workspace.workspace_root, run_id.clone())
            .await
            .map_err(|err| StartRunError::WorkspaceOpen(workspace.workspace_root.clone(), err))?;
        let db = store.db().clone();
        let session_row = match bound.session.as_deref() {
            Some(ctx) => db.get_session(&ctx.session_id, None).await?,
            None => None,
        };
        // The files the person attached at launch, named in every brief (SHELL-01).
        let attached = launch_attachments(session_row.as_ref(), store.asset_store().as_ref()).await;
        // A child session's agents wait in line with the rest of its tree.
        let top_session_id = session_row
            .and_then(|s| s.child_of)
            .map(|link| link.top_session_id);
        let asset_store: Arc<crate::db::PersistingAssetStore> = match bound.session.as_deref() {
            Some(c) => Arc::new(store.asset_store().without_on_saved().with_artifact_events(
                crate::db::ArtifactEventScope {
                    session_id: c.session_id.clone(),
                    run_id: Some(run_id.clone()),
                    turn_id: c.turn_id.clone(),
                    card_id: c.card.as_ref().map(|k| k.id.clone()),
                    invocation_id: None,
                    iteration: 1,
                },
            )),
            None => Arc::clone(store.asset_store()),
        };
        let check_assets: Arc<dyn AssetStore> = Arc::clone(&asset_store) as Arc<dyn AssetStore>;
        let worktree_driver = Arc::clone(store.worktree_driver());

        let started_at_ms = now_unix_ms();
        let cancel = CancellationToken::new();
        let pause_drain = CancellationToken::new();
        let (done_tx, done_rx) = watch::channel(false);
        let active = Arc::new(AtomicBool::new(true));

        let queue_watch = bound.session.as_deref().map(|ctx| {
            let events = Arc::clone(db.event_store()) as Arc<dyn EventStore>;
            self.permits
                .watch_run(run_id.clone(), ctx.session_id.clone(), events)
        });
        let permit_facts = node_permit_facts(
            &wiring.planned,
            std::mem::take(&mut wiring.injection.one_at_a_time),
        );
        let rt = RuntimeContext {
            workspace,
            data_dir,
            run_id,
            store: &store,
            db: &db,
        };
        let (sink, controls, review_hook) =
            build_sink_and_controls(&rt, bound, wiring, started_at_ms, &cancel, &pause_drain).await;
        // A session unit's agent and code nodes run under their run keys; any other run does not.
        let start_commit = bound.workspace_git_head.as_deref();
        let keying =
            (bound.session.as_deref()).and_then(|ctx| RunKeying::of(&db, ctx, start_commit));
        let pinned = self.resolve_pinned_context(&rt, bound, &cancel).await?;

        let SessionPromptOutputs {
            session_id,
            subflow_round_and_report,
            session_bridge,
            supports_vision,
            output_kinds,
            run_art,
            art_dirs,
        } = self
            .apply_session_and_media_prompts(&rt, bound, wiring, &attached, &pinned)
            .await?;
        let subflows = self
            .build_subflow_wiring(
                workspace,
                &db,
                bound,
                session_id.as_ref(),
                subflow_round_and_report,
            )
            .await;

        let project = bound.project_ctx.as_ref().map(|(proj, _)| proj);
        let (run_docs, read_only_dirs) = collect_read_only_dirs(
            workspace,
            run_id,
            project,
            session_bridge.as_ref(),
            top_session_id.as_ref().or(session_id.as_ref()),
            art_dirs,
        )
        .await;
        // The CLI and agent of each planned node, for the Plans page while the run goes on.
        let clis = (wiring.planned.values())
            .map(|p| (p.snapshot.provider.clone(), p.snapshot.agent_id.clone()))
            .collect();
        // A node's Multi-agent line ends its prompt, so it goes in after every other part.
        let registry = self.harness_registry.as_ref();
        apply_multi_agent(&mut bound.flow, &mut wiring.planned, registry);
        // The record's main template is the one each node renders, without the library text in
        // front of it, which its system parts already hold.
        refresh_main_parts(&bound.flow, &wiring.injection.prepends, &mut wiring.planned);

        Ok(PreparedSessionRuntime {
            store,
            run_guard,
            db,
            session_id,
            top_session_id,
            subflows,
            asset_store,
            check_assets,
            worktree_driver,
            started_at_ms,
            cancel,
            pause_drain,
            done_tx,
            done_rx,
            active,
            queue_watch,
            permit_facts,
            sink,
            controls,
            review_hook,
            keying,
            session_bridge,
            supports_vision,
            output_kinds,
            run_art,
            run_docs,
            read_only_dirs,
            clis,
        })
    }

    /// Resolves pinned plugin context and project pinned context files for non-trial session runs.
    async fn resolve_pinned_context(
        &self,
        rt: &RuntimeContext<'_>,
        bound: &BoundLaunchFlow,
        cancel: &CancellationToken,
    ) -> Result<BTreeMap<NodeId, crate::plugin_context::PinnedContext>, StartRunError> {
        let project = bound.project_ctx.as_ref().map(|(proj, _)| proj);
        let mut pinned = match bound
            .session
            .as_deref()
            .zip(project)
            .filter(|_| !bound.is_trial)
        {
            Some((ctx, _)) => {
                let nodes: Vec<ContextNode<'_>> = (bound.flow.nodes.iter())
                    .filter_map(|n| {
                        let NodeKind::Harness {
                            agent_id: Some(aid),
                            ..
                        } = &n.kind
                        else {
                            return None;
                        };
                        Some(ContextNode {
                            node_id: &n.id,
                            agent_id: aid,
                            agent_file: (bound.agents_btree.get(aid)?.ui_meta.as_ref())
                                .and_then(|m| m.plugins.as_ref()),
                            flow_node: (bound.node_overrides.get(&n.id))
                                .and_then(|o| o.plugins.as_ref()),
                        })
                    })
                    .collect();
                let card_brief = ctx.card.as_ref().map(|c| c.brief.as_str());
                let query = Some(ctx.brief.as_str())
                    .filter(|b| !b.trim().is_empty())
                    .or(card_brief)
                    .unwrap_or_default();
                let run = ContextRun {
                    run_id: Some(rt.run_id),
                    session: Some((&ctx.session_id, &ctx.turn_id)),
                    inflight: &self.invocation_runner.tools.plugin_inflight,
                };
                let calls = pinned_plugin_context(
                    flow_contracts::PluginRunKind::Work,
                    &nodes,
                    rt.workspace,
                    rt.data_dir,
                    query,
                    (run, cancel),
                );
                tokio::pin!(calls);
                // The run is not registered yet: a daemon stop ends the calls and the run.
                let pinned = loop {
                    tokio::select! {
                        pinned = &mut calls => break pinned,
                        () = tokio::time::sleep(Duration::from_millis(200)) => {
                            if self.stopping() {
                                cancel.cancel();
                            }
                        }
                    }
                };
                if cancel.is_cancelled() {
                    return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                        "The daemon is stopping; nothing new starts",
                        Vec::new(),
                    )));
                }
                pinned
            }
            None => BTreeMap::new(),
        };
        // The project's pinned context files open each worker's main prompt, unless a layer turns
        // the agent's knowledge off (FTR-FILES); never in a trial.
        if bound.session.is_some() && !bound.is_trial {
            let files = match crate::context_files::pinned_context_texts(rt.store.db().pool()).await
            {
                Ok(files) => flow_engine::context_files::pinned_for_prompt(
                    &files,
                    flow_engine::context_files::PINNED_PROMPT_MAX_BYTES,
                ),
                Err(err) => {
                    tracing::warn!(run_id = %rt.run_id, error = %err, "pinned context files could not be read");
                    Vec::new()
                }
            };
            if !files.is_empty() {
                for node in &bound.flow.nodes {
                    if matches!(node.kind, NodeKind::Harness { .. }) {
                        pinned
                            .entry(node.id.clone())
                            .or_default()
                            .files
                            .clone_from(&files);
                    }
                }
            }
        }
        Ok(pinned)
    }

    /// Loads media/catalog overrides, applies session or talk prompts, attaches launch files,
    /// materializes run art direction, and consumes `bound.session` by value to avoid clones.
    async fn apply_session_and_media_prompts(
        &self,
        rt: &RuntimeContext<'_>,
        bound: &mut BoundLaunchFlow,
        wiring: &mut PreparedRunWiring,
        attached: &[BriefAttachment],
        pinned: &BTreeMap<NodeId, crate::plugin_context::PinnedContext>,
    ) -> Result<SessionPromptOutputs, StartRunError> {
        let mut media_prep =
            prepare_run_media_context(rt.data_dir, rt.db, bound.session.as_deref(), bound.is_trial)
                .await;
        let supports_vision = resolve_planned_vision(
            &wiring.planned,
            media_prep.catalog.as_ref(),
            self.harness_registry.as_ref(),
        );
        if let Some(rework) = &mut media_prep.rework {
            rework.asset_generation =
                resolve_planned_asset_generation(&wiring.planned, self.harness_registry.as_ref());
        }

        let project = bound.project_ctx.as_ref().map(|(proj, _)| proj);
        let owned_session = bound.session.take();
        let (session_bridge, session_id, subflow_round_and_report, art_direction, node_kinds) =
            if let Some(ctx) = owned_session {
                let bridge = if let Some(project) = project {
                    let scope = match ctx.card.as_ref() {
                        Some(card) => crate::questions_db::QuestionScope::Card(card.id.clone()),
                        None => crate::questions_db::QuestionScope::Turn(ctx.turn_id.clone()),
                    };
                    let mut answered = BTreeMap::new();
                    for node_id in wiring.planned.keys() {
                        let rows = rt
                            .db
                            .questions_of_scope(&ctx.session_id, &scope, node_id)
                            .await
                            .unwrap_or_default();
                        if rows.iter().any(|q| q.answered_by.is_some()) {
                            answered.insert(node_id.clone(), rows);
                        }
                    }
                    Some(apply_session_context_with_media(
                        &mut bound.flow,
                        &mut wiring.planned,
                        &wiring.answer_only_peers,
                        &SessionPromptContext {
                            session: &ctx,
                            project,
                            talk: &wiring.talk,
                            pinned,
                            answered_questions: &answered,
                            rework_media: media_prep.rework.as_ref(),
                            has_session_assets: media_prep.has_session_assets,
                        },
                    ))
                } else {
                    apply_talk_roster(
                        &mut bound.flow,
                        &mut wiring.planned,
                        &wiring.answer_only_peers,
                        &wiring.talk,
                    );
                    None
                };
                // Move session fields directly out of `ctx` now that prompt wiring is complete.
                let round = ctx.key_scope.as_ref().map_or(0, |k| k.round);
                let report = ctx.round_report.map(|part| part.content);
                let (art, kinds) = if bound.is_trial {
                    (None, BTreeMap::new())
                } else {
                    (ctx.art_direction, ctx.node_kinds)
                };
                (
                    bridge,
                    Some(ctx.session_id),
                    Some((round, report)),
                    art,
                    kinds,
                )
            } else {
                apply_talk_roster(
                    &mut bound.flow,
                    &mut wiring.planned,
                    &wiring.answer_only_peers,
                    &wiring.talk,
                );
                let (art, kinds) = if bound.is_trial {
                    (None, BTreeMap::new())
                } else {
                    (
                        project_art_direction(rt.db).await?,
                        std::mem::take(&mut bound.plain_node_kinds),
                    )
                };
                (None, None, None, art, kinds)
            };

        // A CLI that reads pictures is handed the attached ones as picture lines.
        let reads_images: BTreeMap<NodeId, bool> = (wiring.planned.keys())
            .map(|id| {
                (
                    id.clone(),
                    supports_vision.get(id).copied().flatten() == Some(true),
                )
            })
            .collect();
        attach_files_to_briefs(&mut bound.flow, attached, &reads_images);
        let output_kinds = planned_output_kinds(&bound.flow, &wiring.planned, &node_kinds);
        let (run_art, art_dirs) = match art_direction
            .as_ref()
            .filter(|_| run_has_asset_node(&bound.flow, &wiring.planned, &node_kinds))
        {
            Some(art) => {
                let assets = rt.store.asset_store().as_ref();
                let made = materialize_run_art_dirs(rt.workspace, assets, rt.run_id, art);
                let (materialized, dirs) = made.await.map_err(DaemonError::Unprocessable)?;
                let art_dir = materialized.as_ref().and_then(|a| a.dir.to_str());
                apply_art_direction(
                    &mut bound.flow,
                    &mut wiring.planned,
                    &node_kinds,
                    art,
                    art_dir,
                    &supports_vision,
                );
                (materialized, dirs)
            }
            None => (None, Vec::new()),
        };

        Ok(SessionPromptOutputs {
            session_id,
            subflow_round_and_report,
            session_bridge,
            supports_vision,
            output_kinds,
            run_art,
            art_dirs,
        })
    }

    /// Wires `SubFlow` child-session execution when the bound graph contains subflow nodes.
    async fn build_subflow_wiring(
        &self,
        workspace: &WorkspacePaths,
        db: &WorkspaceDb,
        bound: &BoundLaunchFlow,
        session_id: Option<&SessionId>,
        round_and_report: Option<(u32, Option<String>)>,
    ) -> Option<SubflowWiring> {
        let has_subflow =
            (bound.flow.nodes.iter()).any(|n| matches!(n.kind, NodeKind::SubFlow { .. }));
        if !has_subflow {
            return None;
        }
        let (driver, sid, (round, report)) = (
            self.subflows.get().and_then(Weak::upgrade)?,
            session_id?,
            round_and_report?,
        );
        let context = crate::subflow_driver::round_context(db, sid, round).await;
        let bases = (bound.run_folders.iter()).map(|f| (f.id.clone(), f.base.clone()));
        let runner = crate::subflow_driver::RunSubFlows(
            driver,
            workspace.workspace_root.clone(),
            bound.workspace_git_head.clone(),
            bases.collect(),
        );
        Some((Arc::new(runner), context, report))
    }

    /// Phase 5: builds the permit-gated & serialized executors, assembles [`FlowCoordinator`],
    /// validates the execution graph, and computes any recovery checkpoint.
    async fn build_run_coordinator(
        &self,
        workspace: &WorkspacePaths,
        from: PickUp,
        plugin: Option<&flow_contracts::PluginRunRef>,
        bound: &mut BoundLaunchFlow,
        wiring: &mut PreparedRunWiring,
        runtime: &mut PreparedSessionRuntime,
    ) -> Result<(FlowCoordinator, Option<RunCheckpoint>, Vec<NodeId>), StartRunError> {
        let project = bound.project_ctx.as_ref().map(|(proj, _)| proj);
        let bridge = Arc::new(
            InvocationBridge::new(
                self.invocation_runner.clone(),
                Arc::clone(&runtime.store),
                std::mem::take(&mut wiring.planned),
            )
            .with_session(runtime.session_bridge.take())
            .with_talk(std::mem::take(&mut wiring.talk))
            .with_answer_only_peers(std::mem::take(&mut wiring.answer_only_peers))
            .with_read_only(std::mem::take(&mut runtime.read_only_dirs))
            .with_supports_vision(std::mem::take(&mut runtime.supports_vision))
            .with_output_kinds(std::mem::take(&mut runtime.output_kinds))
            .with_submit_commits(bound.is_git_workspace, bound.run_folders.clone())
            .with_plugin_servers(std::mem::take(&mut wiring.injection.plugin_servers))
            .with_event_sink(Arc::clone(&runtime.sink))
            .with_loop_members_fed_from_inside(
                flow_engine::loop_members_fed_from_inside(&bound.flow),
            ),
        );
        // Every agent process takes a place from the daemon-wide pool right before it starts.
        let queue_waits = Arc::new(QueueWaits::default());
        let gated: Arc<dyn HarnessAdapter> = Arc::new(PermitGatedHarness {
            inner: bridge,
            pool: Arc::clone(&self.permits) as Arc<dyn ExecutionPermitPool>,
            session_id: runtime.session_id.take(),
            top_session_id: runtime.top_session_id.take(),
            bypass: (bound.is_trial && plugin.is_none()).then_some(PermitBypassReason::Trial),
            nodes: std::mem::take(&mut runtime.permit_facts),
            waits: Arc::clone(&queue_waits),
        });
        // A folder that is not a Git repository is shared by its runs: one works at a time, in
        // the workspace and in each writable folder of the project without Git.
        let mut shared = BTreeSet::new();
        if !bound.is_trial {
            let plain = (project.iter().flat_map(|p| &p.linked_folders))
                .filter(|f| {
                    f.access == flow_contracts::FolderAccessMode::ReadWrite
                        && f.is_git_repo == Some(false)
                })
                .map(|f| f.path.as_path());
            let own = (!bound.is_git_workspace).then_some(workspace.workspace_root.as_path());
            for dir in own.into_iter().chain(plain) {
                let resolved = tokio::fs::canonicalize(dir)
                    .await
                    .unwrap_or_else(|_| dir.to_path_buf());
                shared.insert(resolved);
            }
        }
        let lanes: Vec<_> = {
            let mut lanes = crate::lock::lock_mutex(&self.serial);
            let new = || Arc::new(Semaphore::new(1));
            (shared.into_iter())
                .map(|dir| Arc::clone(lanes.entry(dir).or_insert_with(new)))
                .collect()
        };
        let gated: Arc<dyn HarnessAdapter> = if lanes.is_empty() {
            gated
        } else {
            Arc::new(Serial {
                inner: gated,
                lanes: lanes.clone(),
                waits: Arc::clone(&queue_waits),
            })
        };
        let code_waits = Arc::clone(&queue_waits);
        // A flow step takes no place in a folder's one-at-a-time line: its child's nodes do.
        let subflow = runtime.subflows.take().map(|(runner, context, report)| {
            let step = SubFlowExecutor::new(runner)
                .with_queue_waits(Arc::clone(&queue_waits))
                .with_round_report(report);
            let step = context
                .into_iter()
                .fold(step, SubFlowExecutor::with_context);
            RunKeying::wrap(runtime.keying.as_ref(), Arc::new(step))
        });
        let code_identity = self.identity_env();
        let code_env = (
            Arc::clone(&self.invocation_runner.environment),
            Arc::clone(&self.invocation_runner.harnesses),
        );
        let node_output_subdirs = std::mem::take(&mut bound.node_output_subdirs);
        let run_folders = std::mem::take(&mut bound.run_folders);
        let agent_workspace = (
            bound.is_git_workspace,
            bound.workspace_git_head.clone(),
            node_output_subdirs.clone(),
            run_folders.clone(),
        );
        let code_folders = run_folders.clone();
        // A Code node reaches the plugins on for it through the helper and a ticket of its own.
        let code_tools = crate::code_executor::CodePluginTools {
            service: self.invocation_runner.tools.clone(),
            endpoint: self.invocation_runner.endpoint.clone(),
            helper: self.invocation_runner.helper.clone(),
        };
        let is_git_workspace = bound.is_git_workspace;
        let workspace_git_head = bound.workspace_git_head.take();
        let asset_store = Arc::clone(&runtime.asset_store);
        let sink = Arc::clone(&runtime.sink);
        let keying_ref = runtime.keying.as_ref();

        let coordinator = FlowCoordinator::with_custom_executors(
            CoordinatorConfig {
                // Plain folders run one node at a time; a Git workspace's branches stay under
                // the live global cap (below), which also bounds worktrees and code nodes.
                max_concurrency: 1,
                workspace_is_git: is_git_workspace,
                workspace_git_head: workspace_git_head.clone(),
                node_output_subdirs,
                folders: run_folders,
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&runtime.worktree_driver),
                asset_store: Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                harness_adapter: Arc::clone(&gated),
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
            |registry, lease_tracker| {
                let agent = Arc::new(AgentExecutor::new(
                    gated,
                    Arc::clone(&lease_tracker),
                    Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                    Arc::clone(&sink) as Arc<dyn RunEventSink>,
                    agent_workspace,
                ));
                // Inside a gate (the coordinator's), so a review node is keyed once it runs.
                registry.register(NodeKindKey::Agent, RunKeying::wrap(keying_ref, agent));
                let code: Arc<dyn flow_contracts::NodeExecutor> = Arc::new(
                    CodeExecutor::new(
                        lease_tracker,
                        Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                        Arc::clone(&sink) as Arc<dyn RunEventSink>,
                        is_git_workspace,
                        workspace_git_head,
                    )
                    .with_identity_env(code_identity)
                    .with_plugin_tools(code_tools)
                    .with_environment(code_env.0, code_env.1)
                    .with_folders(code_folders),
                );
                // Inside its place in line: a node taken out of the line before it ran is not keyed.
                let code = RunKeying::wrap(keying_ref, code);
                let code = if lanes.is_empty() {
                    code
                } else {
                    Arc::new(Serial {
                        inner: code,
                        lanes,
                        waits: code_waits,
                    })
                };
                registry.register(NodeKindKey::Code, code);
                if let Some(subflow) = subflow {
                    registry.register(NodeKindKey::SubFlow, subflow);
                }
            },
        )
        .with_queue_waits(queue_waits);
        let coordinator = if is_git_workspace {
            coordinator.with_live_branch_cap(self.permits.branch_cap())
        } else {
            coordinator
        };
        let coordinator = match runtime.review_hook.take() {
            Some(hook) => coordinator.with_gate_hook(hook),
            None => coordinator,
        };

        match coordinator.validate_graph(&bound.flow) {
            Ok(()) => {}
            Err(EngineError::Validation(errors)) => {
                return Err(DaemonError::Validation(errors).into());
            }
            Err(
                err @ (EngineError::Contract(_)
                | EngineError::Cancelled
                | EngineError::Execution(_)),
            ) => {
                return Err(DaemonError::Unprocessable(err.to_string()).into());
            }
        }
        // After a plain failure the run goes on from the recorded nodes whose answer still holds,
        // planned on the graph as it runs (its workspace Inputs rewritten above).
        let (checkpoint, kept) = match (from, runtime.keying.as_ref()) {
            (PickUp::Cut(checkpoint), _) => (Some(checkpoint), Vec::new()),
            (PickUp::AfterFailure(earlier), keying) => {
                let planned = match keying {
                    Some(keying) => keying.plan_after_failure(&bound.flow).await,
                    None => None,
                };
                let (mut checkpoint, kept) = planned.map_or_else(
                    || (None, Vec::new()),
                    |(checkpoint, kept)| (Some(checkpoint), kept),
                );
                // A node taken from its records does not run, so it carries no earlier files; a
                // loop's member carries them into its loop's round 1, where it first starts.
                let carried = (earlier.into_iter())
                    .filter(|(node, _)| {
                        checkpoint
                            .as_ref()
                            .is_none_or(|c| !c.completed.contains_key(node))
                    })
                    .collect::<BTreeMap<_, _>>();
                if !carried.is_empty() {
                    let cp = checkpoint.get_or_insert_with(RunCheckpoint::default);
                    cp.earlier_tries.extend(carried);
                }
                (checkpoint, kept)
            }
            (PickUp::Start, _) => (None, Vec::new()),
        };

        Ok((coordinator, checkpoint, kept))
    }

    /// Returns the emergency-stop coordinator wired into this manager's limit-hold scheduler.
    #[must_use]
    pub(crate) fn emergency_stop(
        &self,
    ) -> Option<&Arc<crate::emergency_stop::EmergencyStopCoordinator>> {
        self.invocation_runner
            .holds
            .as_ref()
            .and_then(crate::limit_holds::LimitHoldScheduler::emergency_stop)
    }

    async fn start_launch(
        &self,
        launch: RunLaunch,
        from: PickUp,
        base: Option<String>,
        external_talk: ExternalTalk,
        plugin: Option<flow_contracts::PluginRunRef>,
    ) -> Result<(StartRunResponse, Vec<NodeId>), StartRunError> {
        let data_dir = self.workspaces.data_dir();
        // Every run starts here: none starts before the current disclaimer is accepted.
        crate::disclaimer::require_accepted_in(data_dir)
            .await
            .map_err(StartRunError::Spec002)?;
        if self.emergency_stop().is_some_and(|es| es.is_stopping()) {
            return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                "An emergency stop is under way; nothing new starts",
                Vec::new(),
            )));
        }

        let workspace = resolve_launch_workspace(&launch, data_dir).await?;
        let mut bound = Box::pin(self.bind_launch_flow(
            &workspace,
            data_dir,
            launch,
            base,
            external_talk,
            plugin.as_ref(),
        ))
        .await?;

        let run_id = RunId::new(uuid::Uuid::new_v4().to_string());
        let mut wiring =
            Box::pin(self.prepare_run_wiring(&workspace, data_dir, &run_id, &mut bound)).await?;
        let mut runtime = Box::pin(self.prepare_session_runtime(
            &workspace,
            data_dir,
            &run_id,
            &mut bound,
            &mut wiring,
        ))
        .await?;
        let (coordinator, checkpoint, kept) = Box::pin(self.build_run_coordinator(
            &workspace,
            from,
            plugin.as_ref(),
            &mut bound,
            &mut wiring,
            &mut runtime,
        ))
        .await?;

        if bound.trial_meta.is_none() {
            self.daemon_db
                .ensure_workspace_registered(&runtime.store.paths().workspace_root)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
        }

        if self.emergency_stop().is_some_and(|es| es.is_stopping()) {
            return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                "An emergency stop is under way; nothing new starts",
                Vec::new(),
            )));
        }

        runtime
            .db
            .insert_run(
                &run_id,
                &bound.flow,
                RunStatus::Queued,
                runtime.started_at_ms,
            )
            .await?;
        runtime
            .db
            .set_run_composed_prompts(&run_id, &wiring.injection.composed_prompts)
            .await?;
        runtime
            .sink
            .set_composed_prompts(std::mem::take(&mut wiring.injection.composed_prompts))
            .await;
        let run_media_cleanup =
            crate::run_media::RunMediaCleanupGuard::new(workspace.clone(), run_id.clone());
        let (exec_workspace, trial_exec) = match bound.trial_meta.take() {
            Some(meta) => {
                let (ws, ctx) = start_trial_repo(&workspace, &runtime.db, &run_id, meta).await?;
                if let Some(plugin) = &plugin {
                    runtime.db.set_trial_plugin(&run_id, plugin).await?;
                }
                (ws, Some(ctx))
            }
            None => (workspace, None),
        };

        {
            let Some(_launch_guard) = self
                .emergency_stop()
                .map_or(Some(None), |es| es.try_enter_launch().map(Some))
            else {
                let _ = runtime
                    .db
                    .update_run_terminal(
                        &run_id,
                        RunStatus::Cancelled,
                        now_unix_ms(),
                        flow_contracts::TokenUsage::default(),
                        Some("Cancelled by emergency stop before starting"),
                        None,
                    )
                    .await;
                return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                    "An emergency stop is under way; nothing new starts",
                    Vec::new(),
                )));
            };
            let mut reg = self.registry.write().await;
            // Checked under the lock that shutdown reads the runs with: a run is either
            // registered before shutdown looks (and cancelled with the rest) or refused. Its
            // Queued row is marked failed at the next boot like any run a stopped daemon left.
            if self.stopping() {
                return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                    "The daemon is stopping; nothing new starts",
                    Vec::new(),
                )));
            }
            reg.handles.insert(
                run_id.clone(),
                ActiveRunHandle {
                    cancel: runtime.cancel.clone(),
                    pause_drain: runtime.pause_drain,
                    stop_now: Arc::new(AtomicBool::new(false)),
                    end_read: AtomicBool::new(false),
                    session_id: runtime.controls.as_ref().map(|c| c.session_id.clone()),
                    done_rx: runtime.done_rx,
                    active: Arc::clone(&runtime.active),
                    workspace_root: runtime.store.paths().workspace_root.clone(),
                    workspace_db: runtime.db.clone(),
                    worktree_driver: Arc::clone(&runtime.worktree_driver),
                    clis: runtime.clis,
                },
            );
        }

        let response = StartRunResponse {
            run_id: run_id.clone(),
            flow_id: bound.flow.id.clone(),
            status: RunStatus::Queued,
        };

        let task = RunExecutionTask {
            run_id,
            flow: bound.flow,
            exec_workspace,
            coordinator,
            controls: runtime.controls,
            checkpoint,
            cancel: runtime.cancel,
            done_tx: runtime.done_tx,
            active: runtime.active,
            run_guard: runtime.run_guard,
            run_docs: runtime.run_docs,
            run_art: runtime.run_art,
            run_media_cleanup,
            queue_watch: runtime.queue_watch,
            sink: runtime.sink,
            db: runtime.db,
            worktree_driver: runtime.worktree_driver,
            check_assets: runtime.check_assets,
            trial_exec,
            offers: wiring.offers,
            registry: Arc::clone(&self.registry),
            stopping: Arc::clone(&self.stopping),
        };
        tokio::spawn(execute_and_reconcile_run(task));

        Ok((response, kept))
    }
}
