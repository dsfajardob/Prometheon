//! Session launch preflight, attachment storage, spec materialization, and session creation.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use flow_contracts::session_runtime::{Actor, LimitHoldReason, LimitHoldSummary};
use flow_contracts::{
    APP_BRANCH_PREFIX, AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, AssetHandle,
    AssetKind, AssetStore, Blake3Hash, CreateSessionRequest, EventStore, FieldValidationError,
    FlowConfigFile, FlowEngineBackend, FlowGraph, FlowId, FlowNodeUiMeta, FlowSettings,
    FolderAccessMode, FolderLinkStatus, FolderPreflightStatus, HarnessDescriptor, HarnessId,
    LinkedFolder, LocalServerProbe, NewEvent, NodeId, NodeKind, OutputKind, ProjectId,
    ProjectSpecDetail, ProjectSpecStatus, ProjectSpecVersion, Session, SessionAttachment,
    SessionCard, SessionEvent, SessionFolderBinding, SessionId, SessionLaunchSnapshot,
    SessionPreflightReport, SessionPreflightResponse, SessionStatus, SessionTurn, SpecDocument,
    StepMode, TriggerAttribution, TurnId, TurnStatus, WorkspacePaths, YoloConfig, now_utc_ms,
};
use flow_contracts::{GIVEN_VALUE_MAX_CHARS, GIVEN_VALUES_MAX};
use flow_engine::{
    DEFAULT_SPEC_DOC_PATH, LOCAL_MODEL_PREFIX, LimitHold, LimitWhy, PreflightFacts,
    TurnRoundFlowEngine, ValidationContext, build_turns_from_flow, compute_launch_defaults,
    derive_session_title, effective_disabled_nodes, flow_outputs_code,
    map_spec_documents_for_session, normalize_spec_doc_path, off_by_flow_design, passive_mime,
    plan_spec_revision,
    session_engine::{
        availability::evaluate_start_node_availability,
        launch::evaluate_start_preflight,
        rounds::{RepeatProblem, repeat_problem_text, repeat_problems, resolved_repeat},
        yolo::resolve_yolo_config,
    },
    skipped_step_ids, validate_card_folder_scope, validate_folderless_session,
    validate_linked_card_groups, validate_local_server_url, validate_spec_documents,
};

use crate::{
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    flow_configs::{freeze_subflow_tree, load_flow_at, read_disabled_nodes_for_flow},
    folder_probe::{is_unborn_git_head_for_write, list_branches_for_write},
    git_identity_cache::LaunchBlocker,
    overrides_routes::agent_override_option_errors,
    projects_routes::{default_workspace_record, open_project_store_for_write},
    routes::AppState,
    session_storage::SessionStorage,
    sessions_db::{apply_turn_status_transition, build_session_turn, compute_session_status},
    settings::read_local_model_server_url,
    settings_routes::probe_local_server,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

use super::{
    cards::resolve_flow_graph_for_lookup,
    control::wake_driver,
    field_err, load_agents_by_name_lower, load_agents_vec_for_scope,
    pagination::{ListSessionsQuery, sessions_page},
    probe_linked_folders,
    templates::is_single_normal_segment,
    trim_opt, unprocessable_field,
};

pub(super) fn version_docs_or_fallback(version: &ProjectSpecVersion) -> Vec<SpecDocument> {
    match &version.documents {
        Some(docs) if !docs.is_empty() => docs.clone(),
        Some(_) | None => vec![SpecDocument {
            path: DEFAULT_SPEC_DOC_PATH.to_owned(),
            content: version.markdown_body.clone(),
        }],
    }
}

pub(super) async fn load_non_archived_spec(
    store: &WorkspaceStore,
    spec_id: &flow_contracts::SpecId,
    project_id: &ProjectId,
) -> Result<ProjectSpecDetail, Spec002ApiError> {
    if spec_id.as_str().trim().is_empty() {
        return Err(unprocessable_field(
            "spec_id",
            "required",
            "Spec ID must not be empty",
        ));
    }
    let detail = store
        .db()
        .get_project_spec_detail(spec_id, project_id)
        .await?
        .ok_or_else(|| {
            Spec002ApiError::not_found(format!(
                "Spec '{spec_id}' not found in project '{project_id}'"
            ))
        })?;
    if detail.spec.status == ProjectSpecStatus::Archived {
        return Err(unprocessable_field(
            "spec_id",
            "archived_spec",
            format!("Spec '{spec_id}' is Archived"),
        ));
    }
    Ok(detail)
}

pub(super) fn find_spec_version(
    detail: &ProjectSpecDetail,
    version: u32,
) -> Result<&ProjectSpecVersion, Spec002ApiError> {
    detail
        .versions
        .iter()
        .find(|v| v.version == version)
        .ok_or_else(|| {
            unprocessable_field(
                "spec_version",
                "version_not_found",
                format!("Version {version} does not exist"),
            )
        })
}

pub(super) fn resolve_validated_spec_content(
    documents: Option<&[SpecDocument]>,
    markdown_body: Option<&str>,
) -> Result<(String, Vec<SpecDocument>), Spec002ApiError> {
    let mut errors = Vec::new();
    let docs = validate_spec_documents(documents, markdown_body).unwrap_or_else(|mut e| {
        errors.append(&mut e);
        Vec::new()
    });
    if documents.is_some()
        && let Some(body) = markdown_body
        && !body.is_empty()
        && let Err(mut se) = ensure_no_secret(&body)
    {
        "markdown_body".clone_into(&mut se.field);
        errors.push(se);
    }
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Project spec validation failed",
            errors,
        ));
    }
    let md = markdown_body.filter(|b| !b.trim().is_empty()).map_or_else(
        || {
            docs.iter()
                .find(|d| d.path == DEFAULT_SPEC_DOC_PATH)
                .or_else(|| docs.first())
                .map_or_else(String::new, |d| d.content.clone())
        },
        str::to_owned,
    );
    Ok((md, docs))
}

pub(super) fn session_dir_in_workspace(
    paths: &WorkspacePaths,
    session_id: &SessionId,
) -> Result<PathBuf, Spec002ApiError> {
    is_single_normal_segment(session_id.as_str())
        .then(|| paths.root.join("sessions").join(session_id.as_str()))
        .ok_or_else(|| Spec002ApiError::bad_request(format!("Invalid session id '{session_id}'")))
}

pub(super) async fn materialize_session_spec_docs(
    paths: &WorkspacePaths,
    session_id: &SessionId,
    previous_docs: Option<&[SpecDocument]>,
    next_docs: &[SpecDocument],
) -> Result<(), Spec002ApiError> {
    // Written into the session's storage, never through a link (DOCUMENTS-04).
    let storage = SessionStorage::of(paths, session_id).map_err(Spec002ApiError::bad_request)?;
    let failed = |why| Spec002ApiError::internal(format!("Session spec docs not kept: {why}"));
    let mapped_next = map_spec_documents_for_session(next_docs);
    if mapped_next.is_empty() {
        return Err(failed("spec must contain at least one document".to_owned()));
    }
    if let Some(prev) = previous_docs {
        let keep: HashSet<String> = mapped_next
            .iter()
            .map(|d| normalize_spec_doc_path(&d.path))
            .collect();
        for old in map_spec_documents_for_session(prev) {
            let rel = normalize_spec_doc_path(&old.path);
            if !keep.contains(&rel) {
                storage.remove_doc(&rel).await.map_err(failed)?;
            }
        }
    }
    for doc in &mapped_next {
        let rel = normalize_spec_doc_path(&doc.path);
        storage
            .write_doc(&rel, doc.content.as_bytes())
            .await
            .map_err(failed)?;
    }
    Ok(())
}

fn turn_has_text_contract(
    turn: &SessionTurn,
    flow_graph: Option<&FlowGraph>,
    agents: &[AgentProfile],
) -> bool {
    if let Some(kind) = turn
        .output_spec
        .expected_kind
        .filter(|k| *k != OutputKind::Any)
    {
        return kind == OutputKind::Text;
    }
    if let Some(ft) = flow_graph.and_then(|g| g.ui_meta.as_ref()).and_then(|ui| {
        ui.turns
            .iter()
            .find(|ft| ft.order_index == turn.order_index)
    }) && let Some(kind) = ft.output_kind.filter(|k| *k != OutputKind::Any)
    {
        return kind == OutputKind::Text;
    }
    turn.agents.iter().any(|ta| {
        agents.iter().any(|a| {
            (ta.agent_id.as_ref() == Some(&a.id)
                || a.name.trim().eq_ignore_ascii_case(ta.agent_name.trim()))
                && a.output_contract.kind() == OutputKind::Text
        })
    })
}

pub(super) fn select_turns_to_skip_for_spec(
    session: &Session,
    flow_graph: Option<&FlowGraph>,
    agents: &[AgentProfile],
    skip_spec_turn: bool,
    skip_optional_steps: bool,
) -> HashSet<TurnId> {
    if !skip_spec_turn && !skip_optional_steps {
        return HashSet::new();
    }
    let plan = plan_spec_revision(session, flow_graph, agents, None, false);
    let mut to_skip: HashSet<TurnId> = if skip_optional_steps {
        plan.skippable_turn_ids.iter().cloned().collect()
    } else {
        HashSet::new()
    };
    if !skip_spec_turn {
        return to_skip;
    }
    let first_work = session
        .turns
        .iter()
        .filter(|t| {
            plan.cards_turn_ids.contains(&t.id)
                || t.output_spec.expected_kind == Some(OutputKind::Code)
        })
        .map(|t| t.order_index)
        .min();
    let pre_work: Vec<TurnId> = plan
        .skippable_turn_ids
        .iter()
        .filter(|tid| {
            session
                .turns
                .iter()
                .any(|t| &t.id == *tid && first_work.is_none_or(|o| t.order_index < o))
        })
        .cloned()
        .collect();
    if !pre_work.is_empty() {
        to_skip.extend(pre_work);
    } else if session.turns.len() > 1 {
        let mut ordered: Vec<_> = session.turns.iter().collect();
        ordered.sort_by_key(|t| t.order_index);
        if let Some(t) = ordered.into_iter().find(|t| {
            first_work.is_none_or(|o| t.order_index < o)
                && turn_has_text_contract(t, flow_graph, agents)
        }) {
            to_skip.insert(t.id.clone());
        }
    }
    to_skip
}

async fn list_sessions_across_workspaces(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<Session>, Spec002ApiError> {
    if let Some(pid) = project_id {
        let Some(entry) = state.db.get_workspace(pid).await? else {
            return Ok(Vec::new());
        };
        let sessions = match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => {
                store
                    .db()
                    .list_sessions(Some((&entry.id, &entry.name)))
                    .await?
            }
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Vec::new(),
        };
        return Ok(sessions);
    }

    let mut sessions = Vec::new();
    for entry in state.db.list_workspaces().await? {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            sessions.extend(
                store
                    .db()
                    .list_sessions(Some((&entry.id, &entry.name)))
                    .await?,
            );
        }
    }
    sessions.sort_by(|a, b| {
        b.updated_at_utc_ms
            .cmp(&a.updated_at_utc_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(sessions)
}

pub(super) async fn resolve_and_validate_session_folders(
    req_bindings: Option<Vec<SessionFolderBinding>>,
    linked_folders: &[LinkedFolder],
    flow_returns_code: bool,
) -> Result<Vec<SessionFolderBinding>, Spec002ApiError> {
    let folder_map: HashMap<&str, &LinkedFolder> =
        linked_folders.iter().map(|f| (f.id.as_str(), f)).collect();
    let mut errors = Vec::new();
    let mut resolved = Vec::new();

    match req_bindings {
        Some(bindings) => {
            let mut seen = HashSet::new();
            for (idx, binding) in bindings.into_iter().enumerate() {
                let fid = binding.folder_id.trim().to_owned();
                let field = format!("folder_bindings.{idx}.folder_id");
                if fid.is_empty() {
                    errors.push(field_err(field, "required", "Scoped folder_id is required"));
                } else if !seen.insert(fid.clone()) {
                    errors.push(field_err(
                        field,
                        "duplicate_folder_binding",
                        format!("Duplicate scoped folder_id '{fid}'"),
                    ));
                } else {
                    match folder_map.get(fid.as_str()) {
                        None => errors.push(field_err(
                            field,
                            "folder_not_in_project",
                            format!("Scoped folder '{fid}' does not belong to this project"),
                        )),
                        Some(f) if f.link_status == Some(FolderLinkStatus::NotFound) => {
                            errors.push(field_err(
                                field,
                                "folder_not_found",
                                format!("Scoped folder '{}' is missing on disk", f.label),
                            ));
                        }
                        Some(f) => {
                            let target_branch = trim_opt(binding.target_branch);
                            match target_branch.as_deref() {
                                Some(branch) => {
                                    let status = check_target_branch(f, branch).await;
                                    if let Some(err) = invalid_target_branch_error(
                                        format!("folder_bindings.{idx}.target_branch"),
                                        f,
                                        branch,
                                        status,
                                    ) {
                                        errors.push(err);
                                    } else {
                                        resolved.push(SessionFolderBinding {
                                            folder_id: fid,
                                            target_branch,
                                            session_branch: trim_opt(binding.session_branch),
                                        });
                                    }
                                }
                                None => resolved.push(SessionFolderBinding {
                                    folder_id: fid,
                                    target_branch: None,
                                    session_branch: trim_opt(binding.session_branch),
                                }),
                            }
                        }
                    }
                }
            }
        }
        None => {
            for (idx, folder) in linked_folders.iter().enumerate() {
                if folder.link_status == Some(FolderLinkStatus::NotFound) {
                    errors.push(field_err(
                        format!("folder_bindings.{idx}.folder_id"),
                        "folder_not_found",
                        format!("Scoped folder '{}' is missing on disk", folder.label),
                    ));
                } else {
                    resolved.push(SessionFolderBinding {
                        folder_id: folder.id.clone(),
                        target_branch: folder.default_target_branch.clone(),
                        session_branch: None,
                    });
                }
            }
        }
    }

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session folder validation failed",
            errors,
        ));
    }
    if let Err(message) = validate_folderless_session(!resolved.is_empty(), flow_returns_code) {
        return Err(unprocessable_field(
            "flow_id",
            "folder_required_for_code_flow",
            message,
        ));
    }
    if flow_returns_code
        && !resolved.iter().any(|b| {
            folder_map.get(b.folder_id.as_str()).is_some_and(|f| {
                f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true)
            })
        })
    {
        return Err(unprocessable_field(
            "folder_bindings",
            "writable_git_folder_required",
            "Flows that produce code require at least one ReadWrite Git repository folder in scope",
        ));
    }
    Ok(resolved)
}

enum TargetBranchStatus {
    Valid,
    UnbornHead,
    Unknown,
}

/// Checks whether `branch` is a selectable local branch of `folder` (excluding `prometheon/*`),
/// supporting both `files` and `reftable` ref backends and distinguishing unborn repositories
/// (0 commits) from unknown branch names.
async fn check_target_branch(folder: &LinkedFolder, branch: &str) -> TargetBranchStatus {
    if folder.is_git_repo == Some(false) || branch.starts_with(APP_BRANCH_PREFIX) {
        return TargetBranchStatus::Unknown;
    }
    let branches = list_branches_for_write(&folder.path).await;
    if branches.iter().any(|b| b == branch) {
        return TargetBranchStatus::Valid;
    }
    if branches.is_empty() && is_unborn_git_head_for_write(&folder.path).await {
        return TargetBranchStatus::UnbornHead;
    }
    TargetBranchStatus::Unknown
}

fn invalid_target_branch_error(
    field: String,
    folder: &LinkedFolder,
    branch: &str,
    status: TargetBranchStatus,
) -> Option<FieldValidationError> {
    match status {
        TargetBranchStatus::Valid => None,
        TargetBranchStatus::UnbornHead => Some(field_err(
            field,
            "unborn_head",
            format!(
                "Git repository '{}' has no commits yet — create an initial commit first, or leave target branch unset.",
                folder.label
            ),
        )),
        TargetBranchStatus::Unknown => Some(field_err(
            field,
            "unknown_target_branch",
            format!("'{branch}' is not a local branch of '{}'", folder.label),
        )),
    }
}

/// The launch's target branches (`folder_target_branches`): each names one of the session's
/// folders and one of that folder's local branches, never an app branch; it replaces the
/// binding's default.
pub(super) async fn apply_folder_target_branches(
    mut bindings: Vec<SessionFolderBinding>,
    chosen: Option<BTreeMap<String, String>>,
    folders: &[LinkedFolder],
) -> Result<Vec<SessionFolderBinding>, Spec002ApiError> {
    let mut errors = Vec::new();
    for (folder_id, branch) in chosen.unwrap_or_default() {
        let field = format!("folder_target_branches.{folder_id}");
        let branch = branch.trim();
        let folder = folders.iter().find(|f| f.id == folder_id);
        let Some((binding, folder)) = bindings
            .iter_mut()
            .find(|b| b.folder_id == folder_id)
            .zip(folder)
        else {
            errors.push(field_err(
                field,
                "folder_not_in_session",
                format!("Folder '{folder_id}' is not one of this session's folders"),
            ));
            continue;
        };
        let status = check_target_branch(folder, branch).await;
        if let Some(err) = invalid_target_branch_error(field, folder, branch, status) {
            errors.push(err);
        } else {
            binding.target_branch = Some(branch.to_owned());
        }
    }
    if errors.is_empty() {
        Ok(bindings)
    } else {
        Err(Spec002ApiError::unprocessable(
            "Target branch validation failed",
            errors,
        ))
    }
}

/// Who the session starts as in each writable Git folder in scope; a folder without a Git
/// identity blocks the start with the `git config` commands to copy (never run by the app).
pub(super) async fn check_git_identity(
    state: &AppState,
    bindings: &[SessionFolderBinding],
    folders: &[LinkedFolder],
) -> Result<Vec<(String, flow_contracts::GitIdentity)>, Spec002ApiError> {
    let scoped: Vec<&LinkedFolder> = bindings
        .iter()
        .filter_map(|b| folders.iter().find(|f| f.id == b.folder_id))
        .collect();
    state
        .git_identity
        .check_launch(&scoped)
        .await
        .map_err(|blocked| {
            let field = |folder_id: &str| {
                let idx = bindings.iter().position(|b| b.folder_id == folder_id);
                format!("folder_bindings.{}.folder_id", idx.unwrap_or_default())
            };
            let mut missing = Vec::new();
            let fields = blocked
                .into_iter()
                .map(|blocker| match blocker {
                    LaunchBlocker::Missing(m) => {
                        let err = field_err(
                            field(&m.folder_id),
                            "missing_git_identity",
                            format!(
                                "Git has no name and email to commit with in '{}'. Set them, then \
                                 start again.",
                                m.path.display()
                            ),
                        );
                        missing.push(m);
                        err
                    }
                    LaunchBlocker::Unreadable { folder_id, path } => field_err(
                        field(&folder_id),
                        "git_identity_unreadable",
                        format!(
                            "Git could not be read in '{}' to find who commits there. Check that \
                             Git is installed and the folder is reachable, then start again.",
                            path.display()
                        ),
                    ),
                })
                .collect();
            let mut err = Spec002ApiError::unprocessable("A folder cannot commit with Git", fields);
            // The commands to copy travel as data, never inside a message.
            err.0.missing_git_identity = (!missing.is_empty()).then_some(missing);
            err
        })
}

/// The writable Git folders a code flow could not commit in, as a launch would answer them.
async fn preflight_missing_identity(
    state: &AppState,
    flow_id: &FlowId,
    launch: &FlowLaunch,
    folders: &[LinkedFolder],
) -> Option<Vec<flow_contracts::MissingGitIdentity>> {
    let graph = resolve_flow_graph_for_lookup(state, flow_id).await?;
    let agents: BTreeMap<AgentId, AgentProfile> = launch
        .agents
        .iter()
        .map(|a| (a.id.clone(), a.clone()))
        .collect();
    if !flow_outputs_code(&graph, &agents, &launch.disabled) {
        return None;
    }
    let scoped: Vec<&LinkedFolder> = folders.iter().collect();
    let blocked = state.git_identity.check_launch(&scoped).await.err()?;
    let missing: Vec<_> = blocked
        .into_iter()
        .filter_map(|b| match b {
            LaunchBlocker::Missing(m) => Some(m),
            LaunchBlocker::Unreadable { .. } => None,
        })
        .collect();
    (!missing.is_empty()).then_some(missing)
}

pub(super) fn validate_and_resolve_cards(
    cards: &mut [SessionCard],
    folder_bindings: Option<&[SessionFolderBinding]>,
    linked_folders: &[LinkedFolder],
) -> Result<(), Spec002ApiError> {
    let resolved =
        validate_card_folder_scope(cards, folder_bindings.unwrap_or(&[]), linked_folders).map_err(
            |errs| Spec002ApiError::unprocessable("Card folder validation failed", errs),
        )?;

    for card in cards.iter_mut() {
        if card.folder_id.is_none() {
            card.folder_id = resolved.get(&card.id).cloned();
        }
    }

    validate_linked_card_groups(cards)
        .map_err(|errs| Spec002ApiError::unprocessable("Card group validation failed", errs))?;
    Ok(())
}

// ─── LAUNCH ─────────────────────────────────────────────────────────────────

const MAX_ATTACHMENTS: usize = 10;
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const LAUNCH_PRODUCER: &str = "session_launch";
/// A launch body may carry every attachment base64-encoded, plus 1 MiB for the rest.
pub(super) const LAUNCH_BODY_LIMIT: usize =
    MAX_ATTACHMENTS * (MAX_ATTACHMENT_BYTES / 3 * 4 + 128) + (1 << 20);

/// A flow checked for launch: the flow file as it is now, the agents it may use, the checks.
struct FlowLaunch {
    flow: FlowConfigFile,
    agents: Vec<AgentProfile>,
    report: SessionPreflightReport,
    /// The flow's nodes that are off for this launch, from every source.
    disabled: BTreeSet<NodeId>,
    node_ids: BTreeSet<NodeId>,
}

/// What a launch stored in the workspace CAS.
struct LaunchBlobs {
    attachments: Vec<SessionAttachment>,
    handles: Vec<AssetHandle>,
    flow_hash: Blake3Hash,
    settings_hash: Option<Blake3Hash>,
}

/// The flow file as it is now: a created flow, else a template; `None` when neither exists.
pub(crate) async fn load_launch_flow(
    state: &AppState,
    flow_id: &FlowId,
) -> Result<Option<FlowConfigFile>, Spec002ApiError> {
    let at = (flow_id.clone(), None);
    Ok(load_flow_at(&state.db, &state.data_dir, &at).await?)
}

/// What is wrong with a start's `repeat`, checked as a flow's is (it replaces the flow's
/// whole), each with its field; and a flow that repeats takes its number of rounds from
/// `repeat` only, never from `max_rounds`.
pub(super) fn repeat_start_errors(
    flow: &FlowConfigFile,
    req: &CreateSessionRequest,
) -> Vec<FieldValidationError> {
    let cards = (flow.turns.iter()).any(|t| t.step_mode == Some(StepMode::PerCardLoop));
    let problems = req.repeat.iter().flat_map(|r| repeat_problems(r, cards));
    let mut errors: Vec<_> = problems
        .map(|problem| {
            let field = match problem {
                RepeatProblem::TooManyRounds => "repeat.mode".to_owned(),
                RepeatProblem::DelayTooLong => "repeat.delay_secs".to_owned(),
                RepeatProblem::LimitZero(limit) => format!("repeat.{limit}"),
                RepeatProblem::WithCards => "repeat".to_owned(),
                RepeatProblem::TooManyRules => "repeat.rules".to_owned(),
            };
            field_err(field, problem.code(), repeat_problem_text(&problem))
        })
        .collect();
    let repeats = resolved_repeat(flow.repeat.as_ref(), req.repeat.as_ref()).is_some();
    if repeats && req.max_rounds.is_some() {
        errors.push(field_err(
            "max_rounds",
            "max_rounds_with_repeat",
            "This flow repeats. Set its number of rounds under Repeat.",
        ));
    }
    errors
}

/// `top` laid over `base`: every field `top` sets wins.
pub(super) fn layer_override(base: Option<&AgentOverride>, top: &AgentOverride) -> AgentOverride {
    let fields = |o: &AgentOverride| {
        if let Ok(serde_json::Value::Object(map)) = serde_json::to_value(o) {
            map
        } else {
            serde_json::Map::new()
        }
    };
    let mut merged = base.map_or_default(fields);
    merged.extend(fields(top));
    serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_else(|_| top.clone())
}

pub(super) fn limit_hold_of(summary: LimitHoldSummary) -> LimitHold {
    let why = match summary.why {
        LimitHoldReason::Quota => LimitWhy::Quota,
        LimitHoldReason::Outage => LimitWhy::Outage,
        LimitHoldReason::LoginGone => LimitWhy::LoginGone,
    };
    LimitHold {
        harness_id: summary.harness_id,
        why,
        reset_at_utc_ms: summary.reset_at_utc_ms,
        next_try_at_utc_ms: summary.next_try_at_utc_ms,
        tries: summary.tries,
        // The summary carries no update time; a preflight reads only `next_try_at_utc_ms`.
        updated_at_utc_ms: summary.next_try_at_utc_ms,
    }
}

/// Checks the request's flow (`frozen`, else the flow file as it is now) for a launch in the
/// workspace at `root`, writing nothing. The session's node changes are checked like an
/// agent's and laid over the flow first. `Ok(None)` when no flow is named or found.
async fn check_flow_launch(
    state: &AppState,
    root: &Path,
    project_disabled: &[NodeId],
    req: &CreateSessionRequest,
    frozen: Option<&FlowConfigFile>,
) -> Result<Option<FlowLaunch>, Spec002ApiError> {
    let Some(flow_id) = req.flow_id.as_ref() else {
        return Ok(None);
    };
    let flow = match frozen {
        Some(flow) => Some(flow.clone()),
        None => load_launch_flow(state, flow_id).await?,
    };
    let Some(flow) = flow else {
        return Ok(None);
    };
    let mut graph = TurnRoundFlowEngine
        .compile_config_to_graph(&flow)
        .map_err(|err| unprocessable_field("flow_id", "flow_invalid", err.to_string()))?;
    let file_graph = graph.clone();
    let mut errors = Vec::new();
    // A start's repeat holds text (rules and their reasons) that the records keep.
    if let Err(mut err) = ensure_no_secret(&req.repeat) {
        err.field = format!("repeat.{}", err.field);
        errors.push(err);
    }
    errors.extend(repeat_start_errors(&flow, req));
    for (idx, change) in req.node_overrides.iter().flatten().enumerate() {
        let prefix = format!("node_overrides.{idx}.changes");
        if let Err(mut err) = ensure_no_secret(&change.changes) {
            err.field = format!("{prefix}.{}", err.field);
            errors.push(err);
        }
        errors.extend(agent_override_option_errors(&prefix, &change.changes));
        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == change.node_id) {
            let meta = node.ui_meta.get_or_insert_with(FlowNodeUiMeta::default);
            meta.override_patch = Some(layer_override(
                meta.override_patch.as_ref(),
                &change.changes,
            ));
        } else {
            errors.push(field_err(
                format!("node_overrides.{idx}.node_id"),
                "node_not_in_flow",
                format!("Node '{}' is not in this flow", change.node_id),
            ));
        }
    }
    // What the flow takes (HANDOVER-03B): no secret, and each value it needs.
    if let Err(mut err) = ensure_no_secret(&req.given_values) {
        err.field = format!("given_values.{}", err.field);
        errors.push(err);
    }
    // A start's values are bounded (STUDIO-02); a child's come from its step, bounded there.
    if frozen.is_none() {
        errors.extend(given_bound_errors(req.given_values.as_ref()));
    }
    let given = |name: &str| (req.given_values.as_ref()).and_then(|g| g.get(name));
    for take in flow.interface.as_deref().map_or(&[][..], |i| &i.takes) {
        if take.required && given(&take.name).is_none_or(|v| v.trim().is_empty()) {
            errors.push(field_err(
                format!("given_values.{}", take.name),
                flow_engine::handover::MISSING_REQUIRED_GIVEN,
                format!("The flow needs a value for '{}'", take.name),
            ));
        }
    }
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session launch validation failed",
            errors,
        ));
    }

    let agents = load_agents_vec_for_scope(state, req.project_id.as_ref()).await?;
    let by_id: BTreeMap<AgentId, AgentProfile> =
        agents.iter().map(|a| (a.id.clone(), a.clone())).collect();
    let settings_file = WorkspacePaths::of(root).settings_file;
    let node_ids: BTreeSet<NodeId> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    let elsewhere = read_disabled_nodes_for_flow(&settings_file, flow_id).await;
    let elsewhere: Vec<NodeId> = project_disabled.iter().cloned().chain(elsewhere).collect();
    let off_by_design = off_by_flow_design(&file_graph, req, elsewhere.iter().cloned());
    let disabled = effective_disabled_nodes(&mut graph, req, elsewhere);
    let harnesses: BTreeMap<HarnessId, HarnessDescriptor> = state
        .harness_registry
        .descriptors()
        .into_iter()
        .map(|d| (d.harness_id.clone(), d))
        .collect();
    let detections = state.detection_cache.get().await;
    // Detection lists every CLI it looked for, so an empty list means it has not run.
    let detected = !detections.is_empty();
    let installed: BTreeSet<HarnessId> = (detections.into_iter())
        .filter(|d| d.installed)
        .map(|d| d.harness_id)
        .collect();
    let holds: Vec<LimitHold> = state
        .limit_holds
        .list()
        .await
        .into_iter()
        .map(limit_hold_of)
        .collect();
    let server_url = read_local_model_server_url(&state.data_dir)
        .await
        .and_then(|raw| validate_local_server_url(&raw).ok());
    let is_local = |p: &AgentProfile| match &p.runtime {
        AgentRuntimeConfig::CliHarness { model, .. } => model.starts_with(LOCAL_MODEL_PREFIX),
        AgentRuntimeConfig::CustomProgram { model_hint, .. } => model_hint
            .as_deref()
            .is_some_and(|m| m.starts_with(LOCAL_MODEL_PREFIX)),
    };
    let uses_local = graph.nodes.iter().any(|n| {
        matches!(&n.kind, NodeKind::Agent { agent_id: Some(id), .. } if by_id.get(id).is_some_and(is_local))
    });
    let local_server = match server_url.filter(|_| uses_local) {
        Some(url) => probe_local_server(&url).await,
        None => LocalServerProbe::NotConfigured,
    };
    let skipped = skipped_step_ids(&flow, req);
    // The asset workers that cannot work here (their CLI, the Library tools ready here) are
    // turned off for this start, and the values given must still route each step somewhere.
    let tools = crate::library_probe::ready_tools_for(&graph, &by_id, &state.data_dir, root);
    let tools = tools.await;
    let mut validation = ValidationContext {
        agents: &by_id,
        harnesses: &harnesses,
        installed_harnesses: &installed,
        disabled_nodes: &disabled,
    };
    let found = detected.then_some(&installed);
    let auto_off = evaluate_start_node_availability(&graph, &validation, &tools, found);
    let mut disabled = disabled.clone();
    disabled.extend(auto_off.iter().map(|a| a.node_id.clone()));
    validation.disabled_nodes = &disabled;
    let facts = PreflightFacts {
        graph: &graph,
        validation: &validation,
        skipped_step_ids: &skipped,
        yolo_enabled: req.yolo_enabled,
        limit_holds: &holds,
        local_server: &local_server,
        now_utc_ms: now_utc_ms(),
        repeat: resolved_repeat(flow.repeat.as_ref(), req.repeat.as_ref()),
        off_by_design: &off_by_design,
    };
    let given = req.given_values.clone().unwrap_or_default();
    let report = evaluate_start_preflight(&facts, auto_off, &given);
    Ok(Some(FlowLaunch {
        flow,
        agents,
        report,
        disabled,
        node_ids,
    }))
}

/// A start gives at most [`GIVEN_VALUES_MAX`] values of at most [`GIVEN_VALUE_MAX_CHARS`]
/// characters each.
pub(super) fn given_bound_errors(
    given: Option<&BTreeMap<String, String>>,
) -> Vec<FieldValidationError> {
    let Some(given) = given else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    if given.len() > GIVEN_VALUES_MAX {
        errors.push(field_err(
            "given_values",
            "too_many_given_values",
            format!("A start gives at most {GIVEN_VALUES_MAX} values"),
        ));
    }
    let long = given
        .iter()
        .filter(|(_, v)| v.chars().count() > GIVEN_VALUE_MAX_CHARS);
    errors.extend(long.map(|(name, _)| {
        field_err(
            format!("given_values.{name}"),
            "given_value_too_long",
            format!("A value given is at most {GIVEN_VALUE_MAX_CHARS} characters"),
        )
    }));
    errors
}

/// Standard base64, with or without a `data:<mime>;base64,` prefix and padding.
fn decode_base64(raw: &str) -> Option<Vec<u8>> {
    let data = raw.split_once(";base64,").map_or(raw, |(_, d)| d).trim();
    if data.trim_end_matches('=').len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in data.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = ((acc << 6) | u32::from(v)) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xFF).ok()?);
        }
    }
    Some(out)
}

/// The MIME type of a `data:<mime>;base64,` prefix when it is an allow-listed passive type;
/// anything else (HTML, SVG, unknown) is stored as a download.
pub(crate) fn data_url_mime(raw: &str) -> Option<&'static str> {
    let mime = raw.strip_prefix("data:")?.split_once(";base64,")?.0;
    passive_mime(mime)
}

/// The launch's files, decoded and checked; nothing is written. A file is named by a plain
/// file name and carries its content as base64 in `path`.
pub(crate) fn decode_attachments(
    list: &[SessionAttachment],
) -> Result<Vec<(SessionAttachment, Vec<u8>)>, Spec002ApiError> {
    if list.len() > MAX_ATTACHMENTS {
        return Err(unprocessable_field(
            "attachments",
            "too_many_attachments",
            format!("At most {MAX_ATTACHMENTS} files can be attached"),
        ));
    }
    let (mut files, mut errors) = (Vec::new(), Vec::new());
    for (idx, file) in list.iter().enumerate() {
        let name = file.name.trim();
        if !is_single_normal_segment(name) || name.contains(['/', '\\', ':']) {
            errors.push(field_err(
                format!("attachments.{idx}.name"),
                "invalid_attachment_name",
                "An attachment is named by a plain file name",
            ));
            continue;
        }
        let bytes = Some(&file.path)
            .filter(|data| data.len() <= MAX_ATTACHMENT_BYTES / 3 * 4 + 128)
            .and_then(|data| decode_base64(data))
            .filter(|bytes| bytes.len() <= MAX_ATTACHMENT_BYTES);
        let Some(bytes) = bytes else {
            errors.push(field_err(
                format!("attachments.{idx}.path"),
                "invalid_attachment_data",
                format!("'{name}' must be base64 content of at most 10 MiB"),
            ));
            continue;
        };
        let checked = SessionAttachment {
            name: name.to_owned(),
            ..file.clone()
        };
        files.push((checked, bytes));
    }
    if errors.is_empty() {
        Ok(files)
    } else {
        Err(Spec002ApiError::unprocessable(
            "Attachment validation failed",
            errors,
        ))
    }
}

async fn put_launch_blob(
    store: &WorkspaceStore,
    bytes: &[u8],
    name: &str,
    kind: AssetKind,
    mime: &str,
) -> Result<AssetHandle, Spec002ApiError> {
    store
        .asset_store()
        .inner()
        .put_bytes(bytes, name, kind, mime, &NodeId::from(LAUNCH_PRODUCER))
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))
}

/// The name of the daemon's own stored copy of a finished-spec brief among the launch's files.
const LAUNCH_SPEC_NAME: &str = "spec.md";

/// The files the person attached at launch, without the daemon's own copy of a finished-spec
/// brief: that copy is the brief itself, pushed last by [`store_launch_blobs`].
pub(crate) fn attached_by_person(session: &Session) -> &[SessionAttachment] {
    let Some(launch) = session.launch_snapshot.as_ref() else {
        return &[];
    };
    let files = launch.attachments.as_deref().unwrap_or_default();
    let spec_copy = launch.input_is_spec == Some(true)
        && !session.brief.trim().is_empty()
        && files
            .last()
            .is_some_and(|f| f.name == LAUNCH_SPEC_NAME && matches!(f.kind, AssetKind::Text));
    match files.split_last() {
        Some((_, before)) if spec_copy => before,
        Some(_) | None => files,
    }
}

/// Puts the launch's flow, project settings, attachments and (when the brief is a finished
/// spec) the brief into the workspace CAS. Blobs are content-addressed and get no metadata
/// row here, so a blob of a launch that fails later is harmless and reused by the next one.
async fn store_launch_blobs(
    store: &WorkspaceStore,
    flow: &FlowConfigFile,
    brief: &str,
    req: &CreateSessionRequest,
    files: Vec<(SessionAttachment, Vec<u8>)>,
) -> Result<LaunchBlobs, Spec002ApiError> {
    let flow_json = serde_json::to_vec(flow).map_err(DaemonError::from)?;
    let json = "application/json";
    let flow_handle =
        put_launch_blob(store, &flow_json, "flow.json", AssetKind::Text, json).await?;
    let settings_hash = match tokio::fs::read(&store.paths().settings_file).await {
        Ok(bytes) => {
            let handle = put_launch_blob(store, &bytes, "settings.json", AssetKind::Text, json);
            Some(handle.await?.hash)
        }
        Err(_) => None,
    };
    let mut files = files;
    if req.input_is_spec == Some(true) && !brief.trim().is_empty() {
        let spec = SessionAttachment {
            name: LAUNCH_SPEC_NAME.to_owned(),
            path: String::new(),
            kind: AssetKind::Text,
            hash: None,
        };
        files.push((spec, brief.as_bytes().to_vec()));
    }
    let mut blobs = LaunchBlobs {
        attachments: Vec::new(),
        handles: vec![flow_handle.clone()],
        flow_hash: flow_handle.hash,
        settings_hash,
    };
    for (file, bytes) in files {
        let mime = data_url_mime(&file.path).unwrap_or("application/octet-stream");
        let handle = put_launch_blob(store, &bytes, &file.name, file.kind, mime).await?;
        blobs.attachments.push(SessionAttachment {
            path: format!("/api/assets/{}", handle.hash),
            hash: Some(handle.hash.clone()),
            ..file
        });
        blobs.handles.push(handle);
    }
    Ok(blobs)
}

/// The YOLO switches a session puts in force, worked out alike for preflight, create, start
/// and a session turned on again: the chosen ones (the request's, else the last launch's),
/// else the project's, else the flow's default (its graph's, then its settings'), else the
/// user's `default_yolo`. A legacy "YOLO on" with no switches chosen therefore means the
/// flow's defaults.
pub(super) async fn launch_yolo(
    state: &AppState,
    chosen: Option<&YoloConfig>,
    project: Option<&YoloConfig>,
    flow_id: Option<&FlowId>,
    flow: Option<&FlowConfigFile>,
    user: Option<&YoloConfig>,
) -> YoloConfig {
    let graph = match flow_id {
        Some(id) => resolve_flow_graph_for_lookup(state, id).await,
        None => None,
    };
    let graph_yolo = graph.and_then(|g| g.ui_meta).and_then(|m| m.default_yolo);
    let settings_yolo = flow.and_then(|f| f.settings.as_ref()).map(|s| YoloConfig {
        auto_resolve_gates: s.auto_resolve_gates.clone(),
        auto_answer_questions: s.auto_answer_questions,
    });
    let flow_default = resolve_yolo_config(None, graph_yolo.as_ref(), settings_yolo.as_ref(), None);
    resolve_yolo_config(chosen, project, Some(&flow_default), user)
}

/// The user's settings file; an unreadable one sets nothing, so a launch never fails on it.
pub(super) async fn user_settings(state: &AppState) -> flow_contracts::AppSettings {
    crate::settings::read_user_settings(&state.data_dir)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = ?err, "user settings unreadable; launch ignores them");
            flow_contracts::AppSettings::default()
        })
}

/// `yolo` with both switches spelled out, when one of them is on: YOLO is on exactly then.
pub(super) fn yolo_in_force(yolo: &YoloConfig) -> Option<YoloConfig> {
    let gates = yolo.auto_resolve_gates.clone().unwrap_or_default();
    let answer = yolo.auto_answer_questions.unwrap_or(false);
    (!gates.is_empty() || answer).then_some(YoloConfig {
        auto_resolve_gates: Some(gates),
        auto_answer_questions: Some(answer),
    })
}

/// Logs `yolo` as the session's switches in force from its next pass on.
pub(super) async fn log_yolo(
    events: &crate::event_store::WorkspaceEventStore,
    session: &Session,
    yolo: Option<&YoloConfig>,
) -> Result<(), DaemonError> {
    let latest = events.latest_settings(&session.id).await?;
    let mut settings = latest.unwrap_or(FlowSettings {
        delivery_policy: Some(session.delivery_policy),
        commit_author_mode: Some(session.commit_author_mode),
        ..FlowSettings::default()
    });
    settings.auto_resolve_gates = Some(
        yolo.and_then(|y| y.auto_resolve_gates.clone())
            .unwrap_or_default(),
    );
    settings.auto_answer_questions =
        Some(yolo.and_then(|y| y.auto_answer_questions).unwrap_or(false));
    let changed = SessionEvent::SettingsChanged {
        settings,
        by: Actor::User,
    };
    events
        .append(NewEvent::session(session.id.clone(), None, changed))
        .await?;
    Ok(())
}

/// Records that the session started, with the settings in force, and starts the session's
/// driver, which runs its steps in order. Failures are traced: the session is
/// already stored, and the log shows how far it got.
async fn start_launched_session(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: &Session,
    flow: &FlowConfigFile,
    req: &CreateSessionRequest,
    yolo: &YoloConfig,
    blobs: LaunchBlobs,
) {
    let base = flow.settings.clone().unwrap_or_default();
    let settings = FlowSettings {
        auto_resolve_gates: Some(yolo.auto_resolve_gates.clone().unwrap_or_default()),
        auto_answer_questions: Some(yolo.auto_answer_questions.unwrap_or(false)),
        max_rounds: req.max_rounds.or(base.max_rounds),
        delivery_policy: Some(session.delivery_policy),
        commit_author_mode: Some(session.commit_author_mode),
    };
    let Some(flow_id) = session.flow_id.clone() else {
        return;
    };
    let started = SessionEvent::SessionStarted {
        flow_id,
        flow_hash: blobs.flow_hash,
        project_id: session.project_id.clone(),
        project_settings_hash: blobs.settings_hash,
        settings,
    };
    let events = store.db().event_store();
    if let Err(err) = events
        .append(NewEvent::session(session.id.clone(), None, started))
        .await
    {
        tracing::warn!(session = %session.id, error = %err, "could not record the session start");
        return;
    }
    wake_driver(state, store, &session.id).await;
}

pub(crate) async fn preflight_session(
    State(state): State<AppState>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<Json<SessionPreflightResponse>, Spec002ApiError> {
    let (Some(project_id), Some(flow_id)) = (req.project_id.as_ref(), req.flow_id.as_ref()) else {
        return Err(unprocessable_field(
            "flow_id",
            "required",
            "A preflight needs a project and a flow",
        ));
    };
    let Some(entry) = state.db.get_workspace(project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    let store = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => Some(store),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => None,
    };
    let (record, prior) = match &store {
        Some(store) => (
            store.db().get_workspace_project().await?,
            store.db().list_sessions(None).await?,
        ),
        None => (None, Vec::new()),
    };
    let project_disabled = record
        .as_ref()
        .and_then(|r| r.settings.as_ref())
        .and_then(|s| s.disabled_node_ids.clone())
        .unwrap_or_default();
    let checked = check_flow_launch(&state, &entry.root_path, &project_disabled, &req, None);
    let Some(launch) = checked.await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Flow '{flow_id}' not found"
        )));
    };
    let project_yolo =
        (record.as_ref().and_then(|r| r.settings.as_ref())).and_then(|s| s.yolo.clone());
    let folders = record.map_or_else(
        || default_workspace_record(&entry.root_path, now_utc_ms(), project_id).linked_folders,
        |r| r.linked_folders,
    );
    let present: Vec<LinkedFolder> = probe_linked_folders(folders)
        .await
        .into_iter()
        .filter(|f| f.link_status != Some(FolderLinkStatus::NotFound))
        .collect();
    let existing: Vec<String> = present.iter().map(|f| f.id.clone()).collect();
    let mut defaults = compute_launch_defaults(
        &prior,
        Some(project_id),
        flow_id,
        &existing,
        &launch.node_ids,
    );
    let chosen = defaults.yolo.take();
    let flow = Some(&launch.flow);
    let user_yolo = user_settings(&state).await.default_yolo;
    let yolo = launch_yolo(
        &state,
        chosen.as_ref(),
        project_yolo.as_ref(),
        Some(flow_id),
        flow,
        user_yolo.as_ref(),
    );
    defaults.yolo = Some(yolo.await);
    let missing_git_identity = preflight_missing_identity(&state, flow_id, &launch, &present).await;
    Ok(Json(SessionPreflightResponse {
        missing_git_identity,
        defaults,
        inputs: launch.flow.inputs,
        report: launch.report,
    }))
}

// ─── SESSIONS ───────────────────────────────────────────────────────────────

pub(super) async fn list_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<axum::response::Response, Spec002ApiError> {
    use axum::response::IntoResponse;
    let project_id = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ProjectId::from);
    if query.cursor.is_some() || query.limit.is_some() {
        let limit = flow_contracts::PageParams {
            cursor: None,
            limit: query.limit,
        }
        .effective_limit();
        let top_only = query.top == Some(true);
        let cursor = query.cursor.as_deref();
        let archived = query.include_archived;
        let page = sessions_page(
            &state,
            project_id.as_ref(),
            cursor,
            limit,
            top_only,
            archived,
        );
        return Ok(Json(page.await?).into_response());
    }

    let sessions = list_sessions_across_workspaces(&state, project_id.as_ref()).await?;
    let top_only = query.top == Some(true);
    let sessions = (sessions.into_iter()).filter(|s| !top_only || s.child_of.is_none());
    let sessions = sessions.filter(|s| query.include_archived || s.archived_at_utc_ms.is_none());
    // A gone card branch shows as no branch, as on every route answering a session.
    let sessions = sessions.map(crate::card_git::present_card_git);
    let sessions = sessions.map(super::failures::present_failures);
    Ok(Json(sessions.collect::<Vec<_>>()).into_response())
}

pub(super) async fn create_session(
    State(state): State<AppState>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    Box::pin(create_session_as(state, req, None)).await
}

/// Creates (and for a flow launch starts) a session, marked with the trigger that started it.
pub(crate) async fn create_session_as(
    state: AppState,
    req: CreateSessionRequest,
    trigger_attribution: Option<TriggerAttribution>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    Box::pin(launch_session(state, req, trigger_attribution, None)).await
}

/// At most [`flow_contracts::MAX_GIVEN_BINDINGS`] values, each cut at a character to at most
/// [`flow_contracts::SUBFLOW_GIVEN_VALUE_MAX_BYTES`] bytes.
pub(super) fn capped_given(given: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let cut = |v: &str| {
        v[..v.floor_char_boundary(flow_contracts::SUBFLOW_GIVEN_VALUE_MAX_BYTES)].to_owned()
    };
    let all = given.iter().take(flow_contracts::MAX_GIVEN_BINDINGS);
    all.map(|(name, value)| (name.clone(), cut(value)))
        .collect()
}

/// What a child session starts with besides its request (NESTED-04): its link to the flow
/// step that starts it, its flow as its tree froze it, and the step's limits.
pub(crate) struct ChildLaunch {
    pub(crate) link: flow_contracts::ChildSessionLink,
    pub(crate) flow: FlowConfigFile,
    pub(crate) limits: Option<flow_contracts::session_runtime::SessionGuardLimits>,
}

/// Validated launch header extracted before touching any workspace store.
struct ValidatedLaunchRequest {
    flow_launch: bool,
    trimmed_title: String,
    project_id: ProjectId,
}

/// Phase 1: validates launch title, turns, attachments, and required project workspace.
fn validate_launch_request(
    req: &mut CreateSessionRequest,
) -> Result<ValidatedLaunchRequest, Spec002ApiError> {
    let mut errors = Vec::new();
    let flow_launch = req.turns.is_empty() && req.flow_id.is_some();
    if flow_launch {
        req.title = derive_session_title(Some(&req.title), &req.brief);
    }
    if !flow_launch && req.attachments.as_ref().is_some_and(|a| !a.is_empty()) {
        errors.push(field_err(
            "attachments",
            "flow_launch_only",
            "Files can only be attached when a flow is launched",
        ));
    }
    let trimmed_title = req.title.trim().to_owned();
    if trimmed_title.is_empty() {
        errors.push(FieldValidationError {
            field: "title".to_owned(),
            code: "required".to_owned(),
            message: "Session title is required".to_owned(),
        });
    }
    for (idx, turn) in req.turns.iter().enumerate() {
        if turn.title.trim().is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.title"),
                code: "required".to_owned(),
                message: "Turn title is required".to_owned(),
            });
        }
    }
    if req.project_id.is_none() {
        errors.push(FieldValidationError {
            field: "project_id".to_owned(),
            code: "required".to_owned(),
            message: "Session requires a project workspace".to_owned(),
        });
    }
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session validation failed",
            errors,
        ));
    }
    let Some(project_id) = req.project_id.clone() else {
        return Err(Spec002ApiError::internal("missing validated project_id"));
    };
    Ok(ValidatedLaunchRequest {
        flow_launch,
        trimmed_title,
        project_id,
    })
}

struct PreparedLaunchInputs {
    store: Arc<WorkspaceStore>,
    project_name: String,
    workspace_record: Option<crate::projects_db::WorkspaceProjectRecord>,
    launch: Option<FlowLaunch>,
    launch_files: Vec<(SessionAttachment, Vec<u8>)>,
    tree_flows: Option<Vec<flow_contracts::FrozenTreeFlow>>,
    now: i64,
    promote_spec_to_in_progress: bool,
    pinned_spec: Option<(flow_contracts::SpecId, u32, Vec<SpecDocument>)>,
    agents_vec: Vec<AgentProfile>,
    flow_graph: Option<FlowGraph>,
    resolved_bindings: Vec<SessionFolderBinding>,
    started_as: Vec<(String, flow_contracts::GitIdentity)>,
    /// The branches the start makes for the person, right before the session is written.
    new_branches: Vec<super::new_branch::BranchToMake>,
}

/// Phase 2: opens the workspace store, runs flow preflight, freezes any subflow tree, pins the
/// spec version, probes linked folders, and validates Git identity.
async fn prepare_launch_inputs(
    state: &AppState,
    req: &mut CreateSessionRequest,
    validated: &ValidatedLaunchRequest,
    child: Option<&ChildLaunch>,
) -> Result<PreparedLaunchInputs, Spec002ApiError> {
    let project_id = &validated.project_id;
    let Some(entry) = state.db.get_workspace(project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    let store = open_project_store_for_write(state, &entry.root_path).await?;
    let project_name = entry.name;
    let workspace_record = store.db().get_workspace_project().await?;

    // A flow launch (no hand-written turns): every check runs before anything is written.
    let launch = if req.turns.is_empty() {
        let project_disabled = workspace_record
            .as_ref()
            .and_then(|record| record.settings.as_ref())
            .and_then(|settings| settings.disabled_node_ids.clone())
            .unwrap_or_default();
        let frozen = child.map(|c| &c.flow);
        check_flow_launch(state, &entry.root_path, &project_disabled, req, frozen).await?
    } else {
        None
    };
    if validated.flow_launch && launch.is_none() {
        let flow_id = req
            .flow_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        return Err(unprocessable_field(
            "flow_id",
            "flow_not_found",
            format!("Flow '{flow_id}' not found"),
        ));
    }
    let mut launch_files = Vec::new();
    if let Some(launch) = &launch {
        let failed: Vec<_> = launch
            .report
            .checks
            .iter()
            .filter(|c| c.status == FolderPreflightStatus::Fail)
            .map(|c| {
                let field = c
                    .node_id
                    .as_ref()
                    .map_or_else(|| "flow_id".to_owned(), |n| format!("nodes.{n}"));
                let code = c.id.split(':').next().unwrap_or("preflight_failed");
                field_err(field, code, c.summary.clone())
            })
            .collect();
        if !failed.is_empty() {
            return Err(Spec002ApiError::unprocessable(
                "The flow cannot launch",
                failed,
            ));
        }
        launch_files = decode_attachments(req.attachments.as_deref().unwrap_or_default())?;
    }
    // A top session freezes every flow its tree runs, checked as a tree, before anything is
    // written; a child takes its flow from that set.
    let tree_flows = match (&launch, child) {
        (Some(l), None) if !flow_engine::subflow_validation::flow_uses(&l.flow).is_empty() => {
            Some(freeze_subflow_tree(&state.db, &state.data_dir, &l.flow).await?)
        }
        (Some(_) | None, _) => None,
    };

    let now = now_utc_ms();
    let mut promote_spec_to_in_progress = false;
    let pinned_spec = if let Some(ref spec_id) = req.spec_id {
        let detail = load_non_archived_spec(&store, spec_id, project_id).await?;
        let target_ver = req.spec_version.unwrap_or(detail.spec.current_version);
        let selected_ver = find_spec_version(&detail, target_ver)?;
        promote_spec_to_in_progress = detail.spec.status == ProjectSpecStatus::Draft;
        Some((
            spec_id.clone(),
            target_ver,
            version_docs_or_fallback(selected_ver),
        ))
    } else {
        None
    };

    let raw_folders = workspace_record.as_ref().map_or_else(
        || default_workspace_record(&entry.root_path, now, project_id).linked_folders,
        |record| record.linked_folders.clone(),
    );
    let linked_folders = probe_linked_folders(raw_folders).await;

    let agents_vec = load_agents_vec_for_scope(state, Some(project_id)).await?;
    let flow_graph = match (child, &req.flow_id) {
        (Some(c), _) => TurnRoundFlowEngine.compile_config_to_graph(&c.flow).ok(),
        (None, Some(flow_id)) => resolve_flow_graph_for_lookup(state, flow_id).await,
        (None, None) => None,
    };
    let mut flow_returns_code = false;
    if let (Some(flow_id), Some(base_graph)) = (req.flow_id.as_ref(), flow_graph.as_ref()) {
        let mut launch_graph = base_graph.clone();
        let agents_by_id: BTreeMap<AgentId, AgentProfile> = agents_vec
            .iter()
            .map(|agent| (agent.id.clone(), agent.clone()))
            .collect();
        let disabled_nodes = if let Some(l) = &launch {
            // Same layering as the launch check: a session re-enable clears the flow
            // file's switch in this graph too, so the folder rules see the run set.
            effective_disabled_nodes(&mut launch_graph, req, l.disabled.iter().cloned())
        } else {
            let project_disabled = workspace_record
                .as_ref()
                .and_then(|record| record.settings.as_ref())
                .and_then(|settings| settings.disabled_node_ids.clone())
                .unwrap_or_default();
            let flow_disabled =
                read_disabled_nodes_for_flow(&store.paths().settings_file, flow_id).await;
            effective_disabled_nodes(
                &mut launch_graph,
                req,
                project_disabled.into_iter().chain(flow_disabled),
            )
        };
        flow_returns_code = flow_outputs_code(&launch_graph, &agents_by_id, &disabled_nodes);
    }

    let validated_bindings = resolve_and_validate_session_folders(
        req.folder_bindings.take(),
        &linked_folders,
        flow_returns_code,
    )
    .await?;
    let chosen_targets = req.folder_target_branches.take();
    let chosen_folders: BTreeSet<String> = chosen_targets
        .iter()
        .flatten()
        .map(|(f, _)| f.clone())
        .collect();
    let mut resolved_bindings =
        apply_folder_target_branches(validated_bindings, chosen_targets, &linked_folders).await?;
    let new_branches = super::new_branch::plan_new_target_branches(
        &mut resolved_bindings,
        req.folder_new_branches.take(),
        &chosen_folders,
        &linked_folders,
        store.db(),
    )
    .await?;
    let started_as = if flow_returns_code {
        check_git_identity(state, &resolved_bindings, &linked_folders).await?
    } else {
        Vec::new()
    };

    Ok(PreparedLaunchInputs {
        store,
        project_name,
        workspace_record,
        launch,
        launch_files,
        tree_flows,
        now,
        promote_spec_to_in_progress,
        pinned_spec,
        agents_vec,
        flow_graph,
        resolved_bindings,
        started_as,
        new_branches,
    })
}

struct BuiltLaunchedSession {
    session: Session,
    yolo: YoloConfig,
    docs_to_materialize: Option<Vec<SpecDocument>>,
}

/// Phase 3: constructs the initial [`Session`], turns, YOLO/breakpoints/appetite defaults,
/// launch snapshot, and settings snapshot.
async fn build_launched_session(
    state: &AppState,
    req: &mut CreateSessionRequest,
    validated: ValidatedLaunchRequest,
    prepared: &mut PreparedLaunchInputs,
    trigger_attribution: Option<TriggerAttribution>,
    child: Option<ChildLaunch>,
) -> Result<BuiltLaunchedSession, Spec002ApiError> {
    let project_id = validated.project_id;
    let session_id = SessionId::generate();
    let turns: Vec<_> = if let Some(launch) = &prepared.launch {
        build_turns_from_flow(
            &session_id,
            &launch.flow,
            req,
            &launch.disabled,
            &launch.agents,
            TurnId::generate,
        )
    } else {
        let agents_map = load_agents_by_name_lower(state, Some(&project_id)).await?;
        std::mem::take(&mut req.turns)
            .into_iter()
            .enumerate()
            .map(|(idx, turn_input)| {
                let order_index = u32::try_from(idx).unwrap_or(u32::MAX);
                build_session_turn(&session_id, order_index, turn_input, &agents_map)
            })
            .collect()
    };

    let effective_skip_spec_turn = if prepared.pinned_spec.is_some() {
        Some(req.skip_spec_turn.unwrap_or(true))
    } else {
        req.skip_spec_turn
    };
    let (pinned_spec_id, pinned_spec_version, docs_to_materialize) =
        match prepared.pinned_spec.take() {
            Some((sid, ver, docs)) => (Some(sid), Some(ver), Some(docs)),
            None => (None, None, None),
        };

    // No switches chosen: the last launch's of this project and flow, as preflight shows.
    let last = match (&req.yolo, &req.flow_id) {
        (None, Some(flow_id)) => {
            let prior = prepared.store.db().list_sessions(None).await?;
            let none = BTreeSet::new();
            compute_launch_defaults(&prior, Some(&project_id), flow_id, &[], &none).yolo
        }
        (Some(_) | None, _) => None,
    };
    let project_yolo = (prepared
        .workspace_record
        .as_ref()
        .and_then(|r| r.settings.as_ref()))
    .and_then(|s| s.yolo.as_ref());
    let app_settings = user_settings(state).await;
    let yolo = launch_yolo(
        state,
        req.yolo.as_ref().or(last.as_ref()),
        project_yolo,
        req.flow_id.as_ref(),
        prepared.launch.as_ref().map(|l| &l.flow),
        app_settings.default_yolo.as_ref(),
    )
    .await;
    // A launch starts with the breakpoints of the last one of this flow unless the person
    // says not to; a trigger's session starts with none.
    let breakpoints = match (&req.flow_id, &trigger_attribution) {
        (Some(flow_id), None) if req.carry_over_breakpoints != Some(false) => {
            crate::breakpoints_routes::carried_over(prepared.store.db(), &project_id, flow_id)
                .await?
        }
        (Some(_) | None, _) => None,
    };
    // Cards at once: the project's preference, else the user's, resolved once here (D-066).
    let project_cards = (prepared
        .workspace_record
        .as_ref()
        .and_then(|r| r.settings.as_ref()))
    .and_then(|s| s.preferences.as_ref())
    .and_then(|p| p.default_max_parallel_cards);
    let cards_at_once_default = project_cards.or(app_settings.default_max_parallel_cards);
    let art_direction = match &prepared.launch {
        Some(_) => prepared
            .store
            .db()
            .get_art_direction()
            .await?
            .map(|(art, _, _)| art)
            .filter(|art| !art.is_empty()),
        None => None,
    };
    let tree_flows = prepared.tree_flows.take();
    let launch_snapshot = prepared.launch.as_ref().map(|l| SessionLaunchSnapshot {
        flow: l.flow.clone(),
        skipped_step_ids: l.report.skipped_step_ids.clone(),
        yolo: req.yolo.clone(),
        max_rounds: req.max_rounds,
        repeat: req.repeat.clone(),
        cards_by: req.cards_by,
        input_is_spec: req.input_is_spec,
        selected_folder_ids: req.selected_folder_ids.clone(),
        named_inputs: req.named_inputs.clone(),
        node_overrides: req.node_overrides.clone(),
        disabled_node_ids: Some(l.disabled.iter().cloned().collect()),
        chosen_disabled_node_ids: req.disabled_node_ids.clone(),
        attachments: None,
        default_max_parallel_cards: cards_at_once_default,
        resolved_yolo: Some(yolo.clone()),
        tree_flows,
        given_values: req.given_values.as_ref().map(capped_given),
        art_direction,
        launched_at_utc_ms: prepared.now,
    });
    let delivery_policy = req.delivery_policy.unwrap_or_default();
    let commit_author_mode = req.commit_author_mode.unwrap_or_default();
    let settings_snapshot = match &launch_snapshot {
        Some(snap) => {
            let choices = (&delivery_policy, &commit_author_mode);
            launch_settings(state, &prepared.store, &project_id, snap, choices).await?
        }
        None => None,
    };
    // The appetite: Auto unless one is chosen. A chosen size holds as it is. With the
    // specification step skipped, Auto takes the size the specification names (Medium when it
    // names none): a pinned one's first document, else a brief that is the specification.
    // Otherwise it waits for the specification step.
    use flow_contracts::AppetiteChoice;
    let appetite = req.appetite.unwrap_or_default();
    let pinned_spec_text = (docs_to_materialize.as_ref())
        .filter(|_| effective_skip_spec_turn == Some(true))
        .map(|docs| docs.first().map_or("", |d| d.content.as_str()));
    // The flow's specification step itself was skipped, not merely some step.
    let skipped = prepared.launch.as_ref().is_some_and(|l| {
        let spec = flow_engine::session_engine::appetite_plan::spec_step(&l.flow.turns);
        spec.is_some_and(|s| l.report.skipped_step_ids.contains(&s.id))
    });
    let brief_spec = (skipped && req.input_is_spec == Some(true)).then_some(req.brief.as_str());
    let resolved_appetite = match (appetite, pinned_spec_text.or(brief_spec)) {
        (AppetiteChoice::Auto, Some(spec)) => Some(
            flow_engine::session_engine::appetite::resolve_appetite(appetite, Some(spec))
                .unwrap_or(AppetiteChoice::Medium),
        ),
        (AppetiteChoice::Auto, None) => None,
        (AppetiteChoice::Small | AppetiteChoice::Medium | AppetiteChoice::Large, _) => {
            Some(appetite)
        }
    };
    let (child_of, guard_limits) = match child {
        Some(c) => (Some(c.link), c.limits),
        None => (None, None),
    };
    let mut session = Session {
        child_of,
        round_team: None,
        first_estimate: None,
        current_estimate: None,
        appetite: Some(appetite),
        resolved_appetite,
        appetite_warned_at_utc_ms: None,
        repeat_state: None,
        stop: None,
        first_version_at_utc_ms: None,
        blocked_by: None,
        breakpoints,
        step_mode: None,
        trigger_attribution,
        after_restart: None,
        max_parallel_cards: None,
        yolo: yolo_in_force(&yolo).filter(|_| req.yolo_enabled),
        // A session without a launch snapshot keeps its launch-time switches here (D-066).
        launch_yolo: launch_snapshot.is_none().then(|| yolo.clone()),
        id: session_id,
        project_id: Some(project_id),
        flow_id: req.flow_id.clone(),
        project_name: std::mem::take(&mut prepared.project_name),
        title: validated.trimmed_title,
        brief: std::mem::take(&mut req.brief),
        status: SessionStatus::Paused,
        yolo_enabled: req.yolo_enabled && yolo_in_force(&yolo).is_some(),
        delivered_round: 0,
        current_round: 1,
        delivery_policy,
        commit_author_mode,
        active_turn_id: None,
        linked_run_id: None,
        spec_id: pinned_spec_id,
        spec_version: pinned_spec_version,
        skip_spec_turn: effective_skip_spec_turn,
        skip_optional_steps: req.skip_optional_steps,
        folder_bindings: Some(std::mem::take(&mut prepared.resolved_bindings)),
        launch_snapshot,
        settings_snapshot,
        pause_reason: None,
        paused_at_utc_ms: None,
        work_stopped_at_utc_ms: None,
        finishing_runs_count: None,
        finished_by_user_at_utc_ms: None,
        guard_limits,
        turns,
        cards: Vec::new(),
        timeline: Vec::new(),
        assets: Vec::new(),
        created_at_utc_ms: prepared.now,
        updated_at_utc_ms: prepared.now,
        protected_documents: None,
        spec_unchecked: None,
        active_nodes: None,
        card_failures: None,
        check_offers: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };

    let turns_to_skip = select_turns_to_skip_for_spec(
        &session,
        prepared.flow_graph.as_ref(),
        &prepared.agents_vec,
        effective_skip_spec_turn == Some(true),
        req.skip_optional_steps == Some(true),
    );
    for turn in &mut session.turns {
        if turns_to_skip.contains(&turn.id) {
            apply_turn_status_transition(turn, TurnStatus::Skipped, prepared.now);
        }
    }
    session.active_turn_id = session
        .turns
        .iter()
        .find(|t| {
            matches!(
                t.status,
                TurnStatus::Pending | TurnStatus::WaitingForYou | TurnStatus::Running
            )
        })
        .map(|t| t.id.clone());
    session.current_round = session
        .active_turn_id
        .as_ref()
        .and_then(|aid| session.turns.iter().find(|t| &t.id == aid))
        .or_else(|| session.turns.first())
        .map_or(1, |t| t.round);
    session.status = compute_session_status(&session.turns, &session.cards);

    Ok(BuiltLaunchedSession {
        session,
        yolo,
        docs_to_materialize,
    })
}

/// The one start of a session, a top session's ([`create_session_as`]) or a child's
/// (`child`, from a flow step's [`crate::subflow_driver::SubFlowDriver`]).
pub(crate) async fn launch_session(
    state: AppState,
    mut req: CreateSessionRequest,
    trigger_attribution: Option<TriggerAttribution>,
    child: Option<ChildLaunch>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    // Every session start passes here, a trigger's included (FTR-CONSENT).
    crate::disclaimer::require_accepted(&state).await?;
    let validated = validate_launch_request(&mut req)?;
    let mut prepared = prepare_launch_inputs(&state, &mut req, &validated, child.as_ref()).await?;
    let BuiltLaunchedSession {
        mut session,
        yolo,
        docs_to_materialize,
    } = build_launched_session(
        &state,
        &mut req,
        validated,
        &mut prepared,
        trigger_attribution,
        child,
    )
    .await?;

    // Content-addressed blobs: one left behind by a launch that fails below is harmless.
    let blobs = match (&prepared.launch, session.launch_snapshot.as_mut()) {
        (Some(l), Some(snapshot)) => {
            let launch_files = std::mem::take(&mut prepared.launch_files);
            let blobs =
                store_launch_blobs(&prepared.store, &l.flow, &session.brief, &req, launch_files)
                    .await?;
            snapshot.attachments =
                (!blobs.attachments.is_empty()).then(|| blobs.attachments.clone());
            Some(blobs)
        }
        (Some(_) | None, _) => None,
    };

    if let Some(ref docs) = docs_to_materialize {
        materialize_session_spec_docs(prepared.store.paths(), &session.id, None, docs).await?;
    }

    let handles = blobs.as_ref().map_or(&[][..], |b| b.handles.as_slice());
    // The person's new branches are made last, so a refused start leaves none behind.
    let saved = match super::new_branch::make_branches(&prepared.new_branches).await {
        Ok(()) => {
            let db = prepared.store.db();
            let promote = prepared.promote_spec_to_in_progress;
            let saved = db.create_launched_session(&session, handles, promote).await;
            if saved.is_err() {
                super::new_branch::take_back(&prepared.new_branches).await;
            }
            saved.map_err(Spec002ApiError::from)
        }
        Err(err) => Err(err),
    };
    let created = match saved {
        Ok(saved) => saved,
        Err(err) => {
            if docs_to_materialize.is_some()
                && let Ok(session_dir) =
                    session_dir_in_workspace(prepared.store.paths(), &session.id)
            {
                let _ = tokio::fs::remove_dir_all(session_dir).await;
            }
            return Err(err);
        }
    };
    state
        .git_identity
        .record_started(&created.id, prepared.started_as);
    if created.launch_snapshot.is_none()
        && let Some(default_pins) = prepared
            .flow_graph
            .as_ref()
            .and_then(|graph| graph.ui_meta.as_ref())
            .and_then(|meta| meta.default_pins.as_deref())
    {
        prepared
            .store
            .db()
            .init_session_pins(&created.id, default_pins, created.created_at_utc_ms)
            .await?;
    }
    if let (Some(l), Some(blobs)) = (&prepared.launch, blobs) {
        start_launched_session(
            &state,
            &prepared.store,
            &created,
            &l.flow,
            &req,
            &yolo,
            blobs,
        )
        .await;
    }
    Ok((StatusCode::CREATED, Json(created)))
}

/// Each agent's prompt, model and effort and the flow's settings as this launch resolves them,
/// kept on the session so it can be compared after later edits (COMPARE-02).
/// The session's settings snapshot, by the run path's own resolution
/// ([`flow_engine::session_compare::settings_snapshot`]).
async fn launch_settings(
    state: &AppState,
    store: &WorkspaceStore,
    project_id: &ProjectId,
    launch: &SessionLaunchSnapshot,
    (delivery, commit_author): (
        &flow_contracts::DeliveryPolicy,
        &flow_contracts::CommitAuthorMode,
    ),
) -> Result<Option<flow_contracts::SessionSettingsSnapshot>, Spec002ApiError> {
    let mut agents = state.db.list_agents().await?;
    agents.extend(store.db().list_project_agents(project_id).await?);
    let bindings = store.db().get_project_flow_bindings(project_id).await?;
    // The project's agent changes as each run of the session reads them (OVERRIDES-02).
    let (project_all, project_rows) =
        crate::run_manager::read_project_agent_changes(&store.paths().settings_file).await;
    let harnesses = flow_engine::descriptors_by_id(state.harness_registry.as_ref());
    let choices = flow_engine::session_compare::LaunchChoices {
        delivery,
        commit_author,
        bindings: &bindings,
        project: flow_engine::ProjectAgentChanges {
            all_agents: project_all.as_ref(),
            by_agent: &project_rows,
        },
        harnesses: &harnesses,
    };
    Ok(flow_engine::session_compare::settings_snapshot(
        launch, &agents, &choices,
    ))
}
