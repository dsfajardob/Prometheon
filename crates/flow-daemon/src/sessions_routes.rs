#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode, header},
    routing::{delete, get, patch, post},
};
use flow_contracts::session_runtime::{
    Actor, CardDependencyEdit, GateConflict, GateConflictReason, GateDecision, GateDecisionRecord,
    LimitHoldReason, LimitHoldSummary, PauseReason, ReturnCardRequest, SessionCommand,
};
use flow_contracts::{
    APP_BRANCH_PREFIX, AddCardDependencyRequest, AgentId, AgentOverride, AgentProfile,
    AgentRuntimeConfig, AssetHandle, AssetKind, AssetStore, AttemptEnd, AvailableRoutesResponse,
    Blake3Hash, BoardColumn, CardExecutionState, CardId, CardMoveReason, CopySessionDocsRequest,
    CopySessionDocsResponse, CreateSessionCardRequest, CreateSessionRequest,
    CreateSessionTurnInput, EventStore, FieldValidationError, FlowConfigFile, FlowEngineBackend,
    FlowGraph, FlowId, FlowNodeUiMeta, FlowSettings, FolderAccessMode, FolderLinkStatus,
    FolderPreflightStatus, HarnessDescriptor, HarnessId, LinkedFolder, LocalServerProbe, NewEvent,
    NodeId, NodeKind, OutputContract, OutputKind, ProjectId, ProjectSpecDetail, ProjectSpecStatus,
    ProjectSpecVersion, ReviseSessionSpecRequest, ReviseSessionSpecResponse, RouteTarget,
    SESSION_TEMPLATE_FILE_SCHEMA_VERSION, Session, SessionAttachment, SessionCard,
    SessionCheckpoint, SessionEvent, SessionFolderBinding, SessionId, SessionLaunchSnapshot,
    SessionPlanResponse, SessionPreflightReport, SessionPreflightResponse, SessionStatus,
    SessionTemplateConfigFile, SessionTemplateDocument, SessionTurn, SpecDocument, StepId,
    StepMode, SyncTurnCardsRequest, ToolGrantSet, TriggerAttribution, TurnConversationItem, TurnId,
    TurnOutputRecord, TurnStatus, UpdateSessionCardRequest, UpdateSessionRequest,
    UpdateSessionTurnRequest, UpdateSessionYoloRequest, WorkspacePaths, YoloConfig,
    generate_prefixed_ulid, is_safe_relative_path, now_utc_ms,
};
use flow_contracts::{
    DEFAULT_KEPT_ROUNDS, GIVEN_VALUE_MAX_CHARS, GIVEN_VALUES_MAX, SessionRoundsResponse,
    SessionStop, StopCause, StopRoundsRequest, StopWhen,
};
use flow_engine::{
    DEFAULT_SPEC_DOC_PATH, LOCAL_MODEL_PREFIX, LimitHold, LimitWhy, PreflightFacts,
    TurnRoundFlowEngine, ValidationContext, build_turns_from_flow, compute_launch_defaults,
    derive_session_title, effective_disabled_nodes, flow_outputs_code,
    map_spec_documents_for_session, normalize_spec_doc_path, off_by_flow_design, passive_mime,
    plan_spec_revision,
    session_engine::{
        availability::evaluate_start_node_availability,
        card_loop::loop_limit,
        cards::{CardLocked, Mover, check_delete, check_edit, check_move},
        gates::EngineGate,
        launch::evaluate_start_preflight,
        lifecycle::{
            Lifecycle, LifecycleError, LifecycleRequest, is_ended, keep_block, transition,
        },
        progress::{
            active_nodes, round_selection, running_card_runs, turn_card_progress, works_on_cards,
        },
        rounds::{
            RepeatProblem, repeat_problem_text, repeat_problems, resolved_repeat, round_plan,
        },
        routing::{
            available_routes, blocking_step, checks_owners, draft_owner, owner_hint, same_owner,
        },
        run_graph::{session_run_graph, turn_steps},
        spec_check::{CheckContext, CheckEffect, CheckEvent, record_unchecked, step_check},
        state::SessionState,
        tree::parent_resume_lifts,
        waves::{compute_waves, validate_card_dependency_graph},
        yolo::resolve_yolo_config,
    },
    skipped_step_ids, validate_card_folder_scope, validate_folderless_session,
    validate_linked_card_groups, validate_local_server_url, validate_spec_documents,
};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::{
    agent_configs::preconfigured_agent_profiles,
    definitions::{
        definition_sort_key, ensure_no_secret, load_session_definition_entries, parse_json_defs,
        scan_json_defs,
    },
    error::{DaemonError, Spec002ApiError},
    flow_configs::{
        freeze_subflow_tree, list_flow_template_graphs, load_flow_at, read_disabled_nodes_for_flow,
    },
    folder_probe::{list_branches_readonly, probe_existing_folder},
    gates_routes::GateRouteError,
    git_identity_cache::LaunchBlocker,
    overrides_routes::agent_override_option_errors,
    projects_db::WorkspaceListEntry,
    projects_routes::{
        default_workspace_record, list_agents_for_scope, open_project_store_for_write,
    },
    routes::AppState,
    session_driver::{
        Answer, RUN_GONE, ReturnCardOutcome, StoredCheck, edit_session, findings_note,
        remove_cards, remove_session_card_worktrees,
    },
    session_estimates::refreshed_session,
    session_storage::SessionStorage,
    sessions_db::{
        RETRY_THE_CHECK, WENT_ON_UNCHECKED, apply_turn_status_transition, build_session_turn,
        card_with_branch_of, check_answer_gate, compute_session_status, find_next_active_turn_id,
        free_card_code, gate_closed_by, keeps_ended_status, make_turn_activity_item,
        next_card_code,
    },
    settings::read_local_model_server_url,
    settings_routes::probe_local_server,
    stored_files::definition_file_body,
    workspace_stores::{ORPHANED_RUN_REASON, WorkspaceLookup, WorkspaceSearch, WorkspaceStore},
};

const SESSION_TEMPLATES_SUBDIR: &str = "session-templates";

#[derive(Debug, Deserialize)]
struct ListSessionsQuery {
    project_id: Option<String>,
    /// With `cursor` or `limit` the answer is one page (`PagedResponse<Session>`); with
    /// neither, every session as before (SEARCH-03).
    cursor: Option<String>,
    limit: Option<u32>,
    /// `true` lists only top sessions (no session inside another); omitted lists all.
    top: Option<bool>,
    /// `true` lists archived sessions too; they are left out by default.
    #[serde(default)]
    include_archived: bool,
}

/// One page of a list across the workspaces: `project_id` holds it to one, `cursor` is the
/// `next_cursor` of the page before.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageQuery {
    project_id: Option<ProjectId>,
    session_id: Option<SessionId>,
    run_id: Option<flow_contracts::RunId>,
    cursor: Option<String>,
    limit: Option<u32>,
}

impl PageQuery {
    fn limit(&self) -> u32 {
        let page = flow_contracts::PageParams {
            cursor: None,
            limit: self.limit,
        };
        page.effective_limit()
    }
}

/// The keyset of a `<ms>:<id>` cursor of a page of sessions or runs.
fn keyset(cursor: Option<&str>) -> Result<Option<(i64, String)>, Spec002ApiError> {
    let Some(raw) = cursor else { return Ok(None) };
    let parsed = raw
        .split_once(':')
        .and_then(|(ms, id)| Some((ms.parse().ok()?, id.to_owned())));
    parsed
        .filter(|(_, id)| !id.is_empty())
        .map(Some)
        .ok_or_else(|| {
            let message = "The cursor is not one a page answered.".to_owned();
            Spec002ApiError::unprocessable(
                message.clone(),
                vec![field_err("cursor", "invalid", message.clone())],
            )
        })
}

/// The months of a page in order (UTC): where each starts and how many items it holds.
fn page_months(times: impl Iterator<Item = i64>) -> Vec<flow_contracts::PageMonth> {
    let mut out: Vec<flow_contracts::PageMonth> = Vec::new();
    for (i, ms) in times.enumerate() {
        let (y, m, _) = flow_engine::activity_calendar::civil_from_days(ms.div_euclid(86_400_000));
        let month = format!("{y:04}-{m:02}");
        match out.last_mut() {
            Some(last) if last.month == month => last.count += 1,
            Some(_) | None => out.push(flow_contracts::PageMonth {
                month,
                first_index: u32::try_from(i).unwrap_or(u32::MAX),
                count: 1,
            }),
        }
    }
    out
}

/// A page of `items` read one past `limit`: the first `limit`, the cursor after the last one
/// when there were more, and their months.
fn finish_page<T>(
    mut items: Vec<T>,
    limit: u32,
    cursor: impl Fn(&T) -> String,
    time: impl Fn(&T) -> i64,
) -> flow_contracts::PagedResponse<T> {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let more = items.len() > limit;
    items.truncate(limit);
    let next_cursor = items.last().filter(|_| more).map(cursor);
    let months = Some(page_months(items.iter().map(time)));
    flow_contracts::PagedResponse {
        items,
        next_cursor,
        months,
    }
}

/// The workspaces a page reads: the one of `project_id`, or every known one with a store.
async fn page_stores(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<(WorkspaceListEntry, Arc<WorkspaceStore>)>, Spec002ApiError> {
    let mut out = Vec::new();
    for entry in state.db.list_workspaces().await? {
        if project_id.is_some_and(|p| *p != entry.id) {
            continue;
        }
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            out.push((entry, store));
        }
    }
    Ok(out)
}

/// One page of sessions, newest change first, across the workspaces.
async fn sessions_page(
    state: &AppState,
    project_id: Option<&ProjectId>,
    cursor: Option<&str>,
    limit: u32,
    top_only: bool,
    include_archived: bool,
) -> Result<flow_contracts::PagedResponse<Session>, Spec002ApiError> {
    let after = keyset(cursor)?;
    let mut sessions = Vec::new();
    for (entry, store) in page_stores(state, project_id).await? {
        let named = Some((&entry.id, entry.name.as_str()));
        let read = store
            .db()
            .list_sessions_page(named, after.clone(), limit + 1, top_only, include_archived)
            .await?;
        sessions.extend(read.into_iter().map(crate::card_git::present_card_git));
    }
    sessions.sort_by(|a, b| {
        b.updated_at_utc_ms
            .cmp(&a.updated_at_utc_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    let cursor = |s: &Session| format!("{}:{}", s.updated_at_utc_ms, s.id);
    Ok(finish_page(sessions, limit, cursor, |s| {
        s.updated_at_utc_ms
    }))
}

/// `GET /api/runs`: one page of runs, the newest start first, across the workspaces.
async fn list_runs_page(
    State(state): State<AppState>,
    Query(q): Query<PageQuery>,
) -> Result<Json<flow_contracts::PagedResponse<flow_contracts::RunSummary>>, Spec002ApiError> {
    let (after, limit) = (keyset(q.cursor.as_deref())?, q.limit());
    let mut runs = Vec::new();
    for (_, store) in page_stores(&state, q.project_id.as_ref()).await? {
        runs.extend(store.db().list_runs_page(after.clone(), limit + 1).await?);
    }
    runs.sort_by(|a, b| {
        b.started_at_ms
            .cmp(&a.started_at_ms)
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    let started =
        |r: &flow_contracts::RunSummary| i64::try_from(r.started_at_ms).unwrap_or(i64::MAX);
    let cursor = |r: &flow_contracts::RunSummary| format!("{}:{}", r.started_at_ms, r.run_id);
    Ok(Json(finish_page(runs, limit, cursor, started)))
}

/// `GET /api/events?project_id=`: one page of a workspace's stored events, oldest first,
/// `cursor` the last `seq` read (optionally those of one session or run).
async fn list_events_page(
    State(state): State<AppState>,
    Query(q): Query<PageQuery>,
) -> Result<Json<flow_contracts::PagedResponse<flow_contracts::StoredEvent>>, Spec002ApiError> {
    let Some(project_id) = q.project_id.as_ref() else {
        let message = "Events are read one project at a time.".to_owned();
        let field = field_err("project_id", "required", message.clone());
        return Err(Spec002ApiError::unprocessable(message, vec![field]));
    };
    let since = match q.cursor.as_deref() {
        None => 0,
        Some(raw) => raw.parse::<u64>().map_err(|_| {
            let message = "The cursor is not one a page answered.".to_owned();
            Spec002ApiError::unprocessable(
                message.clone(),
                vec![field_err("cursor", "invalid", message.clone())],
            )
        })?,
    };
    let filter = flow_contracts::EventFilter {
        session_id: q.session_id.clone(),
        run_id: q.run_id.clone(),
    };
    let mut events = Vec::new();
    for (_, store) in page_stores(&state, Some(project_id)).await? {
        let log = store.db().event_store();
        events = log
            .replay(&filter, since, q.limit() + 1)
            .await
            .map_err(DaemonError::from)?;
    }
    let cursor = |e: &flow_contracts::StoredEvent| e.seq.to_string();
    Ok(Json(finish_page(events, q.limit(), cursor, |e| {
        e.ts_utc_ms
    })))
}

#[derive(Debug, Deserialize)]
struct RoutesQuery {
    folder: Option<String>,
}

/// Builds the sub-router for SPEC-003 sessions, personalized turns and board cards (nested
/// under `/api`).
pub fn sessions_router() -> Router<AppState> {
    Router::new()
        .route("/session-templates", get(list_session_templates))
        .route("/session-templates/import", post(import_session_template))
        .route(
            "/session-templates/{id}/export",
            get(export_session_template),
        )
        .route(
            "/sessions",
            get(list_sessions)
                .merge(post(create_session).layer(DefaultBodyLimit::max(LAUNCH_BODY_LIMIT))),
        )
        .route("/sessions/preflight", post(preflight_session))
        .route("/runs", get(list_runs_page))
        .route("/events", get(list_events_page))
        .route("/sessions/compare", get(compare_two_sessions))
        .route(
            "/sessions/{id}",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route("/sessions/{id}/yolo", patch(update_session_yolo))
        .route("/sessions/{id}/turns", post(create_session_turn))
        .route(
            "/sessions/{id}/turns/{turn_id}",
            get(get_session_turn)
                .patch(update_session_turn)
                .delete(delete_session_turn),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/retry",
            post(retry_session_turn),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/go-on-anyway",
            post(go_on_anyway),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/retry-with-comment",
            post(retry_with_comment),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/revise",
            post(revise_checked_step),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/sync-cards",
            post(sync_turn_cards),
        )
        .route("/sessions/{id}/cards", post(create_session_card))
        .route(
            "/sessions/{id}/cards/requeue-taken-back",
            post(requeue_taken_back_cards),
        )
        .route(
            "/sessions/{id}/cards/{card_id}",
            patch(update_session_card).delete(delete_session_card),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/return",
            post(return_session_card),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/retry-merge",
            post(retry_card_merge),
        )
        .route("/sessions/{id}/plan", get(get_session_plan))
        .route("/sessions/{id}/rounds", get(get_session_rounds))
        .route("/sessions/{id}/rounds/start-now", post(start_round_now))
        .route("/sessions/{id}/rounds/stop", post(stop_rounds))
        .route("/sessions/{id}/routes", get(get_session_routes))
        .route(
            "/sessions/{id}/cards/{card_id}/dependencies",
            post(add_card_dependency),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/dependencies/{depends_on_code}",
            delete(remove_card_dependency),
        )
        .route(
            "/sessions/{id}/copy-to-project",
            post(copy_session_to_project),
        )
        .route("/sessions/{id}/spec/revise", post(revise_session_spec))
        .route("/sessions/{id}/pause", post(pause_session))
        .route("/sessions/{id}/stop-now", post(stop_session_now))
        .route("/sessions/{id}/resume", post(resume_session))
        .route("/sessions/{id}/cancel", post(cancel_session))
        .route("/sessions/{id}/finish", post(finish_session))
        .merge(crate::gates_routes::gates_router())
        .merge(crate::breakpoints_routes::breakpoints_router())
}

/// Recomputes the session's status after a route write. A status the driver set when it
/// ended the session is kept unless the write changed a turn's status (the user reopens).
fn recompute_status_preserving_explicit_pause(session: &mut Session, turn_status_changed: bool) {
    if !turn_status_changed && keeps_ended_status(session) {
        return;
    }
    let computed = compute_session_status(&session.turns, &session.cards);
    let explicit_pause_active = !turn_status_changed
        && session.status == flow_contracts::SessionStatus::Paused
        && computed == flow_contracts::SessionStatus::Running;
    if !explicit_pause_active {
        session.status = computed;
    }
}

pub(crate) async fn load_agents_vec_for_scope(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<AgentProfile>, Spec002ApiError> {
    let mut by_id: BTreeMap<AgentId, AgentProfile> = preconfigured_agent_profiles()
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();
    for agent in list_agents_for_scope(state, project_id).await? {
        by_id.insert(agent.id.clone(), agent);
    }
    Ok(by_id.into_values().collect())
}

async fn load_agents_by_name_lower(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<HashMap<String, AgentProfile>, Spec002ApiError> {
    let agents = list_agents_for_scope(state, project_id).await?;
    Ok(agents
        .into_iter()
        .map(|agent| (agent.name.trim().to_lowercase(), agent))
        .collect())
}

fn version_docs_or_fallback(version: &ProjectSpecVersion) -> Vec<SpecDocument> {
    match &version.documents {
        Some(docs) if !docs.is_empty() => docs.clone(),
        Some(_) | None => vec![SpecDocument {
            path: DEFAULT_SPEC_DOC_PATH.to_owned(),
            content: version.markdown_body.clone(),
        }],
    }
}

async fn load_non_archived_spec(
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

fn find_spec_version(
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

fn resolve_validated_spec_content(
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
        se.field = "markdown_body".to_owned();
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

fn session_dir_in_workspace(
    paths: &WorkspacePaths,
    session_id: &SessionId,
) -> Result<PathBuf, Spec002ApiError> {
    is_single_normal_segment(session_id.as_str())
        .then(|| paths.root.join("sessions").join(session_id.as_str()))
        .ok_or_else(|| Spec002ApiError::bad_request(format!("Invalid session id '{session_id}'")))
}

async fn materialize_session_spec_docs(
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
    turn: &flow_contracts::SessionTurn,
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

fn select_turns_to_skip_for_spec(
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

pub(crate) async fn find_session_store(
    state: &AppState,
    session_id: &SessionId,
    for_write: bool,
) -> Result<WorkspaceSearch<(WorkspaceListEntry, Session)>, Spec002ApiError> {
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| async move {
            Ok(store
                .db()
                .get_session(session_id, Some((&entry.id, &entry.name)))
                .await?
                .map(|s| (entry, s)))
        })
        .await
}

pub(crate) async fn find_session_store_for_write(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(Arc<WorkspaceStore>, Session), Spec002ApiError> {
    let (entry, session) = find_session_store(state, session_id, true)
        .await?
        .into_write_result(format!("Session '{session_id}' not found"))?;
    let store = open_project_store_for_write(state, &entry.root_path).await?;
    // Opening the store for writing may have changed the session (interrupted work fails),
    // so the version a write is checked against is read from the writable store.
    let project = Some((&entry.id, entry.name.as_str()));
    let reread = store.db().get_session(session_id, project).await?;
    Ok((store, reread.unwrap_or(session)))
}

/// How many times in all a request tries its session write when each one meets another write:
/// enough for a few dozen writers of one session at once (each round lands one of them).
const SESSION_WRITE_TRIES: usize = 32;

/// Writes `session` over the version `read`: `Ok(None)` when another write came first since
/// (the caller reads the session again and redoes its change), 404 when it is gone.
async fn write_session(
    store: &WorkspaceStore,
    session: &Session,
    read: i64,
) -> Result<Option<Session>, Spec002ApiError> {
    match store.db().update_session(session, read).await {
        Err(DaemonError::Conflict { .. }) => Ok(None),
        written => written?.map(Some).ok_or_else(|| {
            Spec002ApiError::not_found(format!("Session '{}' not found", session.id))
        }),
    }
}

/// The sessions a request's change is tried on: the one it read first, then, each time its own
/// write met another write ([`write_session`] answered `Ok(None)`), the session read again, at
/// most [`SESSION_WRITE_TRIES`] in all. Past that, 409: the session kept changing. Every other
/// answer of a try, a refusal too, ends the request as it is.
struct SessionTries<'a> {
    store: &'a WorkspaceStore,
    first: Option<Session>,
    id: SessionId,
    /// The project it was read in, as `find_session_store_for_write` names it.
    project: Option<(ProjectId, String)>,
    left: usize,
}

impl<'a> SessionTries<'a> {
    fn new(store: &'a WorkspaceStore, first: Session) -> Self {
        let project = (first.project_id.clone()).map(|id| (id, first.project_name.clone()));
        Self {
            store,
            id: first.id.clone(),
            first: Some(first),
            project,
            left: SESSION_WRITE_TRIES,
        }
    }

    async fn next(&mut self) -> Result<Session, Spec002ApiError> {
        let Some(left) = self.left.checked_sub(1) else {
            let why = "The session kept changing; try again";
            let field = field_err("updated_at_utc_ms", "session_kept_changing", why);
            return Err(Spec002ApiError::conflict(why, vec![field]));
        };
        self.left = left;
        if let Some(first) = self.first.take() {
            return Ok(first);
        }
        // A random wait, longer after each lost round, so writers that met do not meet again.
        let tried = u64::try_from(SESSION_WRITE_TRIES - left).unwrap_or(1);
        let wait = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), tried);
        tokio::time::sleep(std::time::Duration::from_millis(wait % (tried * 2))).await;
        let named = (self.project.as_ref()).map(|(id, name)| (id, name.as_str()));
        let again = self.store.db().get_session(&self.id, named).await?;
        again.ok_or_else(|| Spec002ApiError::not_found(format!("Session '{}' not found", self.id)))
    }
}

async fn probe_linked_folders(mut folders: Vec<LinkedFolder>) -> Vec<LinkedFolder> {
    for folder in &mut folders {
        probe_existing_folder(folder, false).await;
    }
    folders
}

pub(crate) async fn load_probed_project_folders(
    store: &WorkspaceStore,
    project_id: Option<&ProjectId>,
    fallback_ts: i64,
) -> Result<Vec<LinkedFolder>, Spec002ApiError> {
    let folders = match store.db().get_workspace_project().await? {
        Some(record) => record.linked_folders,
        None => project_id
            .map(|pid| {
                default_workspace_record(&store.paths().workspace_root, fallback_ts, pid)
                    .linked_folders
            })
            .unwrap_or_default(),
    };
    Ok(probe_linked_folders(folders).await)
}

fn trim_opt(raw: Option<String>) -> Option<String> {
    raw.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn field_err(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> FieldValidationError {
    FieldValidationError {
        field: field.into(),
        code: code.to_owned(),
        message: message.into(),
    }
}

fn unprocessable_field(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> Spec002ApiError {
    let msg = message.into();
    Spec002ApiError::unprocessable(msg.clone(), vec![field_err(field, code, msg)])
}

fn resolve_and_validate_session_folders(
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
                                Some(branch) if !is_target_branch_of(f, branch) => {
                                    errors.push(unknown_target_branch(
                                        format!("folder_bindings.{idx}.target_branch"),
                                        f,
                                        branch,
                                    ));
                                }
                                Some(_) | None => resolved.push(SessionFolderBinding {
                                    folder_id: fid,
                                    target_branch,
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

/// A branch a session may deliver into in `folder`: the folder is a Git repository and the
/// branch is one of its local branches (read from the repository's files), never an app branch.
fn is_target_branch_of(folder: &LinkedFolder, branch: &str) -> bool {
    folder.is_git_repo != Some(false)
        && !branch.starts_with(APP_BRANCH_PREFIX)
        && list_branches_readonly(&folder.path)
            .iter()
            .any(|b| b == branch)
}

fn unknown_target_branch(
    field: String,
    folder: &LinkedFolder,
    branch: &str,
) -> FieldValidationError {
    field_err(
        field,
        "unknown_target_branch",
        format!("'{branch}' is not a local branch of '{}'", folder.label),
    )
}

/// The launch's target branches (`folder_target_branches`): each names one of the session's
/// folders and one of that folder's local branches, never an app branch; it replaces the
/// binding's default. Branches are read from the repository's files, as the branches route does.
fn apply_folder_target_branches(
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
        if is_target_branch_of(folder, branch) {
            binding.target_branch = Some(branch.to_owned());
        } else {
            errors.push(unknown_target_branch(field, folder, branch));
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
async fn check_git_identity(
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

fn validate_and_resolve_cards(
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
const LAUNCH_BODY_LIMIT: usize = MAX_ATTACHMENTS * (MAX_ATTACHMENT_BYTES / 3 * 4 + 128) + (1 << 20);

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
fn repeat_start_errors(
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
fn layer_override(base: Option<&AgentOverride>, top: &AgentOverride) -> AgentOverride {
    let fields = |o: &AgentOverride| {
        if let Ok(serde_json::Value::Object(map)) = serde_json::to_value(o) {
            map
        } else {
            serde_json::Map::new()
        }
    };
    let mut merged = base.map(fields).unwrap_or_default();
    merged.extend(fields(top));
    serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_else(|_| top.clone())
}

fn limit_hold_of(summary: LimitHoldSummary) -> LimitHold {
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
fn given_bound_errors(given: Option<&BTreeMap<String, String>>) -> Vec<FieldValidationError> {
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
async fn launch_yolo(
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
async fn user_settings(state: &AppState) -> flow_contracts::AppSettings {
    crate::settings::read_user_settings(&state.data_dir)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = ?err, "user settings unreadable; launch ignores them");
            flow_contracts::AppSettings::default()
        })
}

/// `yolo` with both switches spelled out, when one of them is on: YOLO is on exactly then.
fn yolo_in_force(yolo: &YoloConfig) -> Option<YoloConfig> {
    let gates = yolo.auto_resolve_gates.clone().unwrap_or_default();
    let answer = yolo.auto_answer_questions.unwrap_or(false);
    (!gates.is_empty() || answer).then_some(YoloConfig {
        auto_resolve_gates: Some(gates),
        auto_answer_questions: Some(answer),
    })
}

/// Logs `yolo` as the session's switches in force from its next pass on.
async fn log_yolo(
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

async fn list_sessions(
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
    Ok(Json(sessions.collect::<Vec<_>>()).into_response())
}

async fn create_session(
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
fn capped_given(given: &BTreeMap<String, String>) -> BTreeMap<String, String> {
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
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    let store = open_project_store_for_write(&state, &entry.root_path).await?;
    let project_name = entry.name;
    let workspace_record = store.db().get_workspace_project().await?;

    // A flow launch (no hand-written turns): every check runs before anything is written.
    let launch = if req.turns.is_empty() {
        let project_disabled = workspace_record
            .as_ref()
            .and_then(|record| record.settings.as_ref())
            .and_then(|settings| settings.disabled_node_ids.clone())
            .unwrap_or_default();
        let frozen = child.as_ref().map(|c| &c.flow);
        check_flow_launch(&state, &entry.root_path, &project_disabled, &req, frozen).await?
    } else {
        None
    };
    if flow_launch && launch.is_none() {
        let flow_id = req
            .flow_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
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
    let tree_flows = match (&launch, &child) {
        (Some(l), None) if !flow_engine::subflow_validation::flow_uses(&l.flow).is_empty() => {
            Some(freeze_subflow_tree(&state.db, &state.data_dir, &l.flow).await?)
        }
        (Some(_) | None, _) => None,
    };

    let now = now_utc_ms();
    let mut promote_spec_to_in_progress = false;
    let pinned_spec = if let Some(ref spec_id) = req.spec_id {
        let detail = load_non_archived_spec(&store, spec_id, &project_id).await?;
        let target_ver = req.spec_version.unwrap_or(detail.spec.current_version);
        let selected_ver = find_spec_version(&detail, target_ver)?.clone();
        promote_spec_to_in_progress = detail.spec.status == ProjectSpecStatus::Draft;
        Some((
            spec_id.clone(),
            target_ver,
            version_docs_or_fallback(&selected_ver),
        ))
    } else {
        None
    };

    let raw_folders = workspace_record
        .as_ref()
        .map(|record| record.linked_folders.clone())
        .unwrap_or_else(|| {
            default_workspace_record(&entry.root_path, now, &project_id).linked_folders
        });
    let linked_folders = probe_linked_folders(raw_folders).await;

    let agents_vec = load_agents_vec_for_scope(&state, Some(&project_id)).await?;
    let flow_graph = match (&child, &req.flow_id) {
        (Some(c), _) => TurnRoundFlowEngine.compile_config_to_graph(&c.flow).ok(),
        (None, Some(flow_id)) => resolve_flow_graph_for_lookup(&state, flow_id).await,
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
            effective_disabled_nodes(&mut launch_graph, &req, l.disabled.iter().cloned())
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
                &req,
                project_disabled.into_iter().chain(flow_disabled),
            )
        };

        flow_returns_code = flow_outputs_code(&launch_graph, &agents_by_id, &disabled_nodes);
    }

    let resolved_bindings = apply_folder_target_branches(
        resolve_and_validate_session_folders(
            req.folder_bindings.take(),
            &linked_folders,
            flow_returns_code,
        )?,
        req.folder_target_branches.take(),
        &linked_folders,
    )?;
    let started_as = if flow_returns_code {
        check_git_identity(&state, &resolved_bindings, &linked_folders).await?
    } else {
        Vec::new()
    };

    let session_id = SessionId::generate();
    let turns: Vec<_> = if let Some(launch) = &launch {
        build_turns_from_flow(
            &session_id,
            &launch.flow,
            &req,
            &launch.disabled,
            &launch.agents,
            TurnId::generate,
        )
    } else {
        let agents_map = load_agents_by_name_lower(&state, Some(&project_id)).await?;
        std::mem::take(&mut req.turns)
            .into_iter()
            .enumerate()
            .map(|(idx, turn_input)| {
                let order_index = u32::try_from(idx).unwrap_or(u32::MAX);
                build_session_turn(&session_id, order_index, turn_input, &agents_map)
            })
            .collect()
    };

    let effective_skip_spec_turn = if pinned_spec.is_some() {
        Some(req.skip_spec_turn.unwrap_or(true))
    } else {
        req.skip_spec_turn
    };
    let (pinned_spec_id, pinned_spec_version, docs_to_materialize) = match pinned_spec {
        Some((sid, ver, docs)) => (Some(sid), Some(ver), Some(docs)),
        None => (None, None, None),
    };

    // No switches chosen: the last launch's of this project and flow, as preflight shows.
    let last = match (&req.yolo, &req.flow_id) {
        (None, Some(flow_id)) => {
            let prior = store.db().list_sessions(None).await?;
            let none = BTreeSet::new();
            compute_launch_defaults(&prior, Some(&project_id), flow_id, &[], &none).yolo
        }
        (Some(_) | None, _) => None,
    };
    let project_yolo =
        (workspace_record.as_ref().and_then(|r| r.settings.as_ref())).and_then(|s| s.yolo.as_ref());
    let user_yolo = user_settings(&state).await.default_yolo;
    let yolo = launch_yolo(
        &state,
        req.yolo.as_ref().or(last.as_ref()),
        project_yolo,
        req.flow_id.as_ref(),
        launch.as_ref().map(|l| &l.flow),
        user_yolo.as_ref(),
    )
    .await;
    // A launch starts with the breakpoints of the last one of this flow unless the person
    // says not to; a trigger's session starts with none.
    let breakpoints = match (&req.flow_id, &trigger_attribution) {
        (Some(flow_id), None) if req.carry_over_breakpoints != Some(false) => {
            crate::breakpoints_routes::carried_over(store.db(), &project_id, flow_id).await?
        }
        (Some(_) | None, _) => None,
    };
    // Cards at once: the project's preference, else the user's, resolved once here (D-066).
    let project_cards = (workspace_record.as_ref().and_then(|r| r.settings.as_ref()))
        .and_then(|s| s.preferences.as_ref())
        .and_then(|p| p.default_max_parallel_cards);
    let cards_at_once_default = match project_cards {
        Some(cards) => Some(cards),
        None => user_settings(&state).await.default_max_parallel_cards,
    };
    let art_direction = match &launch {
        Some(_) => store
            .db()
            .get_art_direction()
            .await?
            .map(|(art, _, _)| art)
            .filter(|art| !art.is_empty()),
        None => None,
    };
    let launch_snapshot = launch.as_ref().map(|l| SessionLaunchSnapshot {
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
        tree_flows: tree_flows.clone(),
        given_values: req.given_values.as_ref().map(capped_given),
        art_direction,
        launched_at_utc_ms: now,
    });
    let delivery_policy = req.delivery_policy.unwrap_or_default();
    let commit_author_mode = req.commit_author_mode.unwrap_or_default();
    let settings_snapshot = match &launch_snapshot {
        Some(snap) => {
            let choices = (&delivery_policy, &commit_author_mode);
            launch_settings(&state, &store, &project_id, snap, choices).await?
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
    let skipped = launch.as_ref().is_some_and(|l| {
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
    let mut session = Session {
        child_of: child.as_ref().map(|c| c.link.clone()),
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
        yolo: yolo_in_force(&yolo).filter(|_| req.yolo_enabled),
        // A session without a launch snapshot keeps its launch-time switches here (D-066).
        launch_yolo: launch_snapshot.is_none().then(|| yolo.clone()),
        id: session_id.clone(),
        project_id: Some(project_id.clone()),
        flow_id: req.flow_id.clone(),
        project_name,
        title: trimmed_title,
        brief: std::mem::take(&mut req.brief),
        status: flow_contracts::SessionStatus::Paused,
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
        folder_bindings: Some(resolved_bindings),
        launch_snapshot,
        settings_snapshot,
        pause_reason: None,
        paused_at_utc_ms: None,
        finishing_runs_count: None,
        finished_by_user_at_utc_ms: None,
        guard_limits: child.as_ref().and_then(|c| c.limits),
        turns,
        cards: Vec::new(),
        timeline: Vec::new(),
        assets: Vec::new(),
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
        protected_documents: None,
        spec_unchecked: None,
        active_nodes: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };

    let turns_to_skip = select_turns_to_skip_for_spec(
        &session,
        flow_graph.as_ref(),
        &agents_vec,
        effective_skip_spec_turn == Some(true),
        req.skip_optional_steps == Some(true),
    );
    for turn in &mut session.turns {
        if turns_to_skip.contains(&turn.id) {
            apply_turn_status_transition(turn, TurnStatus::Skipped, now);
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

    // Content-addressed blobs: one left behind by a launch that fails below is harmless.
    let blobs = match (&launch, session.launch_snapshot.as_mut()) {
        (Some(l), Some(snapshot)) => {
            let blobs =
                store_launch_blobs(&store, &l.flow, &session.brief, &req, launch_files).await?;
            snapshot.attachments = Some(blobs.attachments.clone()).filter(|a| !a.is_empty());
            Some(blobs)
        }
        (Some(_) | None, _) => None,
    };

    if let Some(ref docs) = docs_to_materialize {
        materialize_session_spec_docs(store.paths(), &session_id, None, docs).await?;
    }

    let handles = blobs.as_ref().map_or(&[][..], |b| b.handles.as_slice());
    let created = match store
        .db()
        .create_launched_session(&session, handles, promote_spec_to_in_progress)
        .await
    {
        Ok(saved) => saved,
        Err(err) => {
            if docs_to_materialize.is_some()
                && let Ok(session_dir) = session_dir_in_workspace(store.paths(), &session_id)
            {
                let _ = tokio::fs::remove_dir_all(session_dir).await;
            }
            return Err(err.into());
        }
    };
    state.git_identity.record_started(&created.id, started_as);
    if created.launch_snapshot.is_none()
        && let Some(default_pins) = flow_graph
            .as_ref()
            .and_then(|graph| graph.ui_meta.as_ref())
            .and_then(|meta| meta.default_pins.as_deref())
    {
        store
            .db()
            .init_session_pins(&created.id, default_pins, created.created_at_utc_ms)
            .await?;
    }
    if let (Some(l), Some(blobs)) = (&launch, blobs) {
        start_launched_session(&state, &store, &created, &l.flow, &req, &yolo, blobs).await;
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
    let choices = flow_engine::session_compare::LaunchChoices {
        delivery,
        commit_author,
        bindings: &bindings,
        project: flow_engine::ProjectAgentChanges {
            all_agents: project_all.as_ref(),
            by_agent: &project_rows,
        },
    };
    Ok(flow_engine::session_compare::settings_snapshot(
        launch, &agents, &choices,
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareQuery {
    left: String,
    right: String,
}

/// `GET /api/sessions/compare?left=&right=`: two sessions of one flow side by side; sessions of
/// different flows (or without one) answer 400.
async fn compare_two_sessions(
    State(state): State<AppState>,
    Query(query): Query<CompareQuery>,
) -> Result<Json<flow_contracts::SessionCompareResponse>, Spec002ApiError> {
    let mut found = Vec::with_capacity(2);
    for id in [query.left, query.right] {
        let sid = SessionId::new(id);
        let (_, session) = find_session_store(&state, &sid, false)
            .await?
            .into_write_result(format!("Session '{sid}' not found"))?;
        found.push(session);
    }
    let (Some(left), Some(right)) = (found.first(), found.get(1)) else {
        return Err(Spec002ApiError::bad_request("Two sessions are needed."));
    };
    flow_engine::session_compare::compare_sessions(left, right)
        .map(Json)
        .map_err(|refusal| Spec002ApiError::bad_request(refusal.message()))
}

async fn get_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let sid = &session_id;
    let state = &state;
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| async move {
            let project = Some((&entry.id, entry.name.as_str()));
            let Some(session) = store.db().get_session(sid, project).await? else {
                return Ok(None);
            };
            // Card Git state is stored by whoever changes it (`card_git`): read, never Git.
            Ok(Some(with_stopped_by(&store, session).await?))
        })
        .await?;
    let WorkspaceSearch::Found(session) = found else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(session))
}

/// A session a route answers with, its stopped work marked from one read of its checkpoints.
async fn with_stopped_by(
    store: &WorkspaceStore,
    mut session: Session,
) -> Result<Session, DaemonError> {
    let checkpoints = store.db().list_checkpoints(&session.id).await?;
    fill_stopped_by(&mut session, &checkpoints);
    Box::pin(fill_card_work(store, &mut session, &checkpoints)).await?;
    Ok(crate::card_git::present_card_git(session))
}

/// Fills what a read derives of the session's card work, only on the copy a route answers
/// with (the store never keeps it): the flow's nodes that work on cards now, from the running
/// nodes of the runs of the cards' current attempts, on each per-card turn how many of the
/// round's selected cards moved on, and on each Backlog card whether this round's selection
/// gate chose it while its work has not started. Reads only.
async fn fill_card_work(
    store: &WorkspaceStore,
    session: &mut Session,
    checkpoints: &[SessionCheckpoint],
) -> Result<(), DaemonError> {
    for card in &mut session.cards {
        card.chosen_for_round = None;
    }
    let Some(snap) = session.launch_snapshot.as_ref() else {
        return Ok(());
    };
    let db = store.db();
    let card_runs = running_card_runs(checkpoints);
    if !card_runs.is_empty() {
        let runs: Vec<_> = card_runs.iter().map(|(_, run_id)| run_id.clone()).collect();
        let graph = session_run_graph(snap).map(|g| g.nodes).unwrap_or_default();
        let work = graph.into_iter().filter(|n| works_on_cards(&n.kind));
        let flow_nodes: BTreeSet<NodeId> = work.map(|n| n.id).collect();
        let mut node_runs = db.running_nodes(&runs).await?;
        node_runs.retain(|(_, node_id)| flow_nodes.contains(node_id));
        let active = active_nodes(&card_runs, &node_runs);
        session.active_nodes = (!active.is_empty()).then_some(active);
    }
    let steps = turn_steps(&session.turns, &snap.flow.turns).into_iter();
    let steps: Vec<_> = steps
        .filter(|(t, _)| t.status != TurnStatus::Skipped)
        .collect();
    let gated = (steps.iter().filter_map(|(_, step)| step.as_ref())).any(|s| {
        s.gate
            .as_ref()
            .is_some_and(|g| g.kind == flow_contracts::GateKind::SelectItems)
    });
    let per_card: BTreeSet<TurnId> = (steps.iter())
        .filter(|(_, step)| step.is_some_and(|s| s.step_mode == Some(StepMode::PerCardLoop)))
        .map(|(turn, _)| turn.id.clone())
        .collect();
    if (per_card.is_empty() && !gated) || session.current_round == 0 {
        return Ok(());
    }
    let log = (db.event_store().selection_events(&session.id).await).map_err(DaemonError::from)?;
    let selected = round_selection(&session.cards, gated, &log).unwrap_or_default();
    let progress = turn_card_progress(&session.cards, &selected);
    for turn in (session.turns.iter_mut()).filter(|t| per_card.contains(&t.id)) {
        turn.card_progress = progress;
    }
    if gated && !is_ended(session.status) {
        let started: BTreeSet<&CardId> = checkpoints
            .iter()
            .filter(|cp| cp.round == Some(session.current_round))
            .filter_map(|cp| cp.card_id.as_ref())
            .collect();
        let chosen: BTreeSet<&CardId> = selected.iter().collect();
        for card in &mut session.cards {
            if card.column == BoardColumn::Backlog
                && chosen.contains(&card.id)
                && !started.contains(&card.id)
            {
                card.chosen_for_round = Some(true);
            }
        }
    }
    Ok(())
}

/// Marks the turns and cards whose work stopped part-way and waits to run again. A unit (turn
/// or card slot) waits when its latest attempt is pending with no run and the attempt before it
/// ended by a pause, stop now or a stopped daemon; rows from before `ended_by` tell the last by
/// their error text. `checkpoints` come oldest attempt first within each unit.
fn fill_stopped_by(session: &mut Session, checkpoints: &[SessionCheckpoint]) {
    type Slot<'a> = (&'a TurnId, Option<&'a CardId>);
    let mut slots: BTreeMap<Slot<'_>, (Option<&SessionCheckpoint>, &SessionCheckpoint)> =
        BTreeMap::new();
    for cp in checkpoints {
        let key = (&cp.turn_id, cp.card_id.as_ref());
        let before = slots.get(&key).map(|&(_, latest)| latest);
        slots.insert(key, (before, cp));
    }
    for ((turn_id, card_id), (before, latest)) in slots {
        let asked_again = latest.state == CardExecutionState::Pending && latest.run_id.is_none();
        let Some(before) =
            before.filter(|b| asked_again && b.attempt.saturating_add(1) == latest.attempt)
        else {
            continue;
        };
        let legacy = before.state == CardExecutionState::Failed
            && (before.error.as_deref())
                .is_some_and(|e| [RUN_GONE, ORPHANED_RUN_REASON].contains(&e));
        let Some(end) = before.ended_by.or(legacy.then_some(AttemptEnd::Shutdown)) else {
            continue;
        };
        if let Some(turn) = session.turns.iter_mut().find(|t| &t.id == turn_id) {
            turn.stopped_by = Some(end);
        }
        if let Some(card) = card_id.and_then(|id| session.cards.iter_mut().find(|c| &c.id == id)) {
            card.stopped_by = Some(end);
        }
    }
}

async fn update_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateSessionRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    // `If-Match` names the version (`updated_at_utc_ms`) the client read; a stale one is a 409.
    let if_match = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok());
    let if_match = if_match.and_then(|v| v.trim().trim_matches('"').parse().ok());
    let mut tries = SessionTries::new(&store, session);
    let (saved, yolo_changed, timing_changed) = loop {
        let session = tries.next().await?;
        let req = req.clone();
        if let Some(done) = update_session_once(&state, &store, session, req, if_match).await? {
            break done;
        }
    };
    if yolo_changed {
        wake_driver(&state, &store, &session_id).await;
    }
    // A session that was stopped, cancelled or failed never delivers on its own: Deliver now
    // still does. One without a flow has no driver to ask.
    let ended_otherwise = matches!(
        saved.status,
        SessionStatus::Cancelled
            | SessionStatus::Stopped
            | SessionStatus::StoppedAtLimit
            | SessionStatus::Failed
    );
    if timing_changed && saved.launch_snapshot.is_some() && !ended_otherwise {
        // Cards the new timing makes due are delivered by the session's driver, which owns the
        // Git writes; the answer does not wait for that delivery (the status bar follows it).
        let (state, store, sid) = (state.clone(), Arc::clone(&store), session_id.clone());
        tokio::spawn(async move {
            let runs = Arc::clone(&state.run_manager);
            let command = vec![SessionCommand::DeliveryTimingChanged];
            let asked = state
                .session_drivers
                .ask(store, runs, sid.clone(), command)
                .await;
            if let Err(err) = asked {
                tracing::warn!(session = %sid, error = ?err, "the new delivery timing was not applied");
            }
        });
    }
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`update_session`] on `session` as read: the saved session and whether YOLO and
/// the delivery timing changed. Without `If-Match`, `Ok(None)` when its write met another write.
/// A retry logs no second YOLO change: it reads the switches the first try logged.
async fn update_session_once(
    state: &AppState,
    store: &WorkspaceStore,
    mut session: Session,
    req: UpdateSessionRequest,
    if_match: Option<i64>,
) -> Result<Option<(Session, bool, bool)>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = if_match.unwrap_or(session.updated_at_utc_ms);

    let mut errors = Vec::new();
    if let Some(raw_title) = req.title {
        let trimmed = raw_title.trim();
        if trimmed.is_empty() {
            errors.push(FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Session title must not be empty".to_owned(),
            });
        } else {
            session.title = trimmed.to_owned();
        }
    }

    if let Some(ref turn_id) = req.active_turn_id
        && !session.turns.iter().any(|turn| &turn.id == turn_id)
    {
        errors.push(FieldValidationError {
            field: "active_turn_id".to_owned(),
            code: "turn_not_found".to_owned(),
            message: format!("Turn '{turn_id}' does not exist in session '{session_id}'"),
        });
    }

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session update validation failed",
            errors,
        ));
    }

    if let Some(flow_id) = req.flow_id {
        session.flow_id = Some(flow_id);
    }
    if let Some(status) = req.status {
        session.status = status;
    }
    let yolo_changed = req
        .yolo_enabled
        .is_some_and(|on| on != session.yolo_enabled);
    if let Some(yolo_enabled) = req.yolo_enabled {
        session.yolo_enabled = yolo_enabled;
    }
    if yolo_changed && session.yolo_enabled {
        // Turned on, YOLO follows the switches last logged for the session, else those a
        // launch would put in force; it stays off when neither has one on.
        let events = store.db().event_store();
        let latest = events.latest_settings(&session_id).await;
        let logged = latest.map_err(DaemonError::from)?.and_then(|s| {
            yolo_in_force(&YoloConfig {
                auto_resolve_gates: s.auto_resolve_gates,
                auto_answer_questions: s.auto_answer_questions,
            })
        });
        session.yolo = match logged {
            Some(yolo) => Some(yolo),
            None => {
                let snap = session.launch_snapshot.as_ref();
                // The switches resolved at launch (in the snapshot, else on a session without
                // one); a session from before they were stored resolves them now, without the
                // user's settings, as it always did (D-066).
                let resolved = snap.and_then(|s| s.resolved_yolo.clone());
                let yolo = match resolved.or_else(|| session.launch_yolo.clone()) {
                    Some(resolved) => resolved,
                    None => {
                        let record = store.db().get_workspace_project().await?;
                        let project = record.and_then(|r| r.settings).and_then(|s| s.yolo);
                        let flow_id = session.flow_id.as_ref();
                        let chosen = snap.and_then(|s| s.yolo.as_ref());
                        let flow = snap.map(|s| &s.flow);
                        launch_yolo(state, chosen, project.as_ref(), flow_id, flow, None).await
                    }
                };
                let yolo = yolo_in_force(&yolo);
                if yolo.is_some() {
                    log_yolo(events, &session, yolo.as_ref()).await?;
                }
                yolo
            }
        };
        session.yolo_enabled = session.yolo.is_some();
    } else if yolo_changed {
        session.yolo = None;
    }
    if let Some(delivered_round) = req.delivered_round {
        session.delivered_round = delivered_round;
    }
    if let Some(current_round) = req.current_round {
        session.current_round = current_round;
    }
    let timing_changed = req
        .delivery_policy
        .is_some_and(|p| p != session.delivery_policy);
    if let Some(delivery_policy) = req.delivery_policy {
        session.delivery_policy = delivery_policy;
    }
    if let Some(commit_author_mode) = req.commit_author_mode {
        session.commit_author_mode = commit_author_mode;
    }
    if let Some(active_turn_id) = req.active_turn_id {
        session.active_turn_id = Some(active_turn_id);
    }
    if let Some(after_restart) = req.after_restart {
        session.after_restart = Some(after_restart);
    }

    session.updated_at_utc_ms = now_utc_ms();

    let written = match if_match {
        // The client's own version: a stale one stays its 409 (`stale_version`), never retried.
        Some(_) => Some(
            store
                .db()
                .update_session(&session, read)
                .await?
                .ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Session '{session_id}' not found"))
                })?,
        ),
        None => write_session(store, &session, read).await?,
    };
    Ok(written.map(|saved| (saved, yolo_changed, timing_changed)))
}

/// Replaces the YOLO switches of a session in force from its next pass on (decisions already
/// made stay) and logs the settings now in force as `SettingsChanged`.
async fn update_session_yolo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateSessionYoloRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    // YOLO is on exactly while one of its switches is.
    let yolo = yolo_in_force(&req.yolo);
    // The log first: a pass that finds YOLO on already reads these switches, and one that
    // still finds it on after it is turned off decides with none.
    log_yolo(store.db().event_store(), &session, yolo.as_ref()).await?;
    // Then the flag, read again whenever a driver wrote the session meanwhile, until it
    // lands (bounded): the log and the session never disagree for longer than that.
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = match tries.next().await {
            Ok(session) => session,
            Err(err) => break Err(err),
        };
        let read = session.updated_at_utc_ms;
        session.yolo_enabled = yolo.is_some();
        session.yolo.clone_from(&yolo);
        session.updated_at_utc_ms = now_utc_ms();
        match write_session(&store, &session, read).await {
            Ok(None) => {}
            Ok(Some(saved)) => break Ok(saved),
            Err(err) => break Err(err),
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved?).await?))
}

/// A soft delete; the body may choose undelivered branches of the delete preview for the purge
/// (`SoftDeleteRequest`), kept with the deleted session.
async fn delete_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<StatusCode, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let db = store.db();
    if let Some(link) = &session.child_of {
        let top = db.get_session(&link.top_session_id, None).await?;
        let title = top.map_or_else(|| link.top_session_id.to_string(), |top| top.title);
        let why = format!("A session inside is deleted with its top session '{title}', not alone.");
        return Err(Spec002ApiError::conflict(why, Vec::new()));
    }
    let chosen = crate::retention::parse_chosen(&body)?;
    if !chosen.is_empty() {
        let tree = db.session_tree(&session_id, None).await?;
        let pid = session.project_id.as_ref();
        crate::retention::check_chosen(&state, &store, pid, &tree, false, &chosen).await?;
    }
    // The whole tree stops first, the top, then a level at a time, each session cut under its
    // control lock before the sessions inside it are read: one that has ended starts none, so
    // the tree read after is whole and nothing writes into a session going away.
    Box::pin(cut_before_delete(&state, &store, &session)).await;
    let (cancel, reason) = (SessionControl::Cancel, PauseReason::User);
    Box::pin(control_inside(&state, &store, &session_id, cancel, &reason)).await;
    let project = (session.project_id.as_ref()).map(|p| (p, session.project_name.as_str()));
    let tree = db.session_tree(&session_id, project).await?;
    for inside in tree.iter().skip(1) {
        Box::pin(cut_before_delete(&state, &store, inside)).await;
    }
    // A soft delete (RETENTION-04): the tree waits in Recently Deleted for 7 days with all it
    // holds; its usage is kept as day totals only when it is purged.
    let now = state.triggers.clock().now_utc_ms();
    if !db.set_session_mark(&session_id, true, Some(now)).await? {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    }
    // Their clean card checkouts go (their branches stay, so nothing is lost); one with
    // changes is kept.
    for one in &tree {
        remove_session_card_worktrees(&store, &state.run_manager, one).await;
    }
    db.set_purge_branches(&session_id, &chosen).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Purges the deleted (or live) top session `session_id` with every session inside it for
/// good: their finished runs are kept as day totals first, their stored diffs go. Their
/// branches stay. `false` when there is no such session.
pub(crate) async fn purge_session(
    state: &AppState,
    store: &WorkspaceStore,
    session_id: &SessionId,
) -> Result<bool, Spec002ApiError> {
    let tree = store.db().session_tree_with_deleted(session_id).await?;
    let now = state.triggers.clock().now_utc_ms();
    let offset = crate::triggers_service::utc_offset_minutes(state, now).await;
    if !store.db().delete_session(session_id, offset).await? {
        return Ok(false);
    }
    for one in &tree {
        remove_session_card_worktrees(store, &state.run_manager, one).await;
        crate::change_sets_routes::remove_session_changes(store.paths(), &one.id).await;
    }
    Ok(true)
}

/// Cuts what runs of `session` before it is deleted: one that has not ended is cancelled (its
/// runs cut under its control lock, so its driver starts no other), then any run left is cut
/// and waited for.
async fn cut_before_delete(state: &AppState, store: &Arc<WorkspaceStore>, session: &Session) {
    let sid = &session.id;
    crate::coordinator_tools::cut_cards_step_run(state, sid);
    if !is_ended(session.status) {
        let (control, reason) = (SessionControl::Cancel, PauseReason::User);
        let cancel = control_one(state, store, sid.clone(), control, reason, false);
        if let Err(err) = Box::pin(cancel).await {
            tracing::warn!(session = %sid, error = %err.0.detail, "not cancelled before its delete");
        }
    }
    for run_id in state.run_manager.session_runs(sid).await {
        let _ = state.run_manager.cancel_run(&run_id).await;
    }
}

// ─── PERSONALIZED TURNS ─────────────────────────────────────────────────────

async fn create_session_turn(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<CreateSessionTurnInput>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        if let Some(saved) =
            create_session_turn_once(&state, &store, session, input.clone()).await?
        {
            break saved;
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok((
        StatusCode::CREATED,
        Json(with_stopped_by(&store, saved).await?),
    ))
}

/// One try of [`create_session_turn`]; `Ok(None)` when its write met another write.
async fn create_session_turn_once(
    state: &AppState,
    store: &WorkspaceStore,
    mut session: Session,
    input: CreateSessionTurnInput,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    if input.title.trim().is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Turn validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Turn title is required".to_owned(),
            }],
        ));
    }

    let agents_map = load_agents_by_name_lower(state, session.project_id.as_ref()).await?;
    let order_index = u32::try_from(session.turns.len()).unwrap_or(u32::MAX);
    let new_turn = build_session_turn(&session_id, order_index, input, &agents_map);
    let new_turn_id = new_turn.id.clone();

    session.turns.push(new_turn);
    if session.active_turn_id.is_none() {
        session.active_turn_id = Some(new_turn_id);
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now_utc_ms();

    write_session(store, &session, read).await
}

async fn update_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionTurnRequest>,
) -> Result<Json<Session>, GateRouteError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        if let Some(saved) =
            update_session_turn_once(&store, session, &turn_id, req.clone()).await?
        {
            break saved;
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`update_session_turn`], its open-gate check included; `Ok(None)` when its write
/// met another write.
async fn update_session_turn_once(
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
    req: UpdateSessionTurnRequest,
) -> Result<Option<Session>, GateRouteError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(turn_idx) = session.turns.iter().position(|turn| turn.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        ))
        .into());
    };

    if let Some(ref raw_title) = req.title
        && raw_title.trim().is_empty()
    {
        return Err(Spec002ApiError::unprocessable(
            "Turn update validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Turn title must not be empty".to_owned(),
            }],
        )
        .into());
    }

    // A status change, or turning "Wait for me" on or off, would pass the turn's open gate.
    let gate_toggled = (session.turns.get(turn_idx))
        .is_some_and(|t| req.human_gate.is_some_and(|g| g != t.human_gate));
    if req.status.is_some() || gate_toggled {
        let gates = store.db().list_gates(Some(&session_id)).await?;
        let open = gates.into_iter().find(|(g, open)| {
            *open && g.turn_id.as_ref() == Some(turn_id) && gate_closed_by(&session, g).is_none()
        });
        if let Some((gate, _)) = open {
            return Err(GateRouteError::Conflict(GateConflict {
                error: "This turn waits for your decision. Decide it first.".to_owned(),
                reason: GateConflictReason::GateOpen,
                current_version: gate.version,
            }));
        }
    }

    let now = now_utc_ms();
    let mut turn_status_changed = false;
    let mut transitioned_to_done = false;

    if let Some(turn) = session.turns.get_mut(turn_idx) {
        if let Some(raw_title) = req.title {
            turn.title = raw_title.trim().to_owned();
        }
        if let Some(round) = req.round {
            turn.round = round;
        }
        if let Some(requires) = req.requires {
            turn.requires = requires;
        }
        if let Some(output_spec) = req.output_spec {
            turn.output_spec = output_spec;
        }
        if let Some(human_gate) = req.human_gate {
            turn.human_gate = human_gate;
        }
        if let Some(loop_label) = req.loop_label {
            let trimmed = loop_label.trim();
            turn.loop_label = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(output) = req.add_output {
            turn.outputs.push(output);
        }
        if let Some(item) = req.add_conversation {
            turn.conversation.push(item);
        }
        if let Some(activity_text) = req.add_activity {
            let trimmed = activity_text.trim();
            if !trimmed.is_empty() {
                turn.activity
                    .push(make_turn_activity_item(trimmed.to_owned(), now));
            }
        }
        if let Some(new_status) = req.status {
            turn_status_changed = true;
            transitioned_to_done = new_status == TurnStatus::Done;
            apply_turn_status_transition(turn, new_status, now);
        }
    }

    if transitioned_to_done {
        let next_active = find_next_active_turn_id(&session.turns, turn_idx);
        if let Some(ref next_id) = next_active
            && let Some(next_turn) = session.turns.iter().find(|turn| &turn.id == next_id)
        {
            session.current_round = next_turn.round;
        }
        session.active_turn_id = next_active;
    }

    recompute_status_preserving_explicit_pause(&mut session, turn_status_changed);
    session.updated_at_utc_ms = now;

    Ok(write_session(store, &session, read).await?)
}

/// The turn as the store has it: its outputs, agents' work, conversation and activity.
async fn get_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<SessionTurn>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);
    let WorkspaceSearch::Found((_, session)) =
        find_session_store(&state, &session_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    let turn = session.turns.into_iter().find(|t| t.id == turn_id);
    turn.map(Json)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Turn '{turn_id}' not found")))
}

/// Opens the next attempt of every failed unit of the turn and wakes the session driver.
/// Answers 202 with the new attempts' checkpoints; the work shows up in the event stream.
async fn retry_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<(StatusCode, Json<Vec<SessionCheckpoint>>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let retries = loop {
        let session = tries.next().await?;
        if let Some(retries) = retry_session_turn_once(&store, session, &turn_id).await? {
            break retries;
        }
    };
    for cp in &retries {
        store.db().save_checkpoint(cp).await?;
    }
    wake_driver(&state, &store, &session_id).await;
    Ok((StatusCode::ACCEPTED, Json(retries)))
}

/// One try of [`retry_session_turn`]: the next attempts to open once the session is written;
/// `Ok(None)` when its write met another write. A session gone answers 404 (no checkpoint).
async fn retry_session_turn_once(
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
) -> Result<Option<Vec<SessionCheckpoint>>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;
    let now = now_utc_ms();
    let Some(turn) = session.turns.iter_mut().find(|t| t.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found"
        )));
    };
    let mut latest: BTreeMap<Option<CardId>, SessionCheckpoint> = BTreeMap::new();
    for cp in store.db().list_checkpoints(&session_id).await? {
        if cp.turn_id == *turn_id {
            latest.insert(cp.card_id.clone(), cp);
        }
    }
    let retries: Vec<SessionCheckpoint> = latest
        .into_values()
        .filter(|cp| cp.state == CardExecutionState::Failed)
        .map(|cp| SessionCheckpoint {
            attempt: cp.attempt.saturating_add(1),
            state: CardExecutionState::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            updated_at_utc_ms: now,
            ..cp
        })
        .collect();
    if retries.is_empty() {
        return Err(Spec002ApiError::conflict(
            "The turn has no failed attempt to retry",
            Vec::new(),
        ));
    }
    apply_turn_status_transition(turn, TurnStatus::Pending, now);
    turn.activity
        .push(make_turn_activity_item("Retry asked for".to_owned(), now));
    session.status = compute_session_status(&session.turns, &session.cards);
    session.updated_at_utc_ms = now;
    let written = write_session(store, &session, read).await?;
    Ok(written.map(|_| retries))
}

/// The comment a person sends with an answer to a failed step check.
#[derive(Debug, Default, Deserialize)]
struct CheckAnswerBody {
    #[serde(default)]
    comment: Option<String>,
}

impl CheckAnswerBody {
    fn comment(self) -> Option<String> {
        let comment = self.comment.map(|c| c.trim().to_owned());
        comment.filter(|c| !c.is_empty())
    }
}

type CheckAnswered = Result<(StatusCode, Json<Session>), Spec002ApiError>;

/// Lets the turn's output through without a passing check (`spec_unchecked`).
async fn go_on_anyway(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
) -> CheckAnswered {
    let (sid, turn_id) = (SessionId::new(id), TurnId::new(turn_id));
    answer_check(&state, &sid, &turn_id, None).await
}

/// Revises the step with the person's comment, which may not be empty.
async fn retry_with_comment(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
    Json(body): Json<CheckAnswerBody>,
) -> CheckAnswered {
    let comment = body.comment().ok_or_else(|| {
        Spec002ApiError::unprocessable("Say what the step should change", Vec::new())
    })?;
    let (sid, turn_id) = (SessionId::new(id), TurnId::new(turn_id));
    answer_check(&state, &sid, &turn_id, Some(comment)).await
}

/// Revises the step with a fresh set of retries; without a comment its writers get the last
/// check's findings, unless the check could not run: then only the checker runs again.
async fn revise_checked_step(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
    body: Option<Json<Option<CheckAnswerBody>>>,
) -> CheckAnswered {
    let (sid, turn_id) = (SessionId::new(id), TurnId::new(turn_id));
    let comment = body.and_then(|Json(b)| b?.comment());
    let (_, session) = find_session_store_for_write(&state, &sid).await?;
    let bare = comment.is_none();
    let comment = match comment {
        Some(comment) => comment,
        None => {
            let turn = session.turns.iter().find(|t| t.id == turn_id);
            let last = turn.and_then(|t| t.spec_checks.as_ref()?.last());
            last.map(findings_note).unwrap_or_default()
        }
    };
    answer_check_as(&state, &sid, &turn_id, Some(comment), bare).await
}

/// Answers the escalation of a turn whose step check failed with no retry left: "go on anyway"
/// (`revise` `None`) or "revise the step" with that comment. The pure check rules decide; the
/// answer is stored with its time (with the next attempts a revise asks for), then the turn
/// moves on and the driver is woken. 409 unless the turn waits in Needs you for a failed check
/// or when someone answered first.
async fn answer_check(
    state: &AppState,
    sid: &SessionId,
    turn_id: &TurnId,
    revise: Option<String>,
) -> CheckAnswered {
    answer_check_as(state, sid, turn_id, revise, false).await
}

/// [`answer_check`]; `bare` is a revise without the person's comment, which after a check that
/// could not run retries the check alone: the answer is stored with no next attempt, so no
/// writer runs again and the driver runs the checker once more.
async fn answer_check_as(
    state: &AppState,
    sid: &SessionId,
    turn_id: &TurnId,
    revise: Option<String>,
    bare: bool,
) -> CheckAnswered {
    let (store, session) = find_session_store_for_write(state, sid).await?;
    let db = store.db();
    let turn = session.turns.iter().find(|t| &t.id == turn_id);
    let turn =
        turn.ok_or_else(|| Spec002ApiError::not_found(format!("Turn '{turn_id}' not found")))?;
    let waits =
        || Spec002ApiError::conflict("The turn does not wait for a failed check", Vec::new());
    let snapshot = session.launch_snapshot.as_ref();
    let steps = snapshot.map_or(&[][..], |s| s.flow.turns.as_slice());
    let step = steps.iter().find(|s| Some(&s.id) == turn.step_id.as_ref());
    let step = step
        .filter(|_| turn.status == TurnStatus::WaitingForYou)
        .ok_or_else(waits)?;
    let stored = StoredCheck::read(db, sid, turn_id, session.current_round).await?;
    let retry_check = bare && revise.is_some() && stored.not_run_waits();
    let event = match revise {
        Some(comment) => CheckEvent::ReviseStep { comment },
        None => CheckEvent::GoOnAnyway,
    };
    let ctx = CheckContext {
        step,
        checker_grants: &ToolGrantSet::default(),
        declared_documents: &[],
        document_hashes: &BTreeMap::new(),
        yolo_enabled: session.yolo_enabled,
    };
    let next = step_check(&stored.phase(step), event, &ctx).map_err(|_| waits())?;
    let (decision, pending, text) = match next.effect {
        CheckEffect::GoOnUnchecked => (
            GateDecision::Approve,
            Vec::new(),
            WENT_ON_UNCHECKED.to_owned(),
        ),
        CheckEffect::Revise { .. } if retry_check => (
            GateDecision::SendBack {
                note: RETRY_THE_CHECK.to_owned(),
            },
            Vec::new(),
            RETRY_THE_CHECK.to_owned(),
        ),
        CheckEffect::Revise { comment } => {
            let mut latest: BTreeMap<Option<CardId>, SessionCheckpoint> = BTreeMap::new();
            for cp in db.list_checkpoints(sid).await? {
                if &cp.turn_id == turn_id {
                    latest.insert(cp.card_id.clone(), cp);
                }
            }
            let pending = (latest.into_values())
                .map(|cp| SessionCheckpoint {
                    attempt: cp.attempt.saturating_add(1),
                    state: CardExecutionState::Pending,
                    run_id: None,
                    output_validation: Vec::new(),
                    error: None,
                    verdict_approved: None,
                    ended_by: None,
                    updated_at_utc_ms: now_utc_ms(),
                    ..cp
                })
                .collect();
            let text = format!("Revise asked for: {comment}");
            (GateDecision::SendBack { note: comment }, pending, text)
        }
        CheckEffect::NoCheck
        | CheckEffect::RunChecker { .. }
        | CheckEffect::Lock { .. }
        | CheckEffect::NeedsYou { .. } => return Err(waits()),
    };
    let answered = db.check_answers(sid, turn_id).await?.len();
    let record = GateDecisionRecord {
        gate_id: check_answer_gate(turn_id),
        session_id: sid.clone(),
        version: std::num::NonZeroU32::MIN
            .saturating_add(u32::try_from(answered).unwrap_or(u32::MAX)),
        decision: decision.clone(),
        by: Actor::User,
        decided_at_utc_ms: now_utc_ms(),
    };
    if !db.record_check_answer(&record, &pending).await? {
        return Err(Spec002ApiError::conflict(
            "Someone answered this check first",
            Vec::new(),
        ));
    }
    let go_on = decision == GateDecision::Approve;
    let edited = edit_session(db, sid, None, |s| {
        if go_on {
            *s = record_unchecked(s.clone(), turn_id);
        }
        let now = now_utc_ms();
        if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
            let to = if go_on || retry_check {
                TurnStatus::Running
            } else {
                TurnStatus::Pending
            };
            apply_turn_status_transition(t, to, now);
            t.activity.push(make_turn_activity_item(text.clone(), now));
        }
        Ok(true)
    });
    edited.await?;
    wake_driver(state, &store, sid).await;
    let saved = db.get_session(sid, None).await?;
    let saved =
        saved.ok_or_else(|| Spec002ApiError::not_found(format!("Session '{sid}' not found")))?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

/// Wakes the session's driver after a change to its cards, turns or gates, so a session
/// waiting on that change goes on.
pub(crate) async fn wake_driver(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session_id: &SessionId,
) {
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    drivers
        .ensure(Arc::clone(store), runs, session_id.clone())
        .await;
}

/// What the user asks of a session from its header.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionControl {
    Pause,
    StopNow,
    Resume,
    Cancel,
    Finish,
    /// The person's stop now of a session that repeats: what runs is cut as a cancel cuts it,
    /// and it ends `Stopped` ([`stop_rounds`]).
    Stop,
}

type Controlled = Result<(StatusCode, Json<Session>), Spec002ApiError>;

async fn pause_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Pause).await
}

async fn stop_session_now(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::StopNow).await
}

async fn resume_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Resume).await
}

async fn cancel_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Cancel).await
}

async fn finish_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Finish).await
}

/// What a resume reads of the session (here and after a restart): only which gates are still
/// open; it leaves them as they are.
pub(crate) async fn open_gates_state(
    db: &crate::db::WorkspaceDb,
    sid: &SessionId,
) -> Result<SessionState, DaemonError> {
    let mut gates = SessionState::new(Vec::new(), std::num::NonZeroU32::MIN);
    for (gate, _) in db.list_gates(Some(sid)).await?.into_iter().filter(|g| g.1) {
        let (round, decision) = (0, None);
        gates.gates.push(EngineGate {
            gate,
            round,
            decision,
        });
    }
    Ok(gates)
}

/// Pause (the runs going finish first), stop now (they are cut, kept to resume), resume,
/// cancel (cut) or finish (the runs going run to the end of their step, then the turns not done
/// are skipped). The pure lifecycle says which status follows; it is written with its event
/// under the lock a driver starts runs under, so the runs counted are all there are. Under that
/// lock a pause drains the runs going and a stop or cancel cuts them (the driver records
/// them); then the driver is woken. Answers 202, or
/// 409 when the session's status does not allow it; asking again changes nothing.
async fn control_session(state: &AppState, sid: SessionId, control: SessionControl) -> Controlled {
    // Boxed: the future holds whole sessions, and stays off the caller's stack.
    Box::pin(control_session_as(state, sid, control, PauseReason::User)).await
}

/// The Pause asked for in the session's chat: the user's own Pause. `true` when the session's
/// lifecycle moved; `false` when a pause was already under way or held (read under the lock).
pub(crate) async fn pause_session_as_coordinator(
    state: &AppState,
    sid: SessionId,
) -> Result<bool, Spec002ApiError> {
    let control = SessionControl::Pause;
    let moved = Box::pin(control_session_moved(
        state,
        sid,
        control,
        PauseReason::User,
    ))
    .await;
    moved.map(|(moved, _)| moved)
}

/// The person's stop now, paused with `reason` (the emergency stop's own). A pause already
/// under way keeps its own reason, read under the lock.
pub(crate) async fn stop_session_now_as(
    state: &AppState,
    sid: SessionId,
    reason: PauseReason,
) -> Controlled {
    Box::pin(control_session_as(
        state,
        sid,
        SessionControl::StopNow,
        reason,
    ))
    .await
}

async fn control_session_as(
    state: &AppState,
    sid: SessionId,
    control: SessionControl,
    reason: PauseReason,
) -> Controlled {
    let moved = Box::pin(control_session_moved(state, sid, control, reason)).await;
    moved.map(|(_, controlled)| controlled)
}

/// The session's own control, then the same control spread through the sessions inside it.
async fn control_session_moved(
    state: &AppState,
    sid: SessionId,
    control: SessionControl,
    reason: PauseReason,
) -> Result<(bool, (StatusCode, Json<Session>)), Spec002ApiError> {
    if control == SessionControl::Resume {
        crate::disclaimer::require_accepted(state).await?;
    }
    let (store, session) = find_session_store_for_write(state, &sid).await?;
    // A session paused at its cost limit goes on only once the limit was raised (FTR-PRICING).
    let at_limit = PauseReason::Limit {
        kind: flow_contracts::session_runtime::LimitKind::BilledCost,
    };
    if control == SessionControl::Resume && session.pause_reason.as_ref() == Some(&at_limit) {
        let over =
            crate::pricing_db::over_cost_limit(store.db().pool(), Some(&state.data_dir), &sid);
        if over
            .await
            .map_err(|e| Spec002ApiError::internal(e.to_string()))?
        {
            let detail = "Raise this session's limit first.";
            return Err(Spec002ApiError::conflict(detail, Vec::new()));
        }
    }
    let one = control_one(state, &store, sid.clone(), control, reason.clone(), false);
    let moved = Box::pin(one).await?;
    Box::pin(control_inside(state, &store, &sid, control, &reason)).await;
    Ok(moved)
}

/// The pause of a session's parent reaching `child`, started inside it after the pause spread
/// (the spread read the sessions inside before `child` was written): held with its parent, so
/// the parent's resume lifts it.
pub(crate) async fn pause_with_parent(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    child: &SessionId,
    reason: PauseReason,
) {
    let one = control_one(
        state,
        store,
        child.clone(),
        SessionControl::Pause,
        reason,
        true,
    );
    if let Err(err) = Box::pin(one).await {
        tracing::warn!(session = %child, error = %err.0.detail, "not paused with its parent");
    }
}

/// The stop of a session its own driver ended (its flow stopped it, at a gate or a limit, it
/// completed, or its pass failed), spread as the control route's stop is. Its future is named
/// `Send` here: the driver that awaits it is started by the wakes this spread makes.
pub(crate) fn stop_inside<'a>(
    state: &'a AppState,
    store: &'a Arc<WorkspaceStore>,
    root: &'a SessionId,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let (control, reason) = (SessionControl::Stop, PauseReason::User);
        Box::pin(control_inside(state, store, root, control, &reason)).await;
    })
}

/// Why the sessions inside a session whose pass failed are paused.
pub(crate) const PARENT_FAILED: &str = "the session it belongs to failed";

/// The pause of the sessions inside `root`, whose pass failed (its driver's own runs are cut):
/// they keep their work, a retry of their step resumes them and a stop of `root` stops them.
pub(crate) fn pause_inside<'a>(
    state: &'a AppState,
    store: &'a Arc<WorkspaceStore>,
    root: &'a SessionId,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let reason = PauseReason::Failure {
            message: PARENT_FAILED.to_owned(),
        };
        let control = SessionControl::Pause;
        Box::pin(control_inside(state, store, root, control, &reason)).await;
    })
}

/// The resume of `child`, held with its parent, by the parent's step that waits for it again (a
/// retry after the parent's pass failed): as a parent's resume, it goes on with what it held.
pub(crate) async fn resume_with_parent(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    child: &SessionId,
) {
    let (control, reason) = (SessionControl::Resume, PauseReason::User);
    let one = control_one(state, store, child.clone(), control, reason.clone(), true);
    match Box::pin(one).await {
        Ok((true, _)) => Box::pin(control_inside(state, store, child, control, &reason)).await,
        Ok(_) => {}
        Err(err) => tracing::warn!(session = %child, error = %err.0.detail, "not resumed"),
    }
}

/// The stop of `child` and the sessions inside it, whose step's run was cancelled on its own.
pub(crate) async fn stop_with_parent(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    child: &SessionId,
) {
    let (control, reason) = (SessionControl::Stop, PauseReason::User);
    let one = control_one(state, store, child.clone(), control, reason.clone(), true);
    if let Err(err) = Box::pin(one).await {
        tracing::warn!(session = %child, error = %err.0.detail, "not stopped");
    }
    Box::pin(control_inside(state, store, child, control, &reason)).await;
}

/// Spreads `control` through the sessions inside `root` that have not ended, a level at a time
/// from the top, each under its own control lock (never two at once). It goes on below a session
/// that has ended, which may still hold one that has not. A resume goes down only through the
/// sessions it resumed: what waits under a session paused alone stays as it is.
async fn control_inside(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    root: &SessionId,
    control: SessionControl,
    reason: &PauseReason,
) {
    let mut level = vec![root.clone()];
    for _ in 0..flow_contracts::MAX_CHILD_DEPTH {
        let mut below = Vec::new();
        for parent in &level {
            let read = |live| async move {
                let found = store.db().child_session_ids(parent, live).await;
                found.unwrap_or_else(|err| {
                    tracing::warn!(session = %parent, error = %err, "sessions inside not read");
                    Vec::new()
                })
            };
            let (all, live) = (read(false).await, read(true).await);
            let (live, ended): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| live.contains(c));
            if control != SessionControl::Resume {
                below.extend(ended);
            }
            for child in live {
                let one = control_one(state, store, child.clone(), control, reason.clone(), true);
                match Box::pin(one).await {
                    Ok((moved, _)) if moved || control != SessionControl::Resume => {
                        below.push(child);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(session = %child, error = %err.0.detail, "not reached");
                    }
                }
            }
        }
        if below.is_empty() {
            break;
        }
        level = below;
    }
}

/// Whether a session inside `root`, at any depth, has not ended.
async fn live_inside(db: &crate::db::WorkspaceDb, root: &SessionId) -> Result<bool, DaemonError> {
    let tree = db.session_tree(root, None).await?;
    Ok(tree.iter().skip(1).any(|inside| !is_ended(inside.status)))
}

/// Whether a session inside follows its parent's `control`: a pause or a stop now passes over
/// one paused on its own (by the person, at a limit, a quota or a failure); a resume lifts
/// only what [`parent_resume_lifts`] allows; a cancel, a finish or a stop reaches every one.
fn follows_parent(child: &Session, control: SessionControl) -> bool {
    let with_parent = (child.child_of.as_ref()).and_then(|l| l.paused_with_parent);
    let paused = matches!(child.status, SessionStatus::Paused | SessionStatus::Pausing);
    match control {
        SessionControl::Pause | SessionControl::StopNow => {
            with_parent == Some(true) || !(paused && child.pause_reason.is_some())
        }
        SessionControl::Resume => parent_resume_lifts(child),
        SessionControl::Cancel | SessionControl::Finish | SessionControl::Stop => true,
    }
}

/// One session's control; `by_parent` when it is spread from the session above.
async fn control_one(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    sid: SessionId,
    control: SessionControl,
    reason: PauseReason,
    by_parent: bool,
) -> Result<(bool, (StatusCode, Json<Session>)), Spec002ApiError> {
    // A chat reply in flight is cut once the control is accepted, and again once the status is
    // written (for a message that came in between): it leaves one note, never half an answer.
    let cut_replies = || {
        if matches!(control, SessionControl::StopNow | SessionControl::Cancel) {
            crate::coordinator_tools::cut_cards_step_run(state, &sid);
            state.run_manager.coordinator_runs().cut(&sid);
        }
    };
    let db = store.db();
    let lock = state.session_drivers.control(&sid);
    let held = lock.lock().await;
    let live = state.run_manager.session_runs(&sid).await;
    // A live driver may hold a run that has ended but is not recorded yet: it settles a pause
    // (Pausing, then Paused once every run is recorded) and the turns a finish leaves going.
    let driven = state.session_drivers.driving(&sid);
    let gates = open_gates_state(db, &sid).await?;
    let request = match control {
        SessionControl::Pause => Some(LifecycleRequest::Pause {
            reason: reason.clone(),
            finishing_runs: u32::try_from(live.len())
                .unwrap_or(u32::MAX)
                .max(u32::from(driven)),
        }),
        SessionControl::StopNow => Some(LifecycleRequest::StopNow {
            reason: reason.clone(),
        }),
        SessionControl::Resume => Some(LifecycleRequest::Resume),
        SessionControl::Cancel | SessionControl::Stop => Some(LifecycleRequest::Cancel),
        SessionControl::Finish => None,
    };
    // A stop, cancel or finish ends the session's breakpoint holds (one already paused also
    // when the session stays as it is); the runs it cuts take their waiting holds along.
    let release = match control {
        SessionControl::StopNow | SessionControl::Stop => {
            Some(flow_contracts::session_runtime::BreakpointRelease::Stopped)
        }
        SessionControl::Cancel => {
            Some(flow_contracts::session_runtime::BreakpointRelease::Cancelled)
        }
        SessionControl::Finish => {
            Some(flow_contracts::session_runtime::BreakpointRelease::Finished)
        }
        SessionControl::Pause | SessionControl::Resume => None,
    };
    let by = match reason {
        PauseReason::User | PauseReason::EmergencyStop => Actor::User,
        PauseReason::Restart
        | PauseReason::Quota { .. }
        | PauseReason::Limit { .. }
        | PauseReason::Failure { .. }
        | PauseReason::DisclaimerRequired => Actor::System,
    };
    let release_holds = |live_too: bool| {
        let (held, sid) = (&state.session_drivers.held, &sid);
        let release = release.map(|r| (r, by.clone(), live_too));
        async move {
            if let Some(release) = release {
                crate::breakpoints_routes::release_holds(held, db, sid, release).await;
            }
        }
    };
    let mut saved = None;
    for _ in 0..8 {
        let Some(mut session) = db.get_session(&sid, None).await? else {
            return Err(Spec002ApiError::not_found(format!(
                "Session '{sid}' not found"
            )));
        };
        // Read under the lock: a session inside that does not follow its parent stays as it is.
        if by_parent && !follows_parent(&session, control) {
            return Ok((false, (StatusCode::ACCEPTED, Json(session))));
        }
        let read = session.updated_at_utc_ms;
        let current = Lifecycle {
            status: session.status,
            pause_reason: session.pause_reason.clone(),
            finishing_runs: session.finishing_runs_count.unwrap_or(0),
        };
        let blocked = (session.blocked_by.as_ref()).is_some_and(|b| !b.is_empty());
        let request = match (&request, current.status, &current.pause_reason) {
            (
                Some(LifecycleRequest::StopNow {
                    reason: PauseReason::EmergencyStop,
                }),
                SessionStatus::Pausing,
                Some(theirs),
            ) => Some(LifecycleRequest::StopNow {
                reason: theirs.clone(),
            }),
            _ => request.clone(),
        };
        let next = match &request {
            Some(request @ LifecycleRequest::Resume) => {
                transition(&current, request, &gates).map(|next| keep_block(next, blocked))
            }
            Some(request) => transition(&current, request, &gates),
            None if is_ended(current.status) => Err(LifecycleError::Ended(current.status)),
            None => Ok(Lifecycle {
                status: SessionStatus::Completed,
                pause_reason: None,
                finishing_runs: 0,
            }),
        };
        // A failed pass paused the sessions inside (`pause_inside`): the person's stop or cancel
        // of it ends them by the spread after this one; the failed session stays as it is.
        if matches!(next, Err(LifecycleError::Ended(SessionStatus::Failed)))
            && !by_parent
            && matches!(control, SessionControl::Stop | SessionControl::Cancel)
            && live_inside(db, &sid).await?
        {
            let session = with_stopped_by(store, session).await?;
            return Ok((false, (StatusCode::ACCEPTED, Json(session))));
        }
        let next = next.map_err(|err| {
            let detail = match err {
                LifecycleError::Ended(status) => format!("The session has ended ({status:?})"),
                LifecycleError::NotPaused(status) => {
                    format!("Only a paused session resumes; this one is {status:?}")
                }
            };
            Spec002ApiError::conflict(detail, Vec::new())
        })?;
        cut_replies();
        let next = match control {
            SessionControl::Stop => Lifecycle {
                status: SessionStatus::Stopped,
                ..next
            },
            SessionControl::Pause
            | SessionControl::StopNow
            | SessionControl::Resume
            | SessionControl::Cancel
            | SessionControl::Finish => next,
        };
        if next == current {
            release_holds(false).await;
            let session = with_stopped_by(store, session).await?;
            return Ok((false, (StatusCode::ACCEPTED, Json(session))));
        }
        let now = now_utc_ms();
        let ending = match control {
            SessionControl::Finish => Some("Skipped: the session was finished"),
            SessionControl::Cancel => Some("Skipped: the session was cancelled"),
            SessionControl::Stop => Some("Skipped: the session was stopped"),
            SessionControl::Pause | SessionControl::StopNow | SessionControl::Resume => None,
        };
        if let Some(text) = ending {
            // An end takes away the wait for a next round.
            if let Some(repeat) = &mut session.repeat_state {
                repeat.next_round_at_utc_ms = None;
            }
            // A turn whose run is going finishes first (or is cut); the driver skips it if it
            // is not done. A cancel leaves a failed turn as it failed.
            let open = session.turns.iter_mut().filter(|t| match t.status {
                TurnStatus::Done | TurnStatus::Skipped => false,
                TurnStatus::Running => live.is_empty() && !driven,
                TurnStatus::Failed => control == SessionControl::Finish,
                TurnStatus::Pending | TurnStatus::WaitingForYou => true,
            });
            for turn in open {
                apply_turn_status_transition(turn, TurnStatus::Skipped, now);
                turn.activity
                    .push(make_turn_activity_item(text.to_owned(), now));
            }
        }
        let paused_at = session.paused_at_utc_ms.unwrap_or(now);
        session.paused_at_utc_ms = next.pause_reason.as_ref().map(|_| paused_at);
        session.finishing_runs_count =
            (next.status == SessionStatus::Pausing).then_some(next.finishing_runs);
        if control == SessionControl::Finish {
            session.finished_by_user_at_utc_ms = Some(now);
        }
        if control == SessionControl::Stop {
            session.stop = Some(stopped_by_you(StopWhen::Now, session.current_round, now));
        }
        session.status = next.status;
        session.pause_reason.clone_from(&next.pause_reason);
        // A pause or stop now from above marks the session so its parent's resume lifts it;
        // any other control clears the mark (a pause asked of it alone is its own).
        if let Some(link) = &mut session.child_of {
            let spread = matches!(control, SessionControl::Pause | SessionControl::StopNow);
            link.paused_with_parent = (by_parent && spread).then_some(true);
        }
        session.updated_at_utc_ms = now;
        match db.update_session(&session, read).await {
            Err(DaemonError::Conflict { .. }) => {}
            written => {
                saved = Some((written?, next));
                break;
            }
        }
    }
    let Some((Some(session), next)) = saved else {
        return Err(Spec002ApiError::conflict(
            "The session kept changing; try again",
            Vec::new(),
        ));
    };
    cut_replies();
    let event = match control {
        SessionControl::Pause if next.status == SessionStatus::Pausing => {
            SessionEvent::SessionPausing {
                reason,
                finishing_runs_count: next.finishing_runs,
            }
        }
        SessionControl::Pause | SessionControl::StopNow => SessionEvent::SessionPaused {
            reason: next.pause_reason.clone().unwrap_or(reason),
        },
        SessionControl::Resume => SessionEvent::SessionResumed { by: Actor::User },
        SessionControl::Cancel | SessionControl::Finish | SessionControl::Stop => {
            SessionEvent::SessionFinished {
                status: next.status,
            }
        }
    };
    let runs = &state.run_manager;
    if control == SessionControl::Stop {
        let (when, round) = (StopWhen::Now, session.current_round);
        let asked = SessionEvent::StopAsked {
            when,
            round,
            by: by.clone(),
        };
        crate::session_driver::commit_session_event(store, runs, &sid, None, asked).await?;
    }
    crate::session_driver::commit_session_event(store, runs, &sid, None, event).await?;
    // The tokens fire under the lock, so a resume right after cannot meet a late cancel; a
    // finish lets the runs going run to the end of their step.
    let cancels = matches!(
        control,
        SessionControl::StopNow | SessionControl::Cancel | SessionControl::Stop
    );
    release_holds(cancels).await;
    for run_id in &live {
        match control {
            SessionControl::Pause => state.run_manager.drain_run(run_id).await,
            SessionControl::StopNow => state.run_manager.stop_run_now(run_id).await,
            SessionControl::Cancel | SessionControl::Stop => {
                state.run_manager.signal_cancel(run_id).await;
            }
            SessionControl::Resume | SessionControl::Finish => {}
        }
    }
    drop(held);
    for run_id in live.iter().filter(|_| cancels) {
        let _ = state.run_manager.cancel_run(run_id).await;
    }
    wake_driver(state, store, &sid).await;
    let session = with_stopped_by(store, session).await?;
    Ok((true, (StatusCode::ACCEPTED, Json(session))))
}

async fn delete_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        if let Some(saved) = delete_session_turn_once(&store, session, &turn_id).await? {
            break saved;
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`delete_session_turn`]; `Ok(None)` when its write met another write.
async fn delete_session_turn_once(
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(turn_idx) = session.turns.iter().position(|turn| turn.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    let removed = session.turns.remove(turn_idx);
    for (idx, turn) in session.turns.iter_mut().enumerate() {
        turn.order_index = u32::try_from(idx).unwrap_or(u32::MAX);
    }

    if session.active_turn_id.as_ref() == Some(&removed.id) {
        session.active_turn_id = session
            .turns
            .iter()
            .find(|turn| {
                matches!(
                    turn.status,
                    TurnStatus::Pending | TurnStatus::WaitingForYou | TurnStatus::Running
                )
            })
            .map(|turn| turn.id.clone());
    }

    // Deleting a turn never reopens a session the driver ended (StoppedAtLimit, Completed).
    let reopens = !keeps_ended_status(&session);
    recompute_status_preserving_explicit_pause(&mut session, reopens);
    session.updated_at_utc_ms = now_utc_ms();

    write_session(store, &session, read).await
}

// ─── BOARD CARDS ────────────────────────────────────────────────────────────

const MAX_CARD_TITLE_CHARS: usize = 300;
const MAX_CARD_BRIEF_CHARS: usize = 32_000;
const MAX_CARD_CRITERIA_CHARS: usize = 32_000;
pub(crate) const MAX_CARD_COMMENT_CHARS: usize = 4_000;

/// Checks one text field a card route writes: refuses secrets (422, `forbidden_secret`),
/// control characters other than line breaks and tabs (`control_characters`), and values over
/// `max_chars` characters (`too_long`), naming `field`.
pub(crate) fn check_card_text(
    field: impl Into<String>,
    text: &str,
    max_chars: usize,
) -> Result<(), FieldValidationError> {
    let field = field.into();
    if let Err(mut err) = ensure_no_secret(&text) {
        err.field = field;
        return Err(err);
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(field_err(
            field,
            "control_characters",
            "Text must not contain control characters other than line breaks and tabs",
        ));
    }
    if text.chars().count() > max_chars {
        return Err(field_err(
            field,
            "too_long",
            format!("Text must be at most {max_chars} characters"),
        ));
    }
    Ok(())
}

fn check_card_fields(
    prefix: &str,
    title: Option<&str>,
    brief: Option<&str>,
    acceptance_criteria: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) {
    let name = |f: &str| {
        if prefix.is_empty() {
            f.to_owned()
        } else {
            format!("{prefix}.{f}")
        }
    };
    if let Some(t) = title
        && let Err(err) = check_card_text(name("title"), t, MAX_CARD_TITLE_CHARS)
    {
        errors.push(err);
    }
    if let Some(b) = brief
        && let Err(err) = check_card_text(name("brief"), b, MAX_CARD_BRIEF_CHARS)
    {
        errors.push(err);
    }
    if let Some(c) = acceptance_criteria
        && let Err(err) = check_card_text(name("acceptance_criteria"), c, MAX_CARD_CRITERIA_CHARS)
    {
        errors.push(err);
    }
}

/// Refuses a secret in any other text of a card request (its group, tags, names and codes),
/// which `check_card_fields` does not read one by one. Adds nothing when a field of the
/// request was already refused as a secret.
fn check_card_request<T: serde::Serialize>(
    prefix: &str,
    request: &T,
    errors: &mut Vec<FieldValidationError>,
) {
    if errors.iter().any(|e| e.code == "forbidden_secret") {
        return;
    }
    if let Err(mut err) = ensure_no_secret(request) {
        if !prefix.is_empty() {
            err.field = format!("{prefix}.{}", err.field);
        }
        errors.push(err);
    }
}

fn validate_card_update_text(req: &UpdateSessionCardRequest) -> Result<(), Spec002ApiError> {
    let mut errors = Vec::new();
    if let Some(ref raw_title) = req.title
        && raw_title.trim().is_empty()
    {
        errors.push(field_err(
            "title",
            "required",
            "Card title must not be empty",
        ));
    }
    check_card_fields(
        "",
        req.title.as_deref(),
        req.brief.as_deref(),
        req.acceptance_criteria.as_deref(),
        &mut errors,
    );
    check_card_request("", req, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        let detail = errors.first().map_or_else(
            || "Card update validation failed".to_owned(),
            |e| e.message.clone(),
        );
        Err(Spec002ApiError::unprocessable(detail, errors))
    }
}

fn validate_card_drafts_text(
    drafts: &[flow_contracts::StructuredCardDraft],
    require_title: bool,
) -> Result<(), Spec002ApiError> {
    let mut errors = Vec::new();
    for (idx, draft) in drafts.iter().enumerate() {
        let prefix = format!("cards.{idx}");
        if require_title && draft.title.trim().is_empty() {
            errors.push(field_err(
                format!("{prefix}.title"),
                "required",
                "Card title must not be empty",
            ));
        }
        check_card_fields(
            &prefix,
            Some(&draft.title),
            Some(&draft.brief),
            draft.acceptance_criteria.as_deref(),
            &mut errors,
        );
        check_card_request(&prefix, draft, &mut errors);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        let detail = errors.first().map_or_else(
            || "Card sync validation failed".to_owned(),
            |e| e.message.clone(),
        );
        Err(Spec002ApiError::unprocessable(detail, errors))
    }
}

async fn create_session_card(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateSessionCardRequest>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let (saved, _) = Box::pin(add_session_card(&state, &SessionId::new(id), req)).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// Adds a card to the Backlog of `session_id` as the user's New card does and wakes the
/// session's driver (unless the card is a chat draft waiting for acceptance); answers the
/// session and the new card's code.
pub(crate) async fn add_session_card(
    state: &AppState,
    session_id: &SessionId,
    req: CreateSessionCardRequest,
) -> Result<(Session, String), Spec002ApiError> {
    let is_chat_draft = req.chat_draft == Some(true);
    let (store, session) = find_session_store_for_write(state, session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let (saved, code) = loop {
        let session = tries.next().await?;
        if let Some(saved) = create_session_card_once(&store, session, req.clone()).await? {
            break saved;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    if !is_chat_draft {
        wake_driver(state, &store, session_id).await;
    }
    let saved = with_stopped_by(&store, saved).await?;
    Ok((saved, code))
}

/// One try of [`create_session_card`]: its code, dependency check, folder and owner route are
/// worked out on `session` as read; `Ok(None)` when its write met another write. Answers the
/// session as written and the new card's code.
async fn create_session_card_once(
    store: &WorkspaceStore,
    mut session: Session,
    req: CreateSessionCardRequest,
) -> Result<Option<(Session, String)>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let trimmed_title = req.title.trim();
    let mut errors = Vec::new();
    if trimmed_title.is_empty() {
        errors.push(field_err("title", "required", "Card title is required"));
    }
    check_card_fields(
        "",
        Some(&req.title),
        Some(&req.brief),
        req.acceptance_criteria.as_deref(),
        &mut errors,
    );
    check_card_request("", &req, &mut errors);
    if !errors.is_empty() {
        let detail = errors.first().map_or_else(
            || "Card validation failed".to_owned(),
            |e| e.message.clone(),
        );
        return Err(Spec002ApiError::unprocessable(detail, errors));
    }

    let code = req
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let code = match code {
        Some(code) => code,
        None => {
            let issued = store.db().card_code_high(&session_id).await?;
            next_card_code(&session_id, &session.cards, issued)
        }
    };

    // Two codes that make one branch name ("K 1", "k-1" and "K-1") would share one card branch.
    if let Some(other) = card_with_branch_of(&session_id, &session.cards, &code) {
        let why = format!(
            "Card {} already has the branch the code '{code}' makes; choose another code",
            other.code
        );
        return Err(unprocessable_field("code", "card_branch_taken", why));
    }

    // A card starts on the Backlog; only its work moves it on.
    if req.column != BoardColumn::Backlog {
        let why = "A new card starts on the Backlog; its work moves it on from there";
        return Err(unprocessable_field("column", "backlog_only", why));
    }

    let now = now_utc_ms();
    let new_deps = req.depends_on_codes.clone();
    let card = SessionCard {
        owner_tag: None,
        column_entered_at_utc_ms: None,
        keep_unfinished_branch: None,
        taken_back_delivery_id: None,
        later: None,
        preselected: None,
        auto_approved: None,
        qa_passed: None,
        qa_not_passed_flag: None,
        id: CardId::generate(),
        session_id: session_id.clone(),
        code,
        title: trimmed_title.to_owned(),
        brief: req.brief,
        acceptance_criteria: req
            .acceptance_criteria
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty()),
        column: BoardColumn::Backlog,
        group_name: req
            .group_name
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty()),
        folder_id: trim_opt(req.folder_id),
        group_id: trim_opt(req.group_id),
        tags: req.tags,
        depends_on_codes: req.depends_on_codes,
        assigned_agent_name: req
            .assigned_agent_name
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty()),
        author_name: req
            .author_name
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .unwrap_or("User")
            .to_owned(),
        round: req.round.unwrap_or(session.current_round),
        iteration: 1,
        max_iterations: card_round_limit(&session),
        size: req.size.unwrap_or_default(),
        branch_name: None,
        commits_count: 0,
        branch_gone: None,
        passed_qa_first_try: false,
        sent_back_count: 0,
        total_tokens: 0,
        updated_at_utc_ms: now,
        stopped_by: None,
        conflict_retry_used: None,
        folder_commits: None,
        kind: None,
        related_card_ids: None,
        chosen_for_round: None,
        chat_draft: req.chat_draft.filter(|&b| b),
        pending_chat_return: None,
    };

    let code = card.code.clone();
    session.cards.push(card);
    let linked_folders =
        load_probed_project_folders(store, session.project_id.as_ref(), now).await?;
    validate_and_resolve_cards(
        &mut session.cards,
        session.folder_bindings.as_deref(),
        &linked_folders,
    )?;
    route_cards(&mut session, &[&code])?;
    // A cycle inside a linked group keeps its own answer (group_dependency_cycle).
    if !new_deps.is_empty() {
        check_card_dependencies(&session.cards, &new_deps)?;
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    let written = write_session(store, &session, read).await?;
    Ok(written.map(|saved| (saved, code)))
}

async fn update_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionCardRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id_raw));
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    }
    validate_card_update_text(&req)?;
    Box::pin(change_card(&state, &store, session, &card_id, req, None)).await
}

/// A person's edit of one card. For a session with a flow its driver decides it on its own
/// state and writes it in one step ([`SessionCommand::EditCard`]): the run cannot take the card
/// between the check and the write. Without a flow the same rule holds with nothing held by a
/// run. An edit moves no card and emits no `CardMoved`: the estimate follows the edit here.
/// `dependency` is applied to the card as each try reads it.
async fn change_card(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: Session,
    card_id: &CardId,
    req: UpdateSessionCardRequest,
    dependency: Option<CardDependencyEdit>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let accepted_draft = req.chat_draft == Some(false);
    if session.launch_snapshot.is_some() {
        let command = SessionCommand::EditCard {
            card_id: card_id.clone(),
            edit: Box::new(req),
            dependency,
        };
        ask_card_change(state, store, &session_id, command).await?;
    } else {
        let mut tries = SessionTries::new(store, session);
        loop {
            let session = tries.next().await?;
            let (req, dependency) = (req.clone(), dependency.as_ref());
            let edited = update_session_card_once(store, session, card_id, req, dependency, None);
            if edited.await?.is_some() {
                break;
            }
        }
    }
    if accepted_draft {
        wake_driver(state, store, &session_id).await;
    }
    let saved = store.db().get_session(&session_id, None).await?;
    let saved = saved.ok_or_else(|| Spec002ApiError::not_found("Session not found"))?;
    let saved = Box::pin(refreshed_session(store, &state.run_manager, saved)).await;
    Ok(Json(with_stopped_by(store, saved).await?))
}

/// Hands a person's change of a card to the session's driver and answers what it decided.
async fn ask_card_change(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session_id: &SessionId,
    command: SessionCommand,
) -> Result<(), Spec002ApiError> {
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    let answers = drivers.ask(Arc::clone(store), runs, session_id.clone(), vec![command]);
    match answers.await?.into_iter().next() {
        Some(Answer::CardChanged(changed)) => changed,
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::Settled(_),
        )
        | None => Err(crate::delivery_routes::unexpected()),
    }
}

/// The 409 of a change to a card refused with `code`, `why` said as one sentence.
pub(crate) fn card_refused(code: &str, why: String) -> Spec002ApiError {
    let field = field_err("card_id", code, why.clone());
    Spec002ApiError::conflict(why, vec![field])
}

/// The refusal code of a card the run holds, or that other cards wait for.
pub(crate) const fn locked_code(locked: &CardLocked) -> &'static str {
    match locked {
        CardLocked::DependedOn(_) => "card_waited_for",
        CardLocked::NotInBacklog(_) | CardLocked::Working | CardLocked::Chosen => "card_held",
    }
}

/// One try of a card edit ([`change_card`]): an edit that changes the card is refused (409)
/// while the run holds it ([`check_edit`] over `run`, the engine's state of a session whose run
/// goes on); its dependency and folder checks and the owner route are worked out on `session`
/// as read, and so is the card's new list of dependencies when `dependency` changes one of
/// them; `Ok(None)` when its write met another write.
pub(crate) async fn update_session_card_once(
    store: &WorkspaceStore,
    mut session: Session,
    card_id: &CardId,
    mut req: UpdateSessionCardRequest,
    dependency: Option<&CardDependencyEdit>,
    run: Option<&SessionState>,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(card_idx) = session.cards.iter().position(|card| card.id == *card_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    validate_card_update_text(&req)?;

    let Some(card_snapshot) = session.cards.get(card_idx).cloned() else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    if let Some(change) = dependency {
        let mut deps = card_snapshot.depends_on_codes.clone();
        match change {
            CardDependencyEdit::Add(code) if !deps.contains(code) => deps.push(code.clone()),
            CardDependencyEdit::Add(_) => {}
            CardDependencyEdit::Remove(code) if deps.contains(code) => deps.retain(|d| d != code),
            CardDependencyEdit::Remove(code) => {
                let why = format!("The card does not wait for '{code}'");
                return Err(Spec002ApiError::not_found(why));
            }
        }
        req.depends_on_codes = Some(deps);
    }
    let deps_changed =
        (req.depends_on_codes.as_ref()).is_some_and(|d| *d != card_snapshot.depends_on_codes);
    let added: Vec<String> = (req.depends_on_codes.iter().flatten())
        .filter(|c| !card_snapshot.depends_on_codes.contains(c))
        .cloned()
        .collect();

    // A card moves only when its work moves it, or when a person returns it (`/return`). The
    // column it is in is accepted and changes nothing, so a whole card sent back still works.
    if req.column.is_some_and(|c| c != card_snapshot.column) {
        let why = "A card moves when its work moves it; you can return it to the Backlog";
        let field = field_err("column", "moved_by_its_work", why);
        return Err(Spec002ApiError::conflict(why, vec![field]));
    }

    if let Some(ref raw_folder_id) = req.folder_id {
        let trimmed = raw_folder_id.trim();
        let next_folder_id = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        if card_snapshot.column != BoardColumn::Backlog && next_folder_id != card_snapshot.folder_id
        {
            return Err(Spec002ApiError::unprocessable(
                "Card folder_id cannot be changed outside Backlog",
                vec![FieldValidationError {
                    field: "folder_id".to_owned(),
                    code: "folder_locked_outside_backlog".to_owned(),
                    message: format!(
                        "Cannot change folder_id on card '{}' once it has moved out of Backlog",
                        card_snapshot.code
                    ),
                }],
            ));
        }
    }

    if req.chat_draft == Some(true) && card_snapshot.chat_draft != Some(true) {
        let why =
            "Only a draft card from the chat can hold chat_draft; it cannot be turned back on.";
        return Err(unprocessable_field(
            "chat_draft",
            "cannot_mark_chat_draft",
            why,
        ));
    }

    let now = now_utc_ms();
    if let Some(card) = session.cards.get_mut(card_idx) {
        if let Some(raw_title) = req.title {
            card.title = raw_title.trim().to_owned();
        }
        if let Some(brief) = req.brief {
            card.brief = brief;
        }
        if let Some(acceptance_criteria) = req.acceptance_criteria {
            let trimmed = acceptance_criteria.trim();
            card.acceptance_criteria = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(group_name) = req.group_name {
            let trimmed = group_name.trim();
            card.group_name = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(folder_id) = req.folder_id {
            card.folder_id = trim_opt(Some(folder_id));
        }
        if let Some(group_id) = req.group_id {
            card.group_id = trim_opt(Some(group_id));
        }
        if let Some(tags) = req.tags {
            card.tags = tags;
        }
        if let Some(depends_on_codes) = req.depends_on_codes {
            card.depends_on_codes = depends_on_codes;
        }
        if let Some(assigned_agent_name) = req.assigned_agent_name {
            let trimmed = assigned_agent_name.trim();
            card.assigned_agent_name = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(size) = req.size {
            card.size = size;
        }
        if let Some(keep) = req.keep_unfinished_branch {
            card.keep_unfinished_branch = keep.then_some(true);
        }
        if let Some(later) = req.later {
            card.later = later.then_some(true);
        }
        if let Some(preselected) = req.preselected {
            card.preselected = Some(preselected);
        }
        if let Some(chat_draft) = req.chat_draft {
            card.chat_draft = chat_draft.then_some(true);
        }
        if req.dismiss_chat_return == Some(true) {
            card.pending_chat_return = None;
        }
        card.updated_at_utc_ms = now;
    }
    // A write that changes nothing on the card (or only clears a pending chat return request)
    // is no edit: the run may hold the card.
    let edited = session.cards.get(card_idx).is_some_and(|c| {
        let updated_at_utc_ms = card_snapshot.updated_at_utc_ms;
        let pending_chat_return = card_snapshot.pending_chat_return.clone();
        SessionCard {
            updated_at_utc_ms,
            pending_chat_return,
            ..c.clone()
        } != card_snapshot
    });
    // An edit leaves the card's owner as it is: only a new owner input is routed.
    let owner_input_changed = session.cards.get(card_idx).is_some_and(|c| {
        (&c.tags, &c.assigned_agent_name, &c.folder_id)
            != (
                &card_snapshot.tags,
                &card_snapshot.assigned_agent_name,
                &card_snapshot.folder_id,
            )
    });
    // A dependency added on its own is checked before the groups, so that a cycle inside a
    // linked group is named.
    if deps_changed && dependency.is_some() {
        check_card_dependencies(&session.cards, &added)?;
    }

    let linked_folders =
        load_probed_project_folders(store, session.project_id.as_ref(), now).await?;
    validate_and_resolve_cards(
        &mut session.cards,
        session.folder_bindings.as_deref(),
        &linked_folders,
    )?;
    if owner_input_changed {
        route_cards(&mut session, &[&card_snapshot.code])?;
    }
    if deps_changed && dependency.is_none() {
        check_card_dependencies(&session.cards, &added)?;
    }
    if edited {
        let refused = |l: CardLocked| card_refused(locked_code(&l), l.to_string());
        check_edit(&card_snapshot, run).map_err(refused)?;
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    write_session(store, &session, read).await
}

/// Refuses (422 on `depends_on_codes`) a dependency among `added` on a code no card of the
/// session has (`unknown_card`), and cards that would wait for each other (`dependency_cycle`,
/// the cycle named).
fn check_card_dependencies(cards: &[SessionCard], added: &[String]) -> Result<(), Spec002ApiError> {
    let known = |code: &&str| cards.iter().any(|c| c.code == *code);
    let unknown: Vec<&str> = added
        .iter()
        .map(String::as_str)
        .filter(|c| !known(c))
        .collect();
    if !unknown.is_empty() {
        let why = format!(
            "No card of this session has the code {}",
            unknown.join(", ")
        );
        return Err(unprocessable_field("depends_on_codes", "unknown_card", why));
    }
    validate_card_dependency_graph(cards).map_err(|cycle| {
        let why = format!(
            "These cards would wait for each other: {}",
            cycle.codes.join(" -> ")
        );
        unprocessable_field("depends_on_codes", "dependency_cycle", why)
    })
}

/// The session's plan, computed from its cards on each read. A pure read: the store is opened
/// read-only, and nothing is written or started.
async fn get_session_plan(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionPlanResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let sid = &session_id;
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| async move {
            Ok(store.db().get_session(sid, None).await?)
        })
        .await?;
    let WorkspaceSearch::Found(session) = found else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    let snap = session.launch_snapshot.as_ref();
    let steps = snap.map(|s| s.flow.turns.as_slice()).unwrap_or_default();
    let default = snap.and_then(|s| s.default_max_parallel_cards);
    let plan = compute_waves(session.id.clone(), &session.cards, steps, default);
    Ok(Json(plan))
}

/// `GET /api/sessions/{id}/rounds`: the record of each round of the session, read from its
/// workspace store, and how many rounds keep their details. Read only.
async fn get_session_rounds(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionRoundsResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                if store.db().get_session(&sid, project).await?.is_none() {
                    return Ok(None);
                }
                Ok(Some(store.db().list_session_rounds(&sid).await?))
            }
        })
        .await?;
    let rounds = found.into_write_result(format!("Session '{sid}' not found"))?;
    let kept = user_settings(&state).await.kept_rounds;
    let kept_rounds = (kept.or(NonZeroU32::new(DEFAULT_KEPT_ROUNDS))).unwrap_or(NonZeroU32::MIN);
    Ok(Json(SessionRoundsResponse {
        rounds,
        kept_rounds,
    }))
}

/// The person's stop of a session that repeats, in `round`.
fn stopped_by_you(when: StopWhen, round: u32, at_utc_ms: i64) -> SessionStop {
    SessionStop {
        cause: StopCause::User { when },
        round,
        turn_id: None,
        reason: "Stopped by you.".to_owned(),
        at_utc_ms,
    }
}

/// Why the person's stop of `session`'s rounds is refused: it has ended, or it runs once.
fn stop_refusal(session: &Session) -> Option<Spec002ApiError> {
    let snap = session.launch_snapshot.as_ref();
    let repeat = snap.and_then(|s| resolved_repeat(s.flow.repeat.as_ref(), s.repeat.as_ref()));
    let why = if is_ended(session.status) {
        "The session has ended."
    } else if !repeat.is_some_and(|r| round_plan(r).max_rounds > NonZeroU32::MIN) {
        "This session does not repeat. Use Finish or Cancel."
    } else {
        return None;
    };
    Some(Spec002ApiError::conflict(why, Vec::new()))
}

/// `POST /api/sessions/{id}/rounds/start-now`: a session waiting between two rounds starts the
/// next one now (its driver starts it once woken). Answers the session.
async fn start_round_now(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = tries.next().await?;
        let waits = (session.repeat_state).is_some_and(|r| r.next_round_at_utc_ms.is_some());
        let why = if waits && session.pause_reason.is_some() {
            "Resume the session first."
        } else if !waits || session.status != SessionStatus::BetweenRounds {
            "This session is not between rounds."
        } else {
            let read = session.updated_at_utc_ms;
            session.updated_at_utc_ms = now_utc_ms();
            let repeat = session.repeat_state.get_or_insert_default();
            repeat.next_round_at_utc_ms = Some(session.updated_at_utc_ms);
            match write_session(&store, &session, read).await? {
                Some(saved) => break saved,
                None => continue,
            }
        };
        return Err(Spec002ApiError::conflict(why, Vec::new()));
    };
    wake_driver(&state, &store, &sid).await;
    let saved = with_stopped_by(&store, saved).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

/// `POST /api/sessions/{id}/rounds/stop`: the person stops a session that repeats. After this
/// round: the round going (or the one that ended, between rounds) finishes, then the session
/// ends `Stopped`. Now: what runs is cut, the steps not done are skipped and it ends `Stopped`.
/// Answers the session.
async fn stop_rounds(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<StopRoundsRequest>,
) -> Controlled {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    // A failed session has no round left: its stop ends at once what its failure paused.
    let failed = session.status == SessionStatus::Failed && live_inside(store.db(), &sid).await?;
    if !failed && let Some(refused) = stop_refusal(&session) {
        return Err(refused);
    }
    if failed || req.when == StopWhen::Now {
        return Box::pin(control_session(&state, sid, SessionControl::Stop)).await;
    }
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = tries.next().await?;
        if let Some(refused) = stop_refusal(&session) {
            return Err(refused);
        }
        let read = session.updated_at_utc_ms;
        let round = session.current_round.max(1);
        let repeat = session.repeat_state.get_or_insert_default();
        if repeat.stop_after_round.is_some() {
            break session;
        }
        repeat.stop_after_round = NonZeroU32::new(round);
        session.updated_at_utc_ms = now_utc_ms();
        let (when, by) = (StopWhen::AfterRound, Actor::User);
        let asked = SessionEvent::StopAsked { when, round, by };
        let events = vec![NewEvent::session(sid.clone(), None, asked)];
        match store
            .db()
            .update_session_logged(&session, read, events)
            .await
        {
            Err(DaemonError::Conflict { .. }) => {}
            written => {
                let missing = || Spec002ApiError::not_found(format!("Session '{sid}' not found"));
                break written?.ok_or_else(missing)?;
            }
        }
    };
    wake_driver(&state, &store, &sid).await;
    let saved = with_stopped_by(&store, saved).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

/// The graph a session runs and the per-card steps whose owners take its cards.
pub(crate) struct CardRouting {
    /// The session's run graph, the one its driver runs ([`session_run_graph`]).
    pub(crate) graph: FlowGraph,
    /// The per-card steps its turns run whose owners are checked ([`checks_owners`]: an entry
    /// router leads into them), in order: the steps a card's runs start owners at.
    pub(crate) steps: Vec<StepId>,
    titles: BTreeMap<StepId, String>,
}

/// The session's run graph and the per-card steps whose owners take its cards. `None` when it
/// has no flow or no such step; its cards then have no owner routes and are not checked.
pub(crate) fn card_routing(session: &Session) -> Option<CardRouting> {
    let snap = session.launch_snapshot.as_ref()?;
    let graph = session_run_graph(snap).ok()?;
    let mut defs: Vec<&flow_contracts::FlowTurnDef> = turn_steps(&session.turns, &snap.flow.turns)
        .into_iter()
        .filter(|(turn, _)| turn.status != TurnStatus::Skipped)
        .filter_map(|(_, step)| step)
        .filter(|s| s.step_mode == Some(StepMode::PerCardLoop) && checks_owners(&graph, &s.id))
        .collect();
    defs.sort_by_key(|s| s.order_index);
    defs.dedup_by(|a, b| a.id == b.id);
    if defs.is_empty() {
        return None;
    }
    let titles = (defs.iter()).map(|s| (s.id.clone(), s.title.clone()));
    Some(CardRouting {
        steps: defs.iter().map(|s| s.id.clone()).collect(),
        titles: titles.collect(),
        graph,
    })
}

/// The round limit of a new card of `session`: the loop of the first per-card step of the
/// graph it runs ([`loop_limit`]), 1 with no such loop or no launch snapshot.
pub(crate) fn card_round_limit(session: &Session) -> u32 {
    let snap = session.launch_snapshot.as_ref();
    let graph = snap.and_then(|s| Some((session_run_graph(s).ok()?, &s.flow.turns)));
    graph.map_or(1, |(graph, steps)| loop_limit(&graph, steps))
}

/// The folder a card with no folder of its own is put in, resolved as
/// `validate_card_folder_scope` resolves it (the session's single writable bound folder);
/// `folder` itself when it names one.
fn card_folder(
    session: &Session,
    folder: Option<String>,
    linked: &[LinkedFolder],
) -> Option<String> {
    if folder.is_some() {
        return folder;
    }
    let probe = route_probe_card(&session.id)?;
    let bindings = session.folder_bindings.as_deref().unwrap_or_default();
    let resolved = validate_card_folder_scope(std::slice::from_ref(&probe), bindings, linked);
    resolved.ok()?.remove(&probe.id)
}

/// A folderless card used only to ask the folder rule which folder such a card lands in; a test
/// keeps it parsing, so a new required card field cannot silently turn routes folderless.
fn route_probe_card(session_id: &SessionId) -> Option<SessionCard> {
    let probe = serde_json::json!({"id": "crd_route_probe", "session_id": session_id, "code": "",
        "title": "", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [],
        "author_name": "", "round": 1, "iteration": 1, "max_iterations": 1, "size": "M",
        "commits_count": 0, "passed_qa_first_try": false, "sent_back_count": 0,
        "total_tokens": 0, "updated_at_utc_ms": 0});
    serde_json::from_value(probe).ok()
}

/// The owner routes of each folder a card of the session may be in (no folder, its bound
/// folders and its cards' folders), a missing folder resolved as a card's is; `None` when its
/// cards have no owner routes.
pub(crate) fn owner_routes(
    session: &Session,
    linked: &[LinkedFolder],
) -> Option<Vec<AvailableRoutesResponse>> {
    let routing = card_routing(session)?;
    let bound = session
        .folder_bindings
        .iter()
        .flatten()
        .map(|b| Some(b.folder_id.clone()));
    let folders: BTreeSet<Option<String>> = std::iter::once(None)
        .chain(bound)
        .chain(session.cards.iter().map(|c| c.folder_id.clone()))
        .collect();
    let routes = folders
        .into_iter()
        .map(|folder_id| AvailableRoutesResponse {
            session_id: session.id.clone(),
            routes: available_routes(
                &routing.graph,
                &routing.steps,
                card_folder(session, folder_id.clone(), linked).as_deref(),
            ),
            folder_id,
            owners_checked: Some(true),
        });
    Some(routes.collect())
}

/// Gives each card of `codes` its owner route ([`draft_owner`] over its folder's routes through
/// every checked card step): its `owner_tag` is that route's tag. A card no route of its folder
/// takes is refused (422, the card named with what would give it an owner). Cards of a session
/// with no owner routes pass.
pub(crate) fn route_cards(session: &mut Session, codes: &[&str]) -> Result<(), Spec002ApiError> {
    let Some(routing) = card_routing(session) else {
        return Ok(());
    };
    let mut errors = Vec::new();
    for card in (session.cards.iter_mut()).filter(|c| codes.contains(&c.code.as_str())) {
        let routes = available_routes(&routing.graph, &routing.steps, card.folder_id.as_deref());
        match draft_owner(&card.tags, card.assigned_agent_name.as_deref(), &routes) {
            Some(route) => card.owner_tag.clone_from(&route.tag),
            None => errors.push(field_err(
                format!("cards.{}", card.code),
                "no_owner_route",
                no_owner_message(&routing, card, &routes),
            )),
        }
    }
    if errors.is_empty() {
        return Ok(());
    }
    let detail = (errors.iter().map(|e| e.message.as_str())).collect::<Vec<_>>();
    Err(Spec002ApiError::unprocessable(detail.join("; "), errors))
}

/// Why no agent takes `card` (its folder's `routes` through every checked step), in plain
/// words, with what would give it one ([`owner_hint`]): "No agent takes card C-3 in this
/// folder. Tag it with one of: `web` → Web Dev." With several card steps, a step the card's
/// tags reach no owner at is named, with that step's routes.
fn no_owner_message(routing: &CardRouting, card: &SessionCard, routes: &[RouteTarget]) -> String {
    let (code, named) = (&card.code, card.assigned_agent_name.as_deref());
    let name_fits = named
        .filter(|n| !n.trim().is_empty())
        .is_none_or(|n| routes.iter().any(|r| same_owner(&r.agent_name, n)));
    let folder = card.folder_id.as_deref();
    let blocked = (routing.steps.len() > 1 && (name_fits || routes.is_empty()))
        .then(|| blocking_step(&routing.graph, &routing.steps, &card.tags, folder))
        .flatten();
    let (at, routes, named) = match blocked {
        Some(step) => {
            let title = routing
                .titles
                .get(step)
                .map_or(step.as_str(), String::as_str);
            let step_routes = available_routes(&routing.graph, std::slice::from_ref(step), folder);
            (format!(" of step '{title}'"), step_routes, None)
        }
        None => (String::new(), routes.to_vec(), named),
    };
    match owner_hint(named, &routes) {
        Some(hint) => format!("No agent{at} takes card {code} in this folder. {hint}"),
        None => format!("No agent{at} takes card {code} in this folder, whatever its tags."),
    }
}

/// The owners a card in `folder` may get (`GET /api/sessions/{id}/routes?folder=`), from the
/// flow's router edges; a pure read. `owners_checked` is set when the session's cards have
/// owner routes at all.
async fn get_session_routes(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RoutesQuery>,
) -> Result<Json<AvailableRoutesResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let sid = &session_id;
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| async move {
            let Some(session) = store.db().get_session(sid, None).await? else {
                return Ok(None);
            };
            let folders = load_probed_project_folders(&store, session.project_id.as_ref(), 0);
            let folders = folders
                .await
                .map_err(|e| DaemonError::Internal(e.0.detail))?;
            Ok(Some((session, folders)))
        })
        .await?;
    let WorkspaceSearch::Found((session, folders)) = found else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    let folder_id = card_folder(&session, trim_opt(query.folder), &folders);
    let routing = card_routing(&session);
    let owners_checked = routing.is_some().then_some(true);
    let routes = routing.map_or_else(Vec::new, |r| {
        available_routes(&r.graph, &r.steps, folder_id.as_deref())
    });
    Ok(Json(AvailableRoutesResponse {
        session_id,
        folder_id,
        routes,
        owners_checked,
    }))
}

/// Makes the card wait for the card `prerequisite_code` (nothing changes when it already does).
async fn add_card_dependency(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
    Json(req): Json<AddCardDependencyRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let code = req.prerequisite_code.trim().to_owned();
    Box::pin(edit_card_dependencies(
        &state,
        id,
        card_id,
        CardDependencyEdit::Add(code),
    ))
    .await
}

/// The card no longer waits for the card `depends_on_code`.
async fn remove_card_dependency(
    State(state): State<AppState>,
    AxumPath((id, card_id, code)): AxumPath<(String, String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    Box::pin(edit_card_dependencies(
        &state,
        id,
        card_id,
        CardDependencyEdit::Remove(code),
    ))
    .await
}

/// Saves one changed dependency as an edit of the card ([`change_card`]): the same rule, the
/// new list built from the card as the write reads it, and an unknown code or a cycle refused
/// (422, the cycle named also inside a linked group).
async fn edit_card_dependencies(
    state: &AppState,
    id: String,
    card_id: String,
    change: CardDependencyEdit,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id));
    let (store, session) = find_session_store_for_write(state, &session_id).await?;
    let req = UpdateSessionCardRequest {
        depends_on_codes: None,
        title: None,
        brief: None,
        acceptance_criteria: None,
        column: None,
        group_name: None,
        folder_id: None,
        group_id: None,
        tags: None,
        assigned_agent_name: None,
        size: None,
        keep_unfinished_branch: None,
        later: None,
        preselected: None,
        chat_draft: None,
        dismiss_chat_return: None,
    };
    Box::pin(change_card(
        state,
        &store,
        session,
        &card_id,
        req,
        Some(change),
    ))
    .await
}

#[derive(Debug, Default, Deserialize)]
struct DeleteCardQuery {
    /// The user confirmed that the card's commits not yet in the session may be lost.
    #[serde(default)]
    confirm_delete_commits: bool,
}

/// Deletes the card through the session's driver, with its own worktree and its own branch in
/// every Git folder of the session ([`SessionCommand::DeleteCard`]). The driver's refusals
/// answer 409 with their code: `card_running`, `card_has_commits`,
/// `uncommitted_changes_would_be_lost`, `card_branch_moved`, `worktree_missing_but_registered`.
async fn delete_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    Query(query): Query<DeleteCardQuery>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let card_id = CardId::new(card_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;

    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    }

    // A session without a flow has no driver and its cards no branches: only the board changes.
    if session.launch_snapshot.is_some() {
        let command = SessionCommand::DeleteCard {
            card_id: card_id.clone(),
            confirm_delete_commits: query.confirm_delete_commits,
        };
        let runs = Arc::clone(&state.run_manager);
        let drivers = &state.session_drivers;
        let answers =
            (drivers.ask(Arc::clone(&store), runs, session_id.clone(), vec![command])).await?;
        return match answers.into_iter().next() {
            Some(Answer::CardDeleted(Ok(()))) => {
                let saved = store.db().get_session(&session_id, None).await?;
                let saved = saved.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Session '{session_id}' not found"))
                })?;
                let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
                Ok(Json(with_stopped_by(&store, saved).await?))
            }
            Some(Answer::CardDeleted(Err((code, why)))) => {
                let field = field_err("card_id", code, why.clone());
                Err(Spec002ApiError::conflict(why, vec![field]))
            }
            Some(
                Answer::Delivered(_)
                | Answer::BroughtIn(_)
                | Answer::Tidied(_)
                | Answer::Committed
                | Answer::TakenBack(_)
                | Answer::Requeued(_)
                | Answer::TimingApplied
                | Answer::Settled(_)
                | Answer::CardChanged(_),
            )
            | None => Err(crate::delivery_routes::unexpected()),
        };
    }
    // Only the board changes, on the session as each try reads it.
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = tries.next().await?;
        let read = session.updated_at_utc_ms;
        if !session.cards.iter().any(|card| card.id == card_id) {
            return Err(Spec002ApiError::not_found(format!(
                "Card '{card_id}' not found in session '{session_id}'"
            )));
        }
        // The same rule as the driver's, with nothing held by a run.
        let card = session.cards.iter().find(|card| card.id == card_id);
        if let Some(card) = card
            && let Err(locked) = check_delete(card, &session.cards, None)
        {
            return Err(card_refused(locked_code(&locked), locked.to_string()));
        }
        remove_cards(&mut session, &[&card_id]);
        recompute_status_preserving_explicit_pause(&mut session, false);
        session.updated_at_utc_ms = now_utc_ms();
        if let Some(saved) = write_session(&store, &session, read).await? {
            break saved;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

async fn return_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    body: Option<Json<ReturnCardRequest>>,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id_raw));
    let raw_comment = body.and_then(|Json(b)| b.comment);
    Box::pin(return_card_to_backlog(
        &state,
        &session_id,
        card_id,
        raw_comment,
    ))
    .await
    .map(Json)
}

/// A person returns the card to the Backlog, with an optional comment kept on its move. For a
/// session with a flow its driver does it ([`SessionCommand::ReturnCard`]): the card's running
/// work is cut and the round goes on without it. Without a flow only the board changes, under
/// the same rule. A card the rule refuses (Done, or already on the Backlog) answers 409.
pub(crate) async fn return_card_to_backlog(
    state: &AppState,
    session_id: &SessionId,
    card_id: CardId,
    raw_comment: Option<String>,
) -> Result<Session, Spec002ApiError> {
    let (saved, _) = Box::pin(return_card_to_backlog_inner(
        state,
        session_id,
        card_id,
        raw_comment,
        false,
    ))
    .await?;
    Ok(saved)
}

/// Returns `card_id` on behalf of the chat coordinator (`from_chat = true`): on a driven
/// session, `Driver::return_card` atomically checks whether the card has running work inside the
/// driver's actor loop and stages `pending_chat_return` without cutting runs if so; on a
/// driverless session, checks live work and `InProgress` under `SessionTries`.
pub(crate) async fn return_card_from_chat(
    state: &AppState,
    session_id: &SessionId,
    card_id: CardId,
    raw_comment: Option<String>,
) -> Result<(Session, ReturnCardOutcome), Spec002ApiError> {
    Box::pin(return_card_to_backlog_inner(
        state,
        session_id,
        card_id,
        raw_comment,
        true,
    ))
    .await
}

async fn return_card_to_backlog_inner(
    state: &AppState,
    session_id: &SessionId,
    card_id: CardId,
    raw_comment: Option<String>,
    from_chat: bool,
) -> Result<(Session, ReturnCardOutcome), Spec002ApiError> {
    let (store, session) = find_session_store_for_write(state, session_id).await?;
    let missing = || Spec002ApiError::not_found(format!("Card '{card_id}' not found"));
    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(missing());
    }
    if let Some(ref raw) = raw_comment {
        check_card_text("comment", raw, MAX_CARD_COMMENT_CHARS)?;
    }
    let staged_comment = raw_comment
        .as_deref()
        .map_or_else(String::new, |c| c.trim().to_owned());
    let comment = (!staged_comment.is_empty()).then(|| staged_comment.clone());
    let refused = |why: String| {
        let field = field_err("card_id", "card_not_returned", why.clone());
        Spec002ApiError::conflict(why, vec![field])
    };
    let outcome = if session.launch_snapshot.is_some() {
        let command = SessionCommand::ReturnCard {
            card_id: card_id.clone(),
            comment,
            from_chat: from_chat.then_some(true),
        };
        let runs = Arc::clone(&state.run_manager);
        let drivers = &state.session_drivers;
        let answers =
            (drivers.ask(Arc::clone(&store), runs, session_id.clone(), vec![command])).await?;
        match answers.into_iter().next() {
            Some(Answer::Requeued(Ok(outcome))) => outcome,
            Some(Answer::Requeued(Err((_, why)))) => return Err(refused(why)),
            Some(
                Answer::Delivered(_)
                | Answer::BroughtIn(_)
                | Answer::Tidied(_)
                | Answer::Committed
                | Answer::CardDeleted(_)
                | Answer::TakenBack(_)
                | Answer::TimingApplied
                | Answer::Settled(_)
                | Answer::CardChanged(_),
            )
            | None => return Err(crate::delivery_routes::unexpected()),
        }
    } else {
        let mut live_work = false;
        if from_chat {
            let checkpoints = store.db().list_checkpoints(session_id).await?;
            for (cid, run_id) in running_card_runs(&checkpoints) {
                if cid == card_id
                    && let Ok(Some(sub)) = state.run_manager.subscribe_run(&run_id).await
                    && sub.done_rx.is_some()
                {
                    live_work = true;
                    break;
                }
            }
            if !live_work {
                let refreshed = Box::pin(refreshed_session(
                    &store,
                    &state.run_manager,
                    session.clone(),
                ))
                .await;
                if let Ok(filled) = with_stopped_by(&store, refreshed).await {
                    live_work = filled
                        .active_nodes
                        .as_ref()
                        .is_some_and(|ns| ns.iter().any(|n| n.card_ids.contains(&card_id)));
                }
            }
        }
        // No driver: the same rule, and the card with its `CardMoved` in one write (or staged
        // `pending_chat_return` when `from_chat` meets running work).
        let mut tries = SessionTries::new(&store, session);
        let (outcome, staged_changed) = loop {
            let mut session = tries.next().await?;
            let read = session.updated_at_utc_ms;
            let card = session.cards.iter_mut().find(|c| c.id == card_id);
            let card = card.ok_or_else(missing)?;
            let kind = card.kind.unwrap_or_default();
            if from_chat
                && kind != flow_contracts::CardKind::Integration
                && card.column != BoardColumn::Done
                && (card.column == BoardColumn::InProgress || live_work)
            {
                let prev = card.pending_chat_return.clone();
                let next = Some(staged_comment.clone());
                let now = now_utc_ms();
                card.pending_chat_return.clone_from(&next);
                card.updated_at_utc_ms = now;
                session.updated_at_utc_ms = now;
                if write_session(&store, &session, read).await?.is_some() {
                    break (ReturnCardOutcome::StagedPendingConfirm, prev != next);
                }
                continue;
            }
            let from = card.column;
            let reason = CardMoveReason::Returned;
            let to = check_move(reason, Mover::Person, from).map_err(|r| refused(r.to_string()))?;
            let now = now_utc_ms();
            (
                card.column,
                card.column_entered_at_utc_ms,
                card.updated_at_utc_ms,
            ) = (to, Some(now), now);
            card.pending_chat_return = None;
            recompute_status_preserving_explicit_pause(&mut session, false);
            let event = SessionEvent::CardMoved {
                card_id: card_id.clone(),
                from,
                to,
                by: Actor::User,
                previous_branch_head: None,
                reason: Some(reason),
                comment: comment.clone(),
            };
            let event = NewEvent::session(session_id.clone(), None, event);
            match store
                .db()
                .update_session_logged(&session, read, vec![event])
                .await
            {
                Err(DaemonError::Conflict { .. }) => {}
                written => {
                    written?.ok_or_else(missing)?;
                    break (ReturnCardOutcome::Returned, false);
                }
            }
        };
        if staged_changed {
            let ev = SessionEvent::CardUpdated {
                card_id: card_id.clone(),
                changed_fields: vec!["pending_chat_return".to_owned()],
            };
            let _ = crate::session_driver::commit_session_event(
                &store,
                &state.run_manager,
                session_id,
                None,
                ev,
            )
            .await;
        }
        outcome
    };
    let saved = store.db().get_session(session_id, None).await?;
    let saved = saved.ok_or_else(|| Spec002ApiError::not_found("Session not found"))?;
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    Ok((with_stopped_by(&store, saved).await?, outcome))
}

/// Tries the merge of a card that a failed merge left in Blocked again, through the session's
/// driver ([`SessionCommand::MergeCard`]), and answers the session once the merge was tried:
/// the card is Done, or still Blocked with why on its turn. 409 when the card is not Blocked by
/// a merge, or the session has no flow or has ended; 404 for an unknown card.
async fn retry_card_merge(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id_raw));
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found"
        )));
    }
    if session.launch_snapshot.is_none() {
        let why = "This session has no flow; nothing merges its cards.";
        return Err(card_refused("not_blocked_by_merge", why.to_owned()));
    }
    let command = SessionCommand::MergeCard { card_id };
    ask_card_change(&state, &store, &session_id, command).await?;
    let saved = store.db().get_session(&session_id, None).await?;
    let saved = saved.ok_or_else(|| Spec002ApiError::not_found("Session not found"))?;
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// Puts taken-back cards (one, some, or every one; an empty body means every one) from Done
/// back on the Backlog through the session's driver ([`SessionCommand::RequeueTakenBack`]),
/// each on a fresh branch; a `Completed` session is reopened for a round it has left. Refusals
/// answer 409 with their code naming the card: `session_ended`, `no_round_left`, `not_taken_back`,
/// `session_branch_gone`, `card_running`, `card_has_commits`, `uncommitted_changes`,
/// `session_not_reverted`, `card_branch_moved`, `card_branch_in_use`.
async fn requeue_taken_back_cards(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<flow_contracts::RequeueTakenBackRequest>>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, _) = find_session_store_for_write(&state, &session_id).await?;
    let card_ids = body.and_then(|Json(b)| b.card_ids);
    let command = SessionCommand::RequeueTakenBack { card_ids };
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    let asked = drivers.ask(Arc::clone(&store), runs, session_id.clone(), vec![command]);
    match asked.await?.into_iter().next() {
        Some(Answer::Requeued(Ok(_))) => {
            let saved = store.db().get_session(&session_id, None).await?;
            let saved = saved.ok_or_else(|| {
                Spec002ApiError::not_found(format!("Session '{session_id}' not found"))
            })?;
            Ok(Json(with_stopped_by(&store, saved).await?))
        }
        Some(Answer::Requeued(Err((code, why)))) => {
            Err(crate::delivery_routes::refused("card_ids", code, why))
        }
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::TimingApplied
            | Answer::Settled(_)
            | Answer::CardChanged(_),
        )
        | None => Err(crate::delivery_routes::unexpected()),
    }
}

// ─── STRUCTURED PM CARD SYNC & DEPENDENCY GUARDS ────────────────────────────

async fn resolve_flow_graph_for_lookup(state: &AppState, flow_id: &FlowId) -> Option<FlowGraph> {
    if let Ok(Some(graph)) = state.db.get_flow(flow_id).await {
        return Some(graph);
    }
    if let Ok(templates) = list_flow_template_graphs(&state.data_dir).await {
        return templates.into_iter().find(|t| &t.id == flow_id);
    }
    None
}

async fn turn_declares_cards_contract(
    state: &AppState,
    session: &Session,
    turn: &flow_contracts::SessionTurn,
) -> Result<bool, Spec002ApiError> {
    match turn.output_spec.expected_kind {
        Some(OutputKind::Cards) => return Ok(true),
        Some(
            OutputKind::Text
            | OutputKind::Code
            | OutputKind::Data
            | OutputKind::Verdict
            | OutputKind::Asset,
        ) => return Ok(false),
        Some(OutputKind::Any) | None => {}
    }

    let mut all_agents = preconfigured_agent_profiles();
    all_agents.extend(list_agents_for_scope(state, session.project_id.as_ref()).await?);

    let mut agents_by_id: HashMap<String, &AgentProfile> = HashMap::new();
    let mut agents_by_name_lower: HashMap<String, &AgentProfile> = HashMap::new();
    for agent in &all_agents {
        agents_by_id.insert(agent.id.as_str().to_owned(), agent);
        agents_by_name_lower.insert(agent.name.trim().to_lowercase(), agent);
    }

    for turn_agent in &turn.agents {
        let matched = turn_agent
            .agent_id
            .as_ref()
            .and_then(|id| agents_by_id.get(id.as_str()).copied())
            .or_else(|| {
                agents_by_name_lower
                    .get(&turn_agent.agent_name.trim().to_lowercase())
                    .copied()
            });
        if let Some(profile) = matched
            && matches!(profile.output_contract, OutputContract::Cards { .. })
        {
            return Ok(true);
        }
    }

    if let Some(ref flow_id) = session.flow_id
        && let Some(flow) = resolve_flow_graph_for_lookup(state, flow_id).await
    {
        let turn_agent_ids: HashSet<&str> = turn
            .agents
            .iter()
            .filter_map(|a| a.agent_id.as_ref().map(|id| id.as_str()))
            .collect();
        let turn_agent_names: HashSet<String> = turn
            .agents
            .iter()
            .map(|a| a.agent_name.trim().to_lowercase())
            .collect();

        for node in &flow.nodes {
            let node_agent_id = match &node.kind {
                NodeKind::Agent { agent_id, .. } | NodeKind::Harness { agent_id, .. } => {
                    agent_id.as_ref()
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Code { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => continue,
            };
            let node_agent = node_agent_id.and_then(|id| agents_by_id.get(id.as_str()).copied());
            let node_has_cards = node_agent
                .is_some_and(|p| matches!(p.output_contract, OutputContract::Cards { .. }));
            if !node_has_cards {
                continue;
            }

            let matches_turn_agent = node_agent_id
                .is_some_and(|id| turn_agent_ids.contains(id.as_str()))
                || node_agent
                    .is_some_and(|p| turn_agent_names.contains(&p.name.trim().to_lowercase()));

            if matches_turn_agent {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

/// Puts card drafts on the board the way a card sync does: a draft with the code of a card on
/// the board updates that card unless the run holds it ([`check_edit`] over `run`; a held card
/// is left as it is), any other becomes a new Backlog card; the turn at `turn_idx` gets one
/// Cards output that lists them. A new card without a code of its own gets the next code above
/// `issued` ([`crate::db::WorkspaceDb::card_code_high`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_card_drafts(
    session: &mut Session,
    turn_idx: usize,
    drafts: Vec<flow_contracts::StructuredCardDraft>,
    author_name: &str,
    linked_folders: &[LinkedFolder],
    now: i64,
    issued: u32,
    run: Option<&SessionState>,
) -> Result<(), Spec002ApiError> {
    let session_id = session.id.clone();
    validate_card_drafts_text(&drafts, false)?;
    let author_name = {
        let trimmed = author_name.trim();
        if trimmed.is_empty() {
            "Agent".to_owned()
        } else {
            trimmed.to_owned()
        }
    };

    let round_limit = card_round_limit(session);
    let mut synced_summaries: Vec<String> = Vec::with_capacity(drafts.len());
    let mut synced_codes: Vec<String> = Vec::with_capacity(drafts.len());
    let turn_round = session.turns.get(turn_idx).map_or(1, |t| t.round);

    for draft in drafts {
        let trimmed_title = draft.title.trim().to_owned();
        let cleaned_acceptance = draft
            .acceptance_criteria
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty());
        let cleaned_group = draft
            .group_name
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty());
        let cleaned_assignee = draft
            .assigned_agent_name
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty());
        let cleaned_deps: Vec<String> = draft
            .depends_on_codes
            .into_iter()
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
            .collect();

        let explicit_code = draft
            .code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);

        let cleaned_folder_id = trim_opt(draft.folder_id);
        let cleaned_group_id = trim_opt(draft.group_id);

        if let Some(ref target_code) = explicit_code
            && let Some(existing) = session
                .cards
                .iter_mut()
                .find(|c| c.session_id == session_id && c.code == *target_code)
        {
            if check_edit(existing, run).is_err() {
                continue;
            }
            existing.title = trimmed_title.clone();
            existing.brief = draft.brief;
            existing.acceptance_criteria = cleaned_acceptance;
            existing.tags = draft.tags;
            existing.depends_on_codes = cleaned_deps;
            existing.assigned_agent_name = cleaned_assignee;
            existing.group_name = cleaned_group;
            if cleaned_folder_id.is_some() {
                existing.folder_id = cleaned_folder_id;
            }
            if cleaned_group_id.is_some() {
                existing.group_id = cleaned_group_id;
            }
            if let Some(size) = draft.size {
                existing.size = size;
            }
            // An agent may put an existing card off, never bring back one a person put off.
            if draft.later == Some(true) {
                existing.later = Some(true);
            }
            existing.updated_at_utc_ms = now;
            synced_summaries.push(format!("{target_code}: {trimmed_title}"));
            synced_codes.push(target_code.clone());
            continue;
        }

        // A code whose branch another card has is renamed: a sync never fails on it.
        let code = match explicit_code {
            Some(code) => free_card_code(&session_id, &session.cards, code),
            None => next_card_code(&session_id, &session.cards, issued),
        };
        synced_summaries.push(format!("{code}: {trimmed_title}"));
        synced_codes.push(code.clone());

        session.cards.push(SessionCard {
            owner_tag: None,
            column_entered_at_utc_ms: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: draft.later,
            preselected: None,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            id: CardId::generate(),
            session_id: session_id.clone(),
            code,
            title: trimmed_title,
            brief: draft.brief,
            acceptance_criteria: cleaned_acceptance,
            column: BoardColumn::Backlog,
            group_name: cleaned_group,
            folder_id: cleaned_folder_id,
            group_id: cleaned_group_id,
            tags: draft.tags,
            depends_on_codes: cleaned_deps,
            assigned_agent_name: cleaned_assignee,
            author_name: author_name.clone(),
            round: turn_round,
            iteration: 1,
            max_iterations: round_limit,
            size: draft.size.unwrap_or_default(),
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: now,
            stopped_by: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: None,
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
        });
    }

    validate_and_resolve_cards(
        &mut session.cards,
        session.folder_bindings.as_deref(),
        linked_folders,
    )?;
    route_cards(
        session,
        &synced_codes.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    check_card_dependencies(&session.cards, &[])?;

    let synced_count = synced_summaries.len();
    let label = format!("{synced_count} Kanban cards synchronized");
    let summary = synced_summaries.join("; ");

    if let Some(turn) = session.turns.get_mut(turn_idx) {
        if let Some(existing_output) = turn
            .outputs
            .iter_mut()
            .find(|out| out.kind == OutputKind::Cards)
        {
            existing_output.label = label;
            existing_output.summary = summary;
            existing_output.created_at_utc_ms = now;
        } else {
            turn.outputs.push(TurnOutputRecord {
                id: generate_prefixed_ulid("out"),
                label,
                kind: OutputKind::Cards,
                summary,
                card_code: None,
                branch_or_path: None,
                status_badge: Some("Synced".to_owned()),
                asset_hash: None,
                created_at_utc_ms: now,
            });
        }
    }
    Ok(())
}

pub(crate) enum RequestedCardsError {
    SessionStopped,
    BoardRejected,
}

pub(crate) const fn cards_step_session_eligible(session: &Session) -> Result<(), &'static str> {
    match session.status {
        SessionStatus::Running | SessionStatus::NeedsYou | SessionStatus::BlockedNeedsYou => Ok(()),
        SessionStatus::Paused if session.pause_reason.is_none() => Ok(()),
        SessionStatus::Paused | SessionStatus::Pausing => {
            Err("This session is paused, so no cards run was started.")
        }
        SessionStatus::BetweenRounds => {
            Err("This session waits for its next round, so no cards run was started.")
        }
        SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => Err("This session has ended, so no cards run was started."),
    }
}

fn normalized_card_title(title: &str) -> String {
    let words: Vec<_> = title.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// Puts coordinator-requested card drafts into `Backlog` through [`apply_card_drafts`]: drops
/// empty/secret/invalid drafts, deduplicates by title and code, and aborts if stopped or ended.
pub(crate) async fn add_requested_card_drafts(
    state: &AppState,
    sid: &SessionId,
    step_id: &StepId,
    step_idx: u32,
    drafts: Vec<flow_contracts::StructuredCardDraft>,
    author: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<String>, RequestedCardsError> {
    fn rej<E>(_: E) -> RequestedCardsError {
        RequestedCardsError::BoardRejected
    }
    let (store, session) = find_session_store_for_write(state, sid)
        .await
        .map_err(|_| RequestedCardsError::SessionStopped)?;
    let mut tries = SessionTries::new(&store, session);
    let (saved, turn_id, added, emitted) = loop {
        let mut s = tries.next().await.map_err(rej)?;
        if cancel.is_cancelled() || is_ended(s.status) {
            return Err(RequestedCardsError::SessionStopped);
        }
        let mut titles = HashSet::with_capacity(s.cards.len());
        let mut codes = HashMap::with_capacity(s.cards.len());
        for c in &s.cards {
            titles.insert(normalized_card_title(&c.title));
            codes.insert(c.code.trim().to_lowercase(), c.code.clone());
        }
        let mut deduped = Vec::with_capacity(drafts.len());
        for mut d in drafts.clone() {
            d.title = d.title.trim().to_owned();
            if d.title.is_empty() {
                continue;
            }
            if d.brief.trim().is_empty() {
                d.brief.clone_from(&d.title);
            }
            // The runner masks a key before the cards are read: a draft that holds the mark is
            // already free of it and is kept as it is.
            if validate_card_drafts_text(std::slice::from_ref(&d), true).is_err() {
                continue;
            }
            let nt = normalized_card_title(&d.title);
            if nt.is_empty() || !titles.insert(nt) {
                continue;
            }
            if let Some(code) = d.code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                let lower = code.to_lowercase();
                if codes.contains_key(&lower) {
                    continue;
                }
                codes.insert(lower, code.to_owned());
            }
            deduped.push(d);
        }
        for d in &mut deduped {
            d.depends_on_codes
                .retain_mut(|dep| match codes.get(&dep.trim().to_lowercase()) {
                    Some(c) => {
                        dep.clone_from(c);
                        true
                    }
                    None => false,
                });
        }
        if deduped.is_empty() {
            return Ok(Vec::new());
        }
        let (read, now) = (s.updated_at_utc_ms, now_utc_ms());
        let pid = s.project_id.as_ref();
        let linked = load_probed_project_folders(&store, pid, now)
            .await
            .map_err(rej)?;
        let issued = store.db().card_code_high(sid).await.map_err(rej)?;
        let ts = &s.turns;
        let idx = ts
            .iter()
            .position(|t| t.step_id.as_ref() == Some(step_id))
            .or_else(|| ts.iter().position(|t| t.order_index == step_idx))
            .unwrap_or(usize::MAX);
        let tid = ts
            .get(idx)
            .map(|t| t.id.clone())
            .or_else(|| s.active_turn_id.clone());
        let tid = tid.or_else(|| ts.first().map(|t| t.id.clone()));
        let (before, emitted) = (s.cards.len(), deduped.clone());
        apply_card_drafts(&mut s, idx, deduped, author, &linked, now, issued, None).map_err(rej)?;
        if let Some(new_cards) = s.cards.get_mut(before..) {
            for card in new_cards {
                card.chat_draft = Some(true);
            }
        }
        let added = s.cards.get(before..).unwrap_or_default().to_vec();
        if !(matches!(s.status, SessionStatus::Paused | SessionStatus::Pausing)
            && s.pause_reason.is_some())
        {
            recompute_status_preserving_explicit_pause(&mut s, false);
        }
        s.updated_at_utc_ms = now;
        if let Some(saved) = write_session(&store, &s, read).await.map_err(rej)? {
            break (saved, tid, added, emitted);
        }
    };
    if let Some(turn_id) = turn_id {
        let emit = crate::session_driver::commit_session_event;
        for (c, mut draft) in added.iter().zip(emitted) {
            (draft.code, draft.size) = (Some(c.code.clone()), Some(c.size));
            let ev = SessionEvent::CardCreated {
                card_id: c.id.clone(),
                turn_id: turn_id.clone(),
                code: c.code.clone(),
                draft,
            };
            let _ = emit(&store, &state.run_manager, sid, None, ev).await;
        }
    }
    let _ = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    Ok(added.into_iter().map(|c| c.code).collect())
}

async fn sync_turn_cards(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<SyncTurnCardsRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        let req = req.clone();
        if let Some(saved) = sync_turn_cards_once(&state, &store, session, &turn_id, req).await? {
            break saved;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`sync_turn_cards`]: the drafts are applied to `session` as read; `Ok(None)` when
/// its write met another write.
async fn sync_turn_cards_once(
    state: &AppState,
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
    req: SyncTurnCardsRequest,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(turn_idx) = session.turns.iter().position(|t| t.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    let turn_snapshot = session.turns[turn_idx].clone();
    if !turn_declares_cards_contract(state, &session, &turn_snapshot).await? {
        return Err(Spec002ApiError::unprocessable(
            "Turn does not declare a Cards output contract",
            vec![FieldValidationError {
                field: "turn_id".to_owned(),
                code: "missing_cards_contract".to_owned(),
                message: "Turn does not declare a Cards output contract".to_owned(),
            }],
        ));
    }

    validate_card_drafts_text(&req.cards, true)?;

    let now = now_utc_ms();
    let linked_folders =
        load_probed_project_folders(store, session.project_id.as_ref(), now).await?;
    let issued = store.db().card_code_high(&session_id).await?;
    // No engine state here: a card the run moved on from the Backlog is left as it is.
    apply_card_drafts(
        &mut session,
        turn_idx,
        req.cards,
        &req.author_name,
        &linked_folders,
        now,
        issued,
        None,
    )?;

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    write_session(store, &session, read).await
}

// ─── DECLARATIVE SESSION TEMPLATES ──────────────────────────────────────────

fn validate_safe_session_template_id(template_id: &str) -> Result<&str, String> {
    if !template_id.is_empty()
        && template_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(template_id)
    } else {
        Err(format!(
            "Invalid session template_id '{template_id}'; only ASCII alphanumeric, '_', and '-' are allowed"
        ))
    }
}

fn session_template_path(data_dir: &Path, template_id: &str) -> PathBuf {
    data_dir
        .join(SESSION_TEMPLATES_SUBDIR)
        .join(format!("{template_id}.json"))
}

async fn atomic_write_session_template(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("session-template.json");
    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await?;
    file.write_all(contents.as_bytes()).await?;
    file.sync_all().await?;
    drop(file);

    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    Ok(())
}

pub(crate) fn validate_session_template_config(
    config: &SessionTemplateConfigFile,
) -> Result<(), Vec<FieldValidationError>> {
    let mut errors = Vec::new();
    if config.schema_version != SESSION_TEMPLATE_FILE_SCHEMA_VERSION {
        errors.push(FieldValidationError {
            field: "schema_version".to_owned(),
            code: "unsupported_schema_version".to_owned(),
            message: format!(
                "Unsupported session template schema_version {}; expected \
                 {SESSION_TEMPLATE_FILE_SCHEMA_VERSION}",
                config.schema_version
            ),
        });
    }

    if let Err(msg) = validate_safe_session_template_id(&config.template_id) {
        errors.push(FieldValidationError {
            field: "template_id".to_owned(),
            code: "invalid_template_id".to_owned(),
            message: msg,
        });
    }

    if config.name.trim().is_empty() {
        errors.push(FieldValidationError {
            field: "name".to_owned(),
            code: "required".to_owned(),
            message: "Session template name must not be empty".to_owned(),
        });
    }

    if config.turns.is_empty() {
        errors.push(FieldValidationError {
            field: "turns".to_owned(),
            code: "required".to_owned(),
            message: "Session template must declare at least one turn".to_owned(),
        });
    }

    let mut seen_turn_ids: HashSet<&str> = HashSet::with_capacity(config.turns.len());
    for (idx, turn) in config.turns.iter().enumerate() {
        let trimmed_id = turn.id.trim();
        if trimmed_id.is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.id"),
                code: "required".to_owned(),
                message: "Turn id must not be empty".to_owned(),
            });
        } else if !seen_turn_ids.insert(trimmed_id) {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.id"),
                code: "duplicate_turn_id".to_owned(),
                message: format!("Duplicate turn id '{}' in session template", turn.id),
            });
        }
        if turn.round < 1 {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.round"),
                code: "invalid_round".to_owned(),
                message: format!("Turn '{}' round must be >= 1 (got {})", turn.id, turn.round),
            });
        }
        if turn.title.trim().is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.title"),
                code: "required".to_owned(),
                message: "Turn title must not be empty".to_owned(),
            });
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn compute_session_template_has_cards_contract(
    config: &SessionTemplateConfigFile,
    agents_by_id: &HashMap<String, AgentProfile>,
    flows_by_id: &HashMap<String, FlowGraph>,
) -> bool {
    for turn in &config.turns {
        if turn.output_spec.expected_kind == Some(OutputKind::Cards) {
            return true;
        }
        for agent_id in &turn.agent_ids {
            if let Some(agent) = agents_by_id.get(agent_id.as_str())
                && matches!(agent.output_contract, OutputContract::Cards { .. })
            {
                return true;
            }
        }
    }

    if let Some(ref flow_id) = config.flow_id
        && let Some(flow) = flows_by_id.get(flow_id.as_str())
        && (flow.ui_meta.as_ref().is_some_and(|ui| {
            ui.turns
                .iter()
                .any(|t| t.output_kind == Some(OutputKind::Cards))
        }) || flow.nodes.iter().any(|node| {
            let node_agent_id = match &node.kind {
                NodeKind::Agent { agent_id, .. } | NodeKind::Harness { agent_id, .. } => {
                    agent_id.as_ref()
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Code { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => None,
            };
            node_agent_id
                .and_then(|id| agents_by_id.get(id.as_str()))
                .is_some_and(|agent| matches!(agent.output_contract, OutputContract::Cards { .. }))
        }))
    {
        return true;
    }

    false
}

async fn load_contract_lookup_maps(
    state: &AppState,
) -> Result<(HashMap<String, AgentProfile>, HashMap<String, FlowGraph>), Spec002ApiError> {
    let mut agents_by_id: HashMap<String, AgentProfile> = preconfigured_agent_profiles()
        .into_iter()
        .map(|a| (a.id.as_str().to_owned(), a))
        .collect();
    for agent in state.db.list_agents().await? {
        agents_by_id.insert(agent.id.as_str().to_owned(), agent);
    }

    let mut flows_by_id: HashMap<String, FlowGraph> = HashMap::new();
    if let Ok(templates) = list_flow_template_graphs(&state.data_dir).await {
        for tpl in templates {
            flows_by_id.insert(tpl.id.as_str().to_owned(), tpl);
        }
    }
    if let Ok(summaries) = state.db.list_flows().await {
        for summary in summaries {
            if let Ok(Some(flow)) = state.db.get_flow(&summary.id).await {
                flows_by_id.insert(flow.id.as_str().to_owned(), flow);
            }
        }
    }

    Ok((agents_by_id, flows_by_id))
}

/// The session templates plugins on at app level contribute (their packages are read and
/// hashed off the async workers).
async fn contributed_session_templates(state: &AppState) -> Vec<(String, String)> {
    let data_dir = state.data_dir.clone();
    let kind = crate::plugin_definitions::DefKind::SessionTemplates;
    tokio::task::spawn_blocking(move || crate::plugin_definitions::layer(&data_dir, kind))
        .await
        .unwrap_or_default()
}

async fn list_session_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<SessionTemplateDocument>>, Spec002ApiError> {
    let (agents_by_id, flows_by_id) = load_contract_lookup_maps(&state).await?;
    let mut by_id: HashMap<String, (String, SessionTemplateConfigFile, String)> = HashMap::new();

    for (file_name, config, raw_json) in parse_json_defs(
        load_session_definition_entries(),
        |_name, cfg: SessionTemplateConfigFile| {
            validate_session_template_config(&cfg)
                .map(|()| cfg)
                .map_err(|errs| format!("{errs:?}"))
        },
    ) {
        by_id.insert(
            config.template_id.clone(),
            (
                format!("definitions/sessions/{file_name}"),
                config,
                raw_json,
            ),
        );
    }

    let contributed = contributed_session_templates(&state).await;
    for (label, config, raw_json) in parse_json_defs(contributed, |_name, cfg| {
        validate_session_template_config(&cfg)
            .map(|()| cfg)
            .map_err(|errs: Vec<FieldValidationError>| format!("{errs:?}"))
    }) {
        by_id.insert(config.template_id.clone(), (label, config, raw_json));
    }

    let custom_dir = state.data_dir.join(SESSION_TEMPLATES_SUBDIR);
    for (_path, config, raw_json) in scan_json_defs(
        &custom_dir,
        |cfg: &SessionTemplateConfigFile| cfg.template_id.as_str(),
        |cfg| {
            validate_session_template_config(&cfg)
                .map(|()| cfg)
                .map_err(|errs| format!("{errs:?}"))
        },
    ) {
        let file_path = format!("{SESSION_TEMPLATES_SUBDIR}/{}.json", config.template_id);
        by_id.insert(config.template_id.clone(), (file_path, config, raw_json));
    }

    let mut docs: Vec<SessionTemplateDocument> = by_id
        .into_values()
        .map(|(file_path, config, raw_json)| {
            let has_cards_contract =
                compute_session_template_has_cards_contract(&config, &agents_by_id, &flows_by_id);
            SessionTemplateDocument {
                template_id: config.template_id.clone(),
                source_plugin_id: crate::plugin_definitions::source_plugin_id(&file_path),
                file_path,
                has_cards_contract,
                config,
                raw_json,
            }
        })
        .collect();

    docs.sort_by(|a, b| {
        definition_sort_key(a.config.sort_index, &a.template_id)
            .cmp(&definition_sort_key(b.config.sort_index, &b.template_id))
    });

    Ok(Json(docs))
}

async fn import_session_template(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<SessionTemplateDocument>), Spec002ApiError> {
    ensure_no_secret(&raw_value)?;

    let config: SessionTemplateConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        let message = format!("Invalid SessionTemplateConfigFile schema: {err}");
        Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "config".to_owned(),
                code: "invalid_schema".to_owned(),
                message,
            }],
        )
    })?;

    if let Err(errors) = validate_session_template_config(&config) {
        return Err(Spec002ApiError::unprocessable(
            "Session template validation failed",
            errors,
        ));
    }

    // One definition write at a time: the read, the merge and the write are not interleaved.
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let dest_path = session_template_path(&state.data_dir, &config.template_id);
    let stored = tokio::fs::read_to_string(&dest_path).await.ok();
    let raw_json = definition_file_body(
        &config,
        stored.as_deref(),
        &format!("session template '{}'", config.template_id),
        SESSION_TEMPLATE_FILE_SCHEMA_VERSION,
    )?;
    atomic_write_session_template(&dest_path, &raw_json)
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write session template file: {err}"))
        })?;

    let (agents_by_id, flows_by_id) = load_contract_lookup_maps(&state).await?;
    let has_cards_contract =
        compute_session_template_has_cards_contract(&config, &agents_by_id, &flows_by_id);

    let doc = SessionTemplateDocument {
        template_id: config.template_id.clone(),
        file_path: format!("{SESSION_TEMPLATES_SUBDIR}/{}.json", config.template_id),
        has_cards_contract,
        config,
        raw_json,
        source_plugin_id: None,
    };

    Ok((StatusCode::CREATED, Json(doc)))
}

async fn export_session_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionTemplateConfigFile>, Spec002ApiError> {
    if let Err(msg) = validate_safe_session_template_id(&id) {
        return Err(Spec002ApiError::bad_request(msg));
    }

    let disk_path = session_template_path(&state.data_dir, &id);
    if disk_path.is_file() {
        let raw = tokio::fs::read_to_string(&disk_path).await.map_err(|err| {
            Spec002ApiError::internal(format!("Failed to read session template file: {err}"))
        })?;
        let config: SessionTemplateConfigFile = serde_json::from_str(&raw).map_err(|err| {
            Spec002ApiError::internal(format!("Failed to parse session template file: {err}"))
        })?;
        return Ok(Json(config));
    }

    let contributed = contributed_session_templates(&state).await;
    for (_file_name, raw_json) in load_session_definition_entries()
        .into_iter()
        .chain(contributed)
    {
        if let Ok(config) = serde_json::from_str::<SessionTemplateConfigFile>(&raw_json)
            && config.template_id == id
        {
            return Ok(Json(config));
        }
    }

    Err(Spec002ApiError::not_found(format!(
        "Session template '{id}' not found"
    )))
}

// ─── COPY SESSION DOCS TO PROJECT FOLDER ────────────────────────────────────

fn normalize_safe_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !is_safe_relative_path(trimmed) {
        return None;
    }
    let segments: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let has_internal = segments
        .iter()
        .any(|s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon"));
    (!segments.is_empty() && !has_internal).then(|| segments.join("/"))
}

fn is_single_normal_segment(raw: &str) -> bool {
    let mut comps = Path::new(raw).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    )
}

fn turn_output_doc_rel_path(output: &TurnOutputRecord, turn_order: u32, idx: usize) -> String {
    if let Some(rel) = output
        .branch_or_path
        .as_deref()
        .and_then(normalize_safe_rel_path)
    {
        return rel;
    }
    let trimmed_label = output.label.trim();
    if (trimmed_label.ends_with(".md") || trimmed_label.ends_with(".txt"))
        && let Some(rel) = normalize_safe_rel_path(trimmed_label)
    {
        return rel;
    }
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in trimmed_label.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("turn-{}-{}.md", turn_order.saturating_add(1), idx + 1)
    } else {
        format!("{slug}.md")
    }
}

/// What a session can copy to the project by path: documents, cards and done turns' reports.
pub(crate) async fn collect_session_docs(
    paths: &WorkspacePaths,
    session: &Session,
) -> Result<BTreeMap<String, (flow_contracts::SessionDocumentItem, Vec<u8>)>, Spec002ApiError> {
    use flow_contracts::SessionDocumentKind::{Card, Report, Spec};
    let storage = SessionStorage::of(paths, &session.id).map_err(Spec002ApiError::bad_request)?;
    let held = storage.read_docs().await;
    let held = held.map_err(|why| unprocessable_field("documents", "unreadable", why))?;
    let mut docs = BTreeMap::new();
    let mut add = |relative_path: String, kind, title, bytes| {
        let item = flow_contracts::SessionDocumentItem {
            relative_path: relative_path.clone(),
            kind,
            title,
        };
        docs.entry(relative_path).or_insert((item, bytes));
    };
    for (rel, bytes) in held {
        if let Some(rel) = normalize_safe_rel_path(&rel) {
            let title = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
            add(rel, Spec, title, bytes);
        }
    }
    for card in &session.cards {
        let title = format!("{}: {}", card.code, card.title);
        if let Some(rel) = normalize_safe_rel_path(&format!("cards/{}.md", card.code)) {
            let body = format!("# {title}\n\n{}\n", card.brief.trim_end());
            add(rel, Card, title, body.into_bytes());
        }
    }
    for turn in &session.turns {
        if turn.status != TurnStatus::Done {
            continue;
        }
        for (idx, output) in turn.outputs.iter().enumerate() {
            if !matches!(
                output.kind,
                OutputKind::Text | OutputKind::Any | OutputKind::Data | OutputKind::Verdict
            ) {
                continue;
            }
            let rel_path = turn_output_doc_rel_path(output, turn.order_index, idx);
            let body = if output.summary.trim_start().starts_with('#') {
                format!("{}\n", output.summary.trim_end())
            } else if output.summary.trim().is_empty() {
                format!("# {}\n", output.label.trim())
            } else {
                format!(
                    "# {}\n\n{}\n",
                    output.label.trim(),
                    output.summary.trim_end()
                )
            };
            let title = output.label.trim().to_owned();
            add(rel_path, Report, title, body.into_bytes());
        }
    }

    Ok(docs)
}

async fn copy_session_to_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CopySessionDocsRequest>,
) -> Result<(StatusCode, Json<CopySessionDocsResponse>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let linked_folders = load_probed_project_folders(
        &store,
        session.project_id.as_ref(),
        session.updated_at_utc_ms,
    )
    .await?;

    let target_fid = req.folder_id.trim();
    if target_fid.is_empty() {
        return Err(unprocessable_field(
            "folder_id",
            "required",
            "Target folder_id is required",
        ));
    }
    let Some(folder) = linked_folders.iter().find(|f| f.id == target_fid) else {
        return Err(unprocessable_field(
            "folder_id",
            "folder_not_found",
            format!("Folder '{target_fid}' does not belong to this project"),
        ));
    };
    if folder.link_status == Some(FolderLinkStatus::NotFound) {
        return Err(unprocessable_field(
            "folder_id",
            "folder_not_found",
            format!("Target folder '{}' does not exist on disk", folder.label),
        ));
    }
    if folder.access != FolderAccessMode::ReadWrite
        || folder.link_status == Some(FolderLinkStatus::NotWritable)
    {
        return Err(unprocessable_field(
            "folder_id",
            "folder_not_writable",
            format!(
                "Target folder '{}' is read-only or not writable",
                folder.label
            ),
        ));
    }

    let subdir = match req.target_subdir.as_deref().map(str::trim) {
        None | Some("") => "docs".to_owned(),
        Some(".") => ".".to_owned(),
        Some(raw) => normalize_safe_rel_path(raw).ok_or_else(|| {
            unprocessable_field(
                "target_subdir",
                "invalid_relative_path",
                "target_subdir must be '.' or a safe relative path",
            )
        })?,
    };
    let requested_filter = req
        .relative_paths
        .map(|paths| {
            paths
                .iter()
                .enumerate()
                .map(|(idx, raw)| {
                    normalize_safe_rel_path(raw).ok_or_else(|| {
                        unprocessable_field(
                            format!("relative_paths.{idx}"),
                            "invalid_relative_path",
                            format!("Relative path '{raw}' is unsafe or invalid"),
                        )
                    })
                })
                .collect::<Result<BTreeSet<_>, _>>()
        })
        .transpose()?;

    let docs = collect_session_docs(store.paths(), &session).await?;
    let files: Vec<(String, Vec<u8>)> = (docs.into_iter())
        .filter(|(rel, _)| requested_filter.as_ref().is_none_or(|f| f.contains(rel)))
        .map(|(rel, (_, bytes))| match subdir.as_str() {
            "." => (rel, bytes),
            dir => (format!("{dir}/{rel}"), bytes),
        })
        .collect();
    let storage = SessionStorage::of(store.paths(), &session_id);
    let storage = storage.map_err(Spec002ApiError::bad_request)?;
    let confirmed = req.confirm_overwrite.unwrap_or_default();
    let copy = storage.copy_to_folder(&folder.path, &files, &confirmed);
    let refused = |why| unprocessable_field("folder_id", "copy_refused", why);
    let copied = copy.await.map_err(refused)?;
    let (status, written_paths, existing_paths) = match copied {
        Ok(written) => (StatusCode::OK, written, None),
        Err(existing) => (StatusCode::CONFLICT, Vec::new(), Some(existing)),
    };
    let folder_id = folder.id.clone();
    let response = CopySessionDocsResponse {
        folder_id,
        written_paths,
        existing_paths,
    };
    Ok((status, Json(response)))
}

// ─── SESSION SPEC REVISION ──────────────────────────────────────────────────

async fn apply_spec_revision_version(
    store: &WorkspaceStore,
    session: &Session,
    detail: &ProjectSpecDetail,
    req: &ReviseSessionSpecRequest,
    now: i64,
) -> Result<(u32, bool), Spec002ApiError> {
    let project_id = session.project_id.as_ref().ok_or_else(|| {
        unprocessable_field(
            "project_id",
            "required",
            "Session requires a project workspace",
        )
    })?;
    let current_ver = session.spec_version.unwrap_or(detail.spec.current_version);
    let pinned_obj = detail.versions.iter().find(|v| v.version == current_ver);
    let old_docs = pinned_obj.map(version_docs_or_fallback).unwrap_or_default();

    let (next_ver, rematerialize): (u32, Option<Vec<SpecDocument>>) = if req.documents.is_some()
        || req.markdown_body.is_some()
    {
        let (effective_md, validated_docs) =
            resolve_validated_spec_content(req.documents.as_deref(), req.markdown_body.as_deref())?;
        let norm_old: Vec<_> = old_docs
            .iter()
            .map(|d| SpecDocument {
                path: normalize_spec_doc_path(&d.path),
                content: d.content.clone(),
            })
            .collect();
        let differs = if req.documents.is_none() && old_docs.len() == 1 && validated_docs.len() == 1
        {
            old_docs[0].content != validated_docs[0].content
        } else {
            pinned_obj.is_none() || norm_old != validated_docs
        };
        if differs {
            let next_status = (detail.spec.status == ProjectSpecStatus::Draft)
                .then_some(ProjectSpecStatus::InProgress);
            let updated = store
                .db()
                .update_project_spec(
                    &detail.spec.id,
                    project_id,
                    None,
                    next_status,
                    Some((
                        effective_md,
                        Some(validated_docs.clone()),
                        "user".to_owned(),
                    )),
                    now,
                )
                .await?
                .ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Spec '{}' not found", detail.spec.id))
                })?;
            (updated.spec.current_version, Some(validated_docs))
        } else {
            (current_ver, None)
        }
    } else if let Some(requested_ver) = req.spec_version {
        let target_obj = find_spec_version(detail, requested_ver)?;
        (
            requested_ver,
            (requested_ver != current_ver).then(|| version_docs_or_fallback(target_obj)),
        )
    } else {
        (current_ver, None)
    };

    let rewritten = rematerialize.is_some();
    if let Some(docs_to_write) = rematerialize {
        materialize_session_spec_docs(store.paths(), &session.id, Some(&old_docs), &docs_to_write)
            .await?;
    }
    Ok((next_ver, rewritten))
}

/// Revises the session's specification: the new specification version (and its documents) is
/// written once, then the session part ([`revise_session_once`]) is tried on the session as read
/// and, after a write by a card or a turn change, on the session read again. When the session
/// part does not land (another revision moved the session's specification version meanwhile,
/// 409 `spec_revised_meanwhile`; a run started since the driver was asked, 409
/// `session_running`; the target turn is gone, 422; the tries run out), the stored
/// specification version is left behind with no session pointing to it, as it always was when
/// the session write failed.
async fn revise_session_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ReviseSessionSpecRequest>,
) -> Result<Json<ReviseSessionSpecResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let linked_spec_id = session.spec_id.clone().ok_or_else(|| {
        unprocessable_field(
            "spec_id",
            "unlinked_spec",
            format!("Session '{session_id}' is not linked to a project spec"),
        )
    })?;
    if let Some(ref req_spec_id) = req.spec_id
        && req_spec_id != &linked_spec_id
    {
        return Err(unprocessable_field(
            "spec_id",
            "spec_mismatch",
            format!(
                "Request spec_id '{req_spec_id}' does not match session spec '{linked_spec_id}'"
            ),
        ));
    }
    let project_id = session.project_id.clone().ok_or_else(|| {
        unprocessable_field(
            "project_id",
            "required",
            "Session requires a project workspace",
        )
    })?;
    let detail = load_non_archived_spec(&store, &linked_spec_id, &project_id).await?;

    let trimmed_note = trim_opt(req.note.clone());
    if let Some(ref note_text) = trimmed_note
        && let Err(mut err) = ensure_no_secret(note_text)
    {
        err.field = "note".to_owned();
        return Err(err.into());
    }
    if let Some(ref target_tid) = req.target_turn_id
        && !session.turns.iter().any(|t| &t.id == target_tid)
    {
        return Err(unprocessable_field(
            "target_turn_id",
            "turn_not_found",
            format!("Turn '{target_tid}' does not exist in session '{session_id}'"),
        ));
    }

    // Asked before the new version is written: a refusal leaves no version behind.
    refuse_while_working(&state, &store, &session).await?;
    let now = now_utc_ms();
    let (next_spec_version, rewritten) =
        apply_spec_revision_version(&store, &session, &detail, &req, now).await?;
    let flow_graph = match session.flow_id {
        Some(ref fid) => resolve_flow_graph_for_lookup(&state, fid).await,
        None => None,
    };
    let agents = load_agents_vec_for_scope(&state, Some(&project_id)).await?;
    // Only the session part is tried again: the new specification version is written once.
    let read_spec_version = session.spec_version;
    let mut tries = SessionTries::new(&store, session);
    let mut retry = false;
    let (saved, plan, comment_turn_id) = loop {
        let session = tries.next().await?;
        // Only a write met since the driver was asked (a run may have started) asks it again.
        if std::mem::replace(&mut retry, true) {
            refuse_while_working(&state, &store, &session).await?;
        }
        // Another revision that landed meanwhile is never set back to this one's version.
        if session.spec_version != read_spec_version {
            let now_at = session
                .spec_version
                .map_or_else(String::new, |v| format!(" (now v{v})"));
            let why =
                format!("The specification was revised meanwhile{now_at}; read the session again");
            let field = field_err("spec_version", "spec_revised_meanwhile", why.clone());
            return Err(Spec002ApiError::conflict(why, vec![field]));
        }
        if let Some(ref target_tid) = req.target_turn_id
            && !session.turns.iter().any(|t| &t.id == target_tid)
        {
            return Err(unprocessable_field(
                "target_turn_id",
                "turn_not_found",
                format!("Turn '{target_tid}' does not exist in session '{session_id}'"),
            ));
        }
        let note = trimmed_note.clone();
        let (graph, revision) = (flow_graph.as_ref(), next_spec_version);
        let tried = revise_session_once(&store, session, revision, graph, &agents, &req, note);
        if let Some(done) = tried.await? {
            break done;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    // With the project's sync on, the driver commits the new documents onto the session's own
    // branch; a failure is said on the turn and never refuses the revision.
    if let Some(turn_id) = comment_turn_id.filter(|_| rewritten) {
        let title = format!("Spec v{next_spec_version}");
        let command = SessionCommand::CommitDocuments { turn_id, title };
        let runs = Arc::clone(&state.run_manager);
        let asked = (state.session_drivers).ask(
            Arc::clone(&store),
            runs,
            session_id.clone(),
            vec![command],
        );
        let _ = asked.await;
    }
    wake_driver(&state, &store, &session_id).await;

    Ok(Json(ReviseSessionSpecResponse {
        session: with_stopped_by(&store, saved).await?,
        spec_version: Some(next_spec_version),
        reset_turn_id: plan.reset_turn_id,
        reopened_turn_ids: plan.reopened_turn_ids,
        preserved_card_ids: plan.preserved_card_ids,
        replaced_card_ids: plan.replaceable_card_ids,
    }))
}

/// A spec revision would take cards and turns away from work that goes on: 409
/// `session_running` while the session's driver still has a card or a step running, whatever
/// the status reads (a round waiting at one card's gate may run another). Paused, or waiting
/// only at gates, it is revised; with no driver alive (or no flow to drive) nothing runs.
async fn refuse_while_working(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: &Session,
) -> Result<(), Spec002ApiError> {
    let (drivers, sid) = (&state.session_drivers, &session.id);
    if session.launch_snapshot.is_none() || !drivers.driving(sid) {
        return Ok(());
    }
    let (store, runs) = (Arc::clone(store), Arc::clone(&state.run_manager));
    let command = vec![SessionCommand::CheckWorkSettled];
    match drivers.ask(store, runs, sid.clone(), command).await?.pop() {
        Some(Answer::Settled(Ok(()))) => Ok(()),
        Some(Answer::Settled(Err((code, why)))) => {
            let field = field_err("status", code, why.clone());
            Err(Spec002ApiError::conflict(why, vec![field]))
        }
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::CardChanged(_),
        )
        | None => Err(crate::delivery_routes::unexpected()),
    }
}

/// The session part of one try of [`revise_session_spec`] on `session` as read, at the spec
/// version `next_spec_version` already written: the turns it reopens, its note, the cards it
/// replaces. The saved session, the plan and the turn the note went on; `Ok(None)` when its write
/// met another write.
async fn revise_session_once(
    store: &WorkspaceStore,
    mut session: Session,
    next_spec_version: u32,
    flow_graph: Option<&FlowGraph>,
    agents: &[AgentProfile],
    req: &ReviseSessionSpecRequest,
    trimmed_note: Option<String>,
) -> Result<Option<(Session, flow_engine::SpecRevisionPlan, Option<TurnId>)>, Spec002ApiError> {
    let read = session.updated_at_utc_ms;
    let now = now_utc_ms();
    session.spec_version = Some(next_spec_version);
    let plan = plan_spec_revision(
        &session,
        flow_graph,
        agents,
        req.target_turn_id.as_ref(),
        req.reset_cards.unwrap_or(false),
    );

    let comment_turn_id = plan
        .reset_turn_id
        .clone()
        .or_else(|| session.active_turn_id.clone())
        .or_else(|| session.turns.first().map(|t| t.id.clone()));
    if let Some(ref tid) = comment_turn_id
        && let Some(turn) = session.turns.iter_mut().find(|t| &t.id == tid)
    {
        let act_text = match trimmed_note {
            Some(note_text) => {
                turn.conversation.push(TurnConversationItem {
                    id: generate_prefixed_ulid("cnv"),
                    speaker: "User".to_owned(),
                    role: "brief".to_owned(),
                    text: note_text.clone(),
                    timestamp_utc_ms: now,
                });
                format!("Spec revised to v{next_spec_version}: {note_text}")
            }
            None => format!("Spec revised to v{next_spec_version}"),
        };
        turn.activity.push(make_turn_activity_item(act_text, now));
    }

    let reopen_set: HashSet<&TurnId> = plan.reopened_turn_ids.iter().collect();
    for turn in session
        .turns
        .iter_mut()
        .filter(|t| reopen_set.contains(&t.id))
    {
        apply_turn_status_transition(turn, TurnStatus::Pending, now);
        turn.started_at_utc_ms = None;
        turn.ended_at_utc_ms = None;
        turn.duration_ms = 0;
    }
    if let Some(ref reset_tid) = plan.reset_turn_id {
        session.active_turn_id = Some(reset_tid.clone());
        if let Some(t) = session.turns.iter().find(|t| &t.id == reset_tid) {
            session.current_round = t.round;
        }
    }
    let replaced: Vec<&CardId> = plan.replaceable_card_ids.iter().collect();
    remove_cards(&mut session, &replaced);

    recompute_status_preserving_explicit_pause(&mut session, !plan.reopened_turn_ids.is_empty());
    session.updated_at_utc_ms = now;
    let written = write_session(store, &session, read).await?;
    Ok(written.map(|saved| (saved, plan, comment_turn_id)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_route_probe_card_still_parses() {
        assert!(super::route_probe_card(&flow_contracts::SessionId::from("ses_1")).is_some());
    }

    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A card an agent syncs whose code makes the branch of a card on the board (case ignored)
    /// is renamed with the next free suffix, and one without a code skips a taken branch: the
    /// sync never fails on it.
    #[test]
    fn a_synced_card_whose_branch_is_taken_is_renamed() -> TestResult {
        let mut s = session()?;
        let drafts = serde_json::from_value(json!([
            {"code": "c-1", "title": "Twin", "brief": ""},
            {"code": "c 2", "title": "Typed", "brief": ""},
            {"title": "Coded by the app", "brief": ""},
        ]))?;
        let synced = apply_card_drafts(&mut s, 0, drafts, "Agent", &[], 2, 0, None);
        assert!(
            synced.is_ok(),
            "the sync is never refused on a taken branch"
        );
        let codes: Vec<&str> = s.cards.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, ["C-1", "c-1-2", "c 2", "C-3"]);
        Ok(())
    }

    fn session() -> Result<Session, serde_json::Error> {
        let turn = json!({"id": "trn", "session_id": "ses", "order_index": 0, "round": 1, "title": "Build",
            "requires": "", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
            "human_gate": false, "loop_label": null, "status": "Pending", "started_at_utc_ms": null,
            "ended_at_utc_ms": null, "duration_ms": 0, "tokens": {"input_tokens": 0, "output_tokens": 0},
            "agents": [], "outputs": [], "conversation": [], "activity": []});
        let card = json!({"id": "crd", "session_id": "ses", "code": "C-1", "title": "C", "brief": "",
            "column": "InProgress", "group_name": null, "tags": [], "depends_on_codes": [],
            "assigned_agent_name": null, "author_name": "A", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "branch_name": null, "commits_count": 0,
            "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1});
        serde_json::from_value(
            json!({"id": "ses", "project_name": "P", "title": "S", "brief": "",
            "status": "Paused", "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "AfterEachRoundIntegration", "commit_author_mode": "KeepAgentName",
            "turns": [turn], "cards": [card], "timeline": [], "assets": [],
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1}),
        )
    }

    /// An attempt of the turn (or of its card `crd`): its number, state, whether it has a run,
    /// how it ended and its error.
    fn cp(
        card: bool,
        attempt: u32,
        state: &str,
        run: bool,
        ended_by: Option<&str>,
        error: Option<&str>,
    ) -> Result<SessionCheckpoint, serde_json::Error> {
        serde_json::from_value(json!({"session_id": "ses", "turn_id": "trn",
            "card_id": card.then_some("crd"), "attempt": attempt, "state": state,
            "run_id": run.then_some("run_1"), "output_validation": [], "error": error,
            "ended_by": ended_by, "updated_at_utc_ms": 1}))
    }

    #[test]
    fn fill_stopped_by_marks_only_a_cut_attempt_asked_again() -> TestResult {
        use AttemptEnd::{Drained, Shutdown, StopNow};
        let other = "the agent gave up";
        // (case, card slot, attempt before: number, state, ended_by, error; latest attempt:
        // number, state, has a run; the turn's and the card's mark)
        type Before<'a> = (u32, &'a str, Option<&'a str>, Option<&'a str>);
        type Marks = (Option<AttemptEnd>, Option<AttemptEnd>);
        type Case<'a> = (&'a str, bool, Before<'a>, (u32, &'a str, bool), Marks);
        let cases: [Case<'_>; 9] = [
            (
                "stop now",
                false,
                (1, "failed", Some("stop_now"), None),
                (2, "pending", false),
                (Some(StopNow), None),
            ),
            (
                "legacy run gone",
                false,
                (1, "failed", None, Some(RUN_GONE)),
                (2, "pending", false),
                (Some(Shutdown), None),
            ),
            (
                "legacy orphaned",
                false,
                (1, "failed", None, Some(ORPHANED_RUN_REASON)),
                (2, "pending", false),
                (Some(Shutdown), None),
            ),
            (
                "other failure",
                false,
                (1, "failed", None, Some(other)),
                (2, "pending", false),
                (None, None),
            ),
            (
                "card slot",
                true,
                (1, "failed", Some("drained"), None),
                (2, "pending", false),
                (Some(Drained), Some(Drained)),
            ),
            (
                "not consecutive",
                false,
                (1, "failed", Some("stop_now"), None),
                (3, "pending", false),
                (None, None),
            ),
            (
                "next has a run",
                false,
                (1, "failed", Some("shutdown"), None),
                (2, "pending", true),
                (None, None),
            ),
            (
                "next is running",
                false,
                (1, "failed", Some("shutdown"), None),
                (2, "running", true),
                (None, None),
            ),
            (
                "user pause, no cut",
                false,
                (1, "succeeded", None, None),
                (2, "pending", false),
                (None, None),
            ),
        ];
        for (case, card, (n, state, ended_by, error), (m, latest, run), marks) in cases {
            let mut s = session()?;
            let rows = [
                cp(card, n, state, true, ended_by, error)?,
                cp(card, m, latest, run, None, None)?,
            ];
            fill_stopped_by(&mut s, &rows);
            let got = (
                s.turns.first().and_then(|t| t.stopped_by),
                s.cards.first().and_then(|c| c.stopped_by),
            );
            assert_eq!(got, marks, "{case}");
        }
        Ok(())
    }
}
