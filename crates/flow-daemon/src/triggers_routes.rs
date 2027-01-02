//! Trigger routes (nested under `/api`): a project's triggers, running one now with the
//! caller's idempotency key (from this computer only), a dry run, its last runs, and turning a
//! session into a trigger.
//! Also `flow-daemon trigger-run`, which calls the run route of the daemon over its data folder.

use std::{net::SocketAddr, path::Path, sync::Arc};

use axum::{
    Json, Router,
    extract::{ConnectInfo, Path as AxumPath, Query, State, rejection::ExtensionRejection},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    CreateSessionRequest, CreateSessionTurnInput, FieldValidationError, ProjectId,
    RunTriggerRequest, Session, SessionAttachment, SessionFolderBinding, SessionId,
    SessionToTriggerRequest, TriggerConfig, TriggerDraft, TriggerDryRun, TriggerId, TriggerKind,
    TriggerRunRecord, generate_prefixed_ulid,
};
use flow_engine::{
    TriggerFireDecision, TriggerRenderContext, call_idempotency_key, render_trigger_launch,
    validate_trigger_config,
};
use serde::Deserialize;

use crate::{
    error::Spec002ApiError,
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::ensure_no_secret,
    sessions_routes::find_session_store_for_write,
    triggers_service::{
        Offsets, decide, delete_trigger, fire, list_runs, list_triggers, next_slots, save_trigger,
        utc_offset_minutes,
    },
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

pub fn triggers_router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{id}/triggers",
            get(list_project_triggers).post(create_trigger),
        )
        .route(
            "/triggers/{id}",
            axum::routing::put(update_trigger).delete(remove_trigger),
        )
        .route("/triggers/{id}/run", post(run_trigger))
        .route("/triggers/{id}/dry-run", post(dry_run_trigger))
        .route("/triggers/{id}/runs", get(trigger_runs))
        .route("/sessions/{id}/to-trigger", post(session_to_trigger))
}

fn invalid(field: &str, message: String) -> Spec002ApiError {
    let field = FieldValidationError {
        field: field.to_owned(),
        code: "invalid_trigger".to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::unprocessable(message, vec![field])
}

fn build_config(
    draft: TriggerDraft,
    id: TriggerId,
    project_id: ProjectId,
    (created_at_utc_ms, now): (i64, i64),
) -> Result<TriggerConfig, Spec002ApiError> {
    let mut launch = draft.launch;
    launch.project_id = Some(project_id.clone());
    let config = TriggerConfig {
        id,
        project_id,
        name: draft.name.trim().to_owned(),
        enabled: draft.enabled,
        kind: draft.kind,
        launch,
        overlap: draft.overlap.unwrap_or_default(),
        daily_ceiling: draft.daily_ceiling,
        created_at_utc_ms,
        updated_at_utc_ms: now,
    };
    if config.name.is_empty() {
        return Err(invalid("name", "A trigger needs a name.".to_owned()));
    }
    // Each firing would make the branch again: a trigger's sessions target branches that exist.
    if (config.launch.folder_new_branches.as_ref()).is_some_and(|asked| !asked.is_empty()) {
        let message = "A trigger cannot make a new branch each time it starts a session. Make the \
                       branch first, then choose it as the folder's target.";
        return Err(invalid("launch.folder_new_branches", message.to_owned()));
    }
    validate_trigger_config(&config).map_err(|err| invalid("kind", err.to_string()))?;
    ensure_no_secret(&config)?;
    Ok(config)
}

async fn project_store(
    state: &AppState,
    project_id: &ProjectId,
) -> Result<Arc<WorkspaceStore>, Spec002ApiError> {
    let entry = (state.db.get_workspace(project_id).await?)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{project_id}' not found")))?;
    open_project_store_for_write(state, &entry.root_path).await
}

/// The store holding a trigger (writable when asked) and the trigger.
async fn find_trigger(
    state: &AppState,
    id: &TriggerId,
    for_write: bool,
) -> Result<(Arc<WorkspaceStore>, TriggerConfig), Spec002ApiError> {
    let found = (state.workspaces)
        .search(&state.db, for_write, |entry, store| async move {
            let configs = list_triggers(store.db()).await?;
            Ok(configs
                .into_iter()
                .find(|c| &c.id == id)
                .map(|c| (entry, store, c)))
        })
        .await?
        .into_write_result(format!("Trigger '{id}' not found"))?;
    let (entry, store, config) = found;
    if for_write {
        Ok((
            open_project_store_for_write(state, &entry.root_path).await?,
            config,
        ))
    } else {
        Ok((store, config))
    }
}

async fn list_project_triggers(
    State(state): State<AppState>,
    AxumPath(project_id): AxumPath<ProjectId>,
) -> Result<Json<Vec<TriggerConfig>>, Spec002ApiError> {
    let entry = (state.db.get_workspace(&project_id).await?)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{project_id}' not found")))?;
    let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
        return Ok(Json(Vec::new()));
    };
    let configs = list_triggers(store.db()).await?;
    Ok(Json(
        configs
            .into_iter()
            .filter(|c| c.project_id == project_id)
            .collect(),
    ))
}

async fn create_trigger(
    State(state): State<AppState>,
    AxumPath(project_id): AxumPath<ProjectId>,
    Json(draft): Json<TriggerDraft>,
) -> Result<(StatusCode, Json<TriggerConfig>), Spec002ApiError> {
    let store = project_store(&state, &project_id).await?;
    let id = TriggerId::new(generate_prefixed_ulid("trg"));
    let now = state.triggers.now_utc_ms();
    let config = build_config(draft, id, project_id, (now, now))?;
    save_trigger(store.db(), &config).await?;
    state.triggers.forget(&config.id);
    Ok((StatusCode::CREATED, Json(config)))
}

async fn update_trigger(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
    Json(draft): Json<TriggerDraft>,
) -> Result<Json<TriggerConfig>, Spec002ApiError> {
    let (store, old) = find_trigger(&state, &id, true).await?;
    let now = state.triggers.now_utc_ms();
    let config = build_config(draft, id, old.project_id, (old.created_at_utc_ms, now))?;
    save_trigger(store.db(), &config).await?;
    state.triggers.forget(&config.id);
    Ok(Json(config))
}

async fn remove_trigger(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
) -> Result<StatusCode, Spec002ApiError> {
    let (store, _) = find_trigger(&state, &id, true).await?;
    delete_trigger(store.db(), &id).await?;
    state.triggers.forget(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn call_context<'a>(
    state: &AppState,
    req: &'a RunTriggerRequest,
    now: i64,
) -> Result<(String, TriggerRenderContext<'a>), Spec002ApiError> {
    let key = call_idempotency_key(req.idempotency_key.as_deref(), now)
        .map_err(|err| invalid("idempotency_key", err.to_string()))?;
    let ctx = TriggerRenderContext {
        now_utc_ms: now,
        utc_offset_minutes: utc_offset_minutes(state, now).await,
        call: req.input.as_deref(),
        ..TriggerRenderContext::default()
    };
    Ok((key, ctx))
}

/// The address the request came from, as the server saw it; none when it was not served over
/// a socket (a router called directly), which counts as not this computer.
type Peer = Result<ConnectInfo<SocketAddr>, ExtensionRejection>;

/// Running a trigger is for programs on this computer only: any other peer gets 403.
fn only_this_computer(peer: &Peer) -> Result<(), Spec002ApiError> {
    if peer
        .as_ref()
        .is_ok_and(|ConnectInfo(addr)| addr.ip().is_loopback())
    {
        return Ok(());
    }
    let only = "A trigger is run only from this computer.";
    Err(Spec002ApiError::new(
        StatusCode::FORBIDDEN,
        only,
        Vec::new(),
    ))
}

async fn run_trigger(
    State(state): State<AppState>,
    peer: Peer,
    AxumPath(id): AxumPath<TriggerId>,
    Json(req): Json<RunTriggerRequest>,
) -> Result<Json<TriggerRunRecord>, Spec002ApiError> {
    only_this_computer(&peer)?;
    // A start the person asks for is refused (409) before any firing or key is written; a
    // scheduled firing is recorded as failed instead, when its session cannot start.
    crate::disclaimer::require_accepted(&state).await?;
    if state.emergency_stop.triggers_suspended() {
        let held = "Triggers are held back since the emergency stop; turn them on again first.";
        return Err(Spec002ApiError::conflict(held, Vec::new()));
    }
    let (store, config) = find_trigger(&state, &id, true).await?;
    if !config.enabled {
        return Err(Spec002ApiError::conflict("The trigger is off.", Vec::new()));
    }
    let now = state.triggers.now_utc_ms();
    let (key, ctx) = call_context(&state, &req, now).await?;
    if let Some(record) = Box::pin(fire(&state, &store, &config, key.clone(), &ctx, now)).await? {
        return Ok(Json(record));
    }
    // A repeated key already fired: the answer is that firing.
    let runs = list_runs(store.db(), &id, i64::MAX).await?;
    let earlier = runs.into_iter().find(|r| r.idempotency_key == key);
    earlier
        .map(Json)
        .ok_or_else(|| Spec002ApiError::conflict("The trigger did not fire.", Vec::new()))
}

async fn dry_run_trigger(
    State(state): State<AppState>,
    peer: Peer,
    AxumPath(id): AxumPath<TriggerId>,
    Json(req): Json<RunTriggerRequest>,
) -> Result<Json<TriggerDryRun>, Spec002ApiError> {
    only_this_computer(&peer)?;
    let (store, config) = find_trigger(&state, &id, false).await?;
    let now = state.triggers.now_utc_ms();
    let (key, ctx) = call_context(&state, &req, now).await?;
    let launch = render_trigger_launch(&config.launch, &ctx);
    let next_fire_utc_ms = match &config.kind {
        TriggerKind::Schedule { schedule } => {
            let offsets = &mut Offsets::new(state.triggers.clock());
            next_slots(offsets, schedule, config.updated_at_utc_ms, now)
                .await
                .map_err(|err| invalid("kind", err.to_string()))?
        }
        TriggerKind::FileWatch { .. } | TriggerKind::LocalCall => Vec::new(),
    };
    let (outcome, detail) = match decide(
        &state,
        &store,
        &config,
        (&key, false),
        &launch,
        (now, ctx.utc_offset_minutes),
    )
    .await?
    {
        TriggerFireDecision::Record { outcome, detail } => (Some(outcome), detail),
        TriggerFireDecision::Disabled => (None, Some("The trigger is off.".to_owned())),
        TriggerFireDecision::AlreadyFired => (None, Some("This key already fired.".to_owned())),
    };
    Ok(Json(TriggerDryRun {
        next_fire_utc_ms,
        launch,
        outcome,
        detail,
    }))
}

#[derive(Debug, Deserialize)]
struct RunsQuery {
    limit: Option<u32>,
    /// How many of the newest runs to pass over: the count of runs the pages before showed.
    cursor: Option<u32>,
}

async fn trigger_runs(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
    Query(query): Query<RunsQuery>,
) -> Result<Json<Vec<TriggerRunRecord>>, Spec002ApiError> {
    let (store, _) = find_trigger(&state, &id, false).await?;
    // At most 50 to a page (SEARCH-03); the answer stays a bare array.
    let limit = query
        .limit
        .unwrap_or(30)
        .clamp(1, flow_contracts::PAGE_LIMIT_MAX);
    let skip = query.cursor.unwrap_or(0);
    let read = list_runs(store.db(), &id, i64::from(skip) + i64::from(limit)).await?;
    Ok(Json(
        read.into_iter()
            .skip(usize::try_from(skip).unwrap_or(usize::MAX))
            .collect(),
    ))
}

/// The launch a trigger made from `session` starts: its flow (or its hand-written turns), brief
/// and choices. What belonged to that one session stays behind: its own branches (each firing
/// gets new ones) and the files stored for it (an attachment the launch cannot read again).
fn launch_of(
    session: &Session,
    project_id: ProjectId,
) -> Result<CreateSessionRequest, Spec002ApiError> {
    let snap = session.launch_snapshot.as_ref();
    let turns: Vec<CreateSessionTurnInput> = if session.flow_id.is_some() {
        Vec::new()
    } else {
        (session.turns.iter())
            .map(|t| CreateSessionTurnInput {
                title: t.title.clone(),
                round: t.round,
                requires: t.requires.clone(),
                output_spec: t.output_spec.clone(),
                human_gate: t.human_gate,
                loop_label: t.loop_label.clone(),
                agent_names: t.agents.iter().map(|a| a.agent_name.clone()).collect(),
            })
            .collect()
    };
    if session.flow_id.is_none() && turns.is_empty() {
        let only = "Only a session started from a flow or with its own turns can become a trigger.";
        return Err(invalid("session_id", only.to_owned()));
    }
    let folder_bindings = session.folder_bindings.as_ref().map(|list| {
        (list.iter())
            .map(|b| SessionFolderBinding {
                session_branch: None,
                ..b.clone()
            })
            .collect()
    });
    let attachments: Option<Vec<SessionAttachment>> = snap
        .and_then(|s| s.attachments.as_ref())
        .map(|list| {
            list.iter()
                .filter(|a| !is_stored_file(a))
                .cloned()
                .collect()
        })
        .filter(|list: &Vec<SessionAttachment>| !list.is_empty());
    Ok(CreateSessionRequest {
        project_id: Some(project_id),
        flow_id: session.flow_id.clone(),
        project_name: Some(session.project_name.clone()),
        title: session.title.clone(),
        brief: session.brief.clone(),
        yolo_enabled: session.yolo_enabled,
        turns,
        delivery_policy: Some(session.delivery_policy),
        commit_author_mode: Some(session.commit_author_mode),
        spec_id: session.spec_id.clone(),
        skip_spec_turn: session.skip_spec_turn,
        skip_optional_steps: session.skip_optional_steps,
        folder_bindings,
        yolo: session
            .yolo
            .clone()
            .or_else(|| snap.and_then(|s| s.yolo.clone())),
        disabled_node_ids: snap.and_then(|s| s.chosen_disabled_node_ids.clone()),
        max_rounds: snap.and_then(|s| s.max_rounds),
        repeat: snap.and_then(|s| s.repeat.clone()),
        cards_by: snap.and_then(|s| s.cards_by),
        input_is_spec: snap.and_then(|s| s.input_is_spec),
        selected_folder_ids: snap.and_then(|s| s.selected_folder_ids.clone()),
        named_inputs: snap.and_then(|s| s.named_inputs.clone()),
        node_overrides: snap.and_then(|s| s.node_overrides.clone()),
        attachments,
        appetite: session.appetite,
        ..CreateSessionRequest::default()
    })
}

/// A file a launch stored in the workspace: the snapshot names it by its asset address, which a
/// new launch cannot read as content.
fn is_stored_file(file: &SessionAttachment) -> bool {
    file.hash.is_some() || file.path.starts_with("/api/assets/")
}

async fn session_to_trigger(
    State(state): State<AppState>,
    AxumPath(sid): AxumPath<SessionId>,
    Json(req): Json<SessionToTriggerRequest>,
) -> Result<(StatusCode, Json<TriggerConfig>), Spec002ApiError> {
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let Some(project_id) = session.project_id.clone() else {
        let only = "Only a session of a project can become a trigger.";
        return Err(invalid("session_id", only.to_owned()));
    };
    let draft = TriggerDraft {
        name: req.name.unwrap_or_else(|| session.title.clone()),
        enabled: false,
        kind: req.kind,
        launch: launch_of(&session, project_id.clone())?,
        overlap: req.overlap,
        daily_ceiling: req.daily_ceiling,
    };
    let id = TriggerId::new(generate_prefixed_ulid("trg"));
    let now = state.triggers.now_utc_ms();
    let config = build_config(draft, id, project_id, (now, now))?;
    save_trigger(store.db(), &config).await?;
    state.triggers.forget(&config.id);
    Ok((StatusCode::CREATED, Json(config)))
}

/// `flow-daemon trigger-run <id>`: fires the trigger through the daemon running over
/// `data_dir` and answers with the run record it printed.
///
/// # Errors
/// The id is not a plain id, or no daemon answers or it refused the call.
pub async fn request_trigger_run(
    data_dir: &Path,
    id: &str,
    req: &RunTriggerRequest,
) -> Result<String, String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if id.is_empty() || !id.chars().all(plain) {
        return Err(format!("'{id}' is not a trigger id"));
    }
    let body = serde_json::to_string(req).map_err(|err| err.to_string())?;
    let path = format!("/api/triggers/{id}/run");
    crate::emergency_stop::request_daemon(data_dir, &path, &body).await
}
