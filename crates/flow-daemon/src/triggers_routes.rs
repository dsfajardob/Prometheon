//! Trigger routes (nested under `/api`): a project's triggers, running one now with the
//! caller's idempotency key, a dry run, its last runs, and turning a session into a trigger.
//! Also `flow-daemon trigger-run`, which calls the run route of the daemon over its data folder.

use std::{num::NonZeroU32, path::Path, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    CreateSessionRequest, FieldValidationError, ProjectId, SessionId, TriggerConfig, TriggerId,
    TriggerKind, TriggerOverlapPolicy, TriggerRunOutcome, TriggerRunRecord, TriggerSchedule,
    generate_prefixed_ulid, now_utc_ms,
};
use flow_engine::{
    TriggerFireDecision, TriggerRenderContext, call_idempotency_key, compute_next_fire_times,
    render_trigger_launch, validate_trigger_config,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::Spec002ApiError,
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::ensure_no_secret,
    sessions_routes::find_session_store_for_write,
    triggers_service::{
        decide, delete_trigger, fire, list_runs, list_triggers, save_trigger, utc_offset_minutes,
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

/// A trigger as the editor sends it; the id, project and times are the daemon's.
#[derive(Debug, Deserialize)]
pub struct TriggerDraft {
    pub name: String,
    pub enabled: bool,
    pub kind: TriggerKind,
    pub launch: CreateSessionRequest,
    #[serde(default)]
    pub overlap: TriggerOverlapPolicy,
    pub daily_ceiling: NonZeroU32,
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
    created_at_utc_ms: i64,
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
        overlap: draft.overlap,
        daily_ceiling: draft.daily_ceiling,
        created_at_utc_ms,
        updated_at_utc_ms: now_utc_ms(),
    };
    if config.name.is_empty() {
        return Err(invalid("name", "A trigger needs a name.".to_owned()));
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
    let config = build_config(draft, id, project_id, now_utc_ms())?;
    save_trigger(store.db(), &config).await?;
    Ok((StatusCode::CREATED, Json(config)))
}

async fn update_trigger(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
    Json(draft): Json<TriggerDraft>,
) -> Result<Json<TriggerConfig>, Spec002ApiError> {
    let (store, old) = find_trigger(&state, &id, true).await?;
    let config = build_config(draft, id, old.project_id, old.created_at_utc_ms)?;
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

/// A local call: the caller's key makes a retried call start nothing new; `input` fills
/// `{call}` in the launch.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct RunTriggerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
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

async fn run_trigger(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
    Json(req): Json<RunTriggerRequest>,
) -> Result<Json<TriggerRunRecord>, Spec002ApiError> {
    if state.emergency_stop.triggers_suspended() {
        let held = "Triggers are held back since the emergency stop; turn them on again first.";
        return Err(Spec002ApiError::conflict(held, Vec::new()));
    }
    let (store, config) = find_trigger(&state, &id, true).await?;
    if !config.enabled {
        return Err(Spec002ApiError::conflict("The trigger is off.", Vec::new()));
    }
    let now = now_utc_ms();
    let (key, ctx) = call_context(&state, &req, now).await?;
    if let Some(record) = fire(&state, &store, &config, key.clone(), &ctx, now).await? {
        return Ok(Json(record));
    }
    // A repeated key already fired: the answer is that firing.
    let runs = list_runs(store.db(), &id, i64::MAX).await?;
    let earlier = runs.into_iter().find(|r| r.idempotency_key == key);
    earlier
        .map(Json)
        .ok_or_else(|| Spec002ApiError::conflict("The trigger did not fire.", Vec::new()))
}

/// What a firing now would do, without recording or starting anything.
#[derive(Debug, Serialize, Deserialize)]
pub struct TriggerDryRun {
    pub next_fire_utc_ms: Vec<i64>,
    pub launch: CreateSessionRequest,
    pub outcome: Option<TriggerRunOutcome>,
    pub detail: Option<String>,
}

async fn dry_run_trigger(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
    Json(req): Json<RunTriggerRequest>,
) -> Result<Json<TriggerDryRun>, Spec002ApiError> {
    let (store, config) = find_trigger(&state, &id, false).await?;
    let now = now_utc_ms();
    let (key, ctx) = call_context(&state, &req, now).await?;
    let launch = render_trigger_launch(&config.launch, &ctx);
    let next_fire_utc_ms = match &config.kind {
        TriggerKind::Schedule { schedule } => {
            next_fires(schedule, &config, now, ctx.utc_offset_minutes)?
        }
        TriggerKind::FileWatch { .. } | TriggerKind::LocalCall => Vec::new(),
    };
    let (outcome, detail) = match decide(&state, &store, &config, &key, &launch, now).await? {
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

fn next_fires(
    schedule: &TriggerSchedule,
    config: &TriggerConfig,
    now: i64,
    offset: i32,
) -> Result<Vec<i64>, Spec002ApiError> {
    compute_next_fire_times(schedule, config.updated_at_utc_ms, now, offset)
        .map_err(|err| invalid("kind", err.to_string()))
}

#[derive(Debug, Deserialize)]
struct RunsQuery {
    limit: Option<u32>,
}

async fn trigger_runs(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<TriggerId>,
    Query(query): Query<RunsQuery>,
) -> Result<Json<Vec<TriggerRunRecord>>, Spec002ApiError> {
    let (store, _) = find_trigger(&state, &id, false).await?;
    let limit = query.limit.unwrap_or(30).clamp(1, 200);
    Ok(Json(list_runs(store.db(), &id, i64::from(limit)).await?))
}

/// Turns a session started from a flow into a trigger that starts the same launch; it is
/// saved off, for the person to check and turn on.
#[derive(Debug, Deserialize)]
pub struct SessionToTriggerRequest {
    #[serde(default)]
    pub name: Option<String>,
    pub kind: TriggerKind,
    pub daily_ceiling: NonZeroU32,
    #[serde(default)]
    pub overlap: TriggerOverlapPolicy,
}

async fn session_to_trigger(
    State(state): State<AppState>,
    AxumPath(sid): AxumPath<SessionId>,
    Json(req): Json<SessionToTriggerRequest>,
) -> Result<(StatusCode, Json<TriggerConfig>), Spec002ApiError> {
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let (Some(project_id), Some(snap)) = (session.project_id.clone(), &session.launch_snapshot)
    else {
        let only = "Only a session started from a flow can become a trigger.";
        return Err(invalid("session_id", only.to_owned()));
    };
    let launch = CreateSessionRequest {
        project_id: Some(project_id.clone()),
        flow_id: session.flow_id.clone(),
        title: session.title.clone(),
        brief: session.brief.clone(),
        yolo_enabled: session.yolo_enabled,
        delivery_policy: Some(session.delivery_policy),
        commit_author_mode: Some(session.commit_author_mode),
        disabled_node_ids: snap.chosen_disabled_node_ids.clone(),
        yolo: snap.yolo.clone(),
        max_rounds: snap.max_rounds,
        cards_by: snap.cards_by,
        input_is_spec: snap.input_is_spec,
        selected_folder_ids: snap.selected_folder_ids.clone(),
        named_inputs: snap.named_inputs.clone(),
        node_overrides: snap.node_overrides.clone(),
        ..CreateSessionRequest::default()
    };
    let draft = TriggerDraft {
        name: req.name.unwrap_or_else(|| session.title.clone()),
        enabled: false,
        kind: req.kind,
        launch,
        overlap: req.overlap,
        daily_ceiling: req.daily_ceiling,
    };
    let id = TriggerId::new(generate_prefixed_ulid("trg"));
    let config = build_config(draft, id, project_id, now_utc_ms())?;
    save_trigger(store.db(), &config).await?;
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
