//! The Prompt Lab's routes, served only behind the module gate (`/api/modules/prompt_lab/…`,
//! `?project_id=`): experiments with their cases and variants, the preflight, start, cancel,
//! progress over a WebSocket, the user's marks and judge requests. An experiment starts only here,
//! from a user's confirmed preflight hash and within its limits (D-088); nothing else starts one.
//! GETs read the lab file read-only and start nothing.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use async_trait::async_trait;
use axum::{
    Extension, Json, Router,
    extract::{
        Path as AxumPath, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::Response,
    routing::{delete, get, post, put},
};
use flow_contracts::{
    AgentId, AgentProfile, Blake3Hash, ComposedPromptBundle, ContractResult, EmergencyStopCounts,
    FieldValidationError, JudgeVerdict, LabCase, LabCaseId, LabCaseInput, LabCell, LabExperiment,
    LabExperimentId, LabMark, LabPreflight, LabRunEvent, LabScoring, LabVariantId, NodeKind,
    PromptTarget, PromptVariant, TokenUsage,
    traits::{EmergencyStopHook, HostModuleScope},
};
use flow_engine::{
    HarnessCatalogView, LabPreflightInput, LabRefusal, compute_lab_preflight, merge_harness_catalog,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::{runner, store::LabStore};
use crate::{
    catalog_routes::read_catalog,
    definition_history::{agent_history_dir_for, current_revision, flow_history_dir},
    error::Spec002ApiError,
    projects_routes::find_agent_location,
    routes::AppState,
    secret_scan::ensure_no_secret,
    trial_runs::field_err,
    workspace_stores::{WorkspaceLookup, WorkspaceSearch, WorkspaceUnavailable},
};

type ApiResult<T> = Result<T, Spec002ApiError>;
type LabKey = (PathBuf, LabExperimentId);

/// How many of the target's latest successful invocations the estimate rests on.
const PAST_RUNS: i64 = 20;

/// One started experiment: its cancel, every event so far and the live feed of the next.
struct Live {
    cancel: CancellationToken,
    log: Mutex<Vec<LabRunEvent>>,
    feed: broadcast::Sender<LabRunEvent>,
    done: AtomicBool,
}

/// The experiments this daemon started (one router, so one set, per daemon).
#[derive(Default)]
pub(super) struct Labs {
    started: Mutex<HashMap<LabKey, Arc<Live>>>,
    /// Held by every change to a stored experiment, so no edit loses another.
    edits: tokio::sync::Mutex<()>,
    stop_hooked: AtomicBool,
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Labs {
    fn live(&self, key: &LabKey) -> Option<Arc<Live>> {
        guard(&self.started).get(key).cloned()
    }

    fn running(&self, key: &LabKey) -> bool {
        self.live(key)
            .is_some_and(|l| !l.done.load(Ordering::SeqCst))
    }
}

/// Emergency Stop ends every running lab, also one paused on a hold or between two steps,
/// where there is no live run for the run hook to cut.
struct LabsStopHook(Arc<Labs>);

#[async_trait]
impl EmergencyStopHook for LabsStopHook {
    fn name(&self) -> &'static str {
        "prompt_lab"
    }

    async fn stop_within(&self, _deadline: Instant) -> ContractResult<EmergencyStopCounts> {
        guard(&self.0.started)
            .values()
            .for_each(|l| l.cancel.cancel());
        Ok(EmergencyStopCounts::default())
    }
}

pub(super) fn router() -> Router<AppState> {
    let exp = "/experiments/{id}";
    Router::new()
        .route("/experiments", post(create))
        .route(exp, get(get_experiment))
        .route(&format!("{exp}/cases"), post(put_case))
        .route(&format!("{exp}/cases/{{case_id}}"), delete(delete_case))
        .route(&format!("{exp}/variants"), post(put_variant))
        .route(
            &format!("{exp}/variants/{{variant_id}}"),
            delete(delete_variant),
        )
        .route(&format!("{exp}/preflight"), post(preflight))
        .route(&format!("{exp}/start"), post(start))
        .route(&format!("{exp}/cancel"), post(cancel))
        .route(&format!("{exp}/ws"), get(progress))
        .route(&format!("{exp}/marks"), put(put_mark))
        .route(&format!("{exp}/judge"), post(judge))
        .layer(Extension(Arc::new(Labs::default())))
}

fn root(scope: &HostModuleScope) -> ApiResult<&Path> {
    let app_wide = || Spec002ApiError::not_found("Experiments live in a project");
    scope.workspace_root.as_deref().ok_or_else(app_wide)
}

fn lab_store(scope: &HostModuleScope) -> ApiResult<LabStore> {
    let unsafe_id = || Spec002ApiError::internal("The plugin id is not a safe folder name");
    LabStore::of(root(scope)?, &scope.plugin_id).ok_or_else(unsafe_id)
}

async fn load(store: &LabStore, id: &LabExperimentId) -> ApiResult<LabExperiment> {
    let missing = || Spec002ApiError::not_found(format!("Experiment '{id}' not found"));
    store.experiment(id).await?.ok_or_else(missing)
}

async fn create(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    Json(exp): Json<LabExperiment>,
) -> ApiResult<(StatusCode, Json<LabExperiment>)> {
    if !matches!(exp.scoring, LabScoring::ChecksOnly) {
        let msg = "A judge is asked for with its own request, after the preflight states its runs";
        return Err(field_err("scoring", "judge_by_request", msg));
    }
    ensure_no_secret(&exp)?;
    let store = lab_store(&scope)?;
    let _edit = labs.edits.lock().await;
    if store.experiment(&exp.experiment_id).await?.is_some() {
        let msg = format!("Experiment '{}' already exists", exp.experiment_id);
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    }
    store.save_experiment(&exp).await?;
    Ok((StatusCode::CREATED, Json(exp)))
}

/// Changes a stored experiment under the edit lock.
async fn edit(
    scope: &HostModuleScope,
    labs: &Labs,
    id: &LabExperimentId,
    change: impl FnOnce(&mut LabExperiment),
) -> ApiResult<Json<LabExperiment>> {
    let store = lab_store(scope)?;
    let _edit = labs.edits.lock().await;
    let mut exp = load(&store, id).await?;
    change(&mut exp);
    store.save_experiment(&exp).await?;
    Ok(Json(exp))
}

async fn put_case(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(case): Json<LabCase>,
) -> ApiResult<Json<LabExperiment>> {
    ensure_no_secret(&case)?;
    edit(&scope, &labs, &id, |exp| {
        match exp.cases.iter_mut().find(|c| c.case_id == case.case_id) {
            Some(old) => *old = case,
            None => exp.cases.push(case),
        }
    })
    .await
}

async fn delete_case(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath((id, case_id)): AxumPath<(LabExperimentId, LabCaseId)>,
) -> ApiResult<Json<LabExperiment>> {
    edit(&scope, &labs, &id, |exp| {
        exp.cases.retain(|c| c.case_id != case_id);
    })
    .await
}

async fn put_variant(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(variant): Json<PromptVariant>,
) -> ApiResult<Json<LabExperiment>> {
    ensure_no_secret(&variant)?;
    edit(&scope, &labs, &id, |exp| {
        let old = (exp.variants.iter_mut()).find(|v| v.variant_id == variant.variant_id);
        match old {
            Some(old) => *old = variant,
            None => exp.variants.push(variant),
        }
    })
    .await
}

async fn delete_variant(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath((id, variant_id)): AxumPath<(LabExperimentId, LabVariantId)>,
) -> ApiResult<Json<LabExperiment>> {
    edit(&scope, &labs, &id, |exp| {
        exp.variants.retain(|v| v.variant_id != variant_id);
    })
    .await
}

#[derive(Serialize)]
struct ExperimentView {
    experiment: LabExperiment,
    cells: Vec<LabCell>,
    marks: Vec<LabMark>,
    verdicts: Vec<JudgeVerdict>,
    running: bool,
}

async fn get_experiment(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
) -> ApiResult<Json<ExperimentView>> {
    let store = lab_store(&scope)?;
    let experiment = load(&store, &id).await?;
    Ok(Json(ExperimentView {
        experiment,
        cells: store.cells(&id).await?,
        marks: store.marks(&id).await?,
        verdicts: store.verdicts(&id).await?,
        running: labs.running(&(root(&scope)?.to_path_buf(), id)),
    }))
}

fn refusal(r: LabRefusal) -> Spec002ApiError {
    match r {
        LabRefusal::StalePreflight => {
            let msg = "The experiment changed since this preflight; look at the new one first";
            let field = FieldValidationError {
                field: "confirmed_preflight_hash".to_owned(),
                code: "preflight_changed".to_owned(),
                message: msg.to_owned(),
            };
            Spec002ApiError::conflict(msg, vec![field])
        }
        LabRefusal::OverLimits { limits } => {
            let msg = format!("The experiment would pass its limits: {limits:?}");
            field_err("limits", "over_limit", msg)
        }
        LabRefusal::NotPromptAgent => field_err(
            "target",
            "not_prompt_agent",
            "The target or judge is not a CLI agent with prompts",
        ),
        LabRefusal::TargetMismatch => {
            field_err("target", "target_mismatch", "The agent is not the target's")
        }
        LabRefusal::DuplicateId { field } => field_err(&field, "duplicate_id", "Used twice"),
        LabRefusal::UnknownCase { field } => field_err(
            &field,
            "unknown_case",
            "No recorded invocation with this id",
        ),
        LabRefusal::UnsafeModel => field_err(
            "variants",
            "unsafe_model",
            "A model or effort id starts with '-' or holds whitespace",
        ),
        LabRefusal::Secret { field, pattern } => {
            let msg = format!("Field '{field}' holds a secret ({pattern})");
            field_err(&field, "forbidden_secret", msg)
        }
    }
}

async fn agent(st: &AppState, id: &AgentId) -> ApiResult<(u32, AgentProfile)> {
    match find_agent_location(st, id, false).await? {
        WorkspaceSearch::Found((entry, agent)) => {
            let dir = agent_history_dir_for(&st.data_dir, entry.as_ref(), id)
                .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
            Ok((current_revision(&dir), agent))
        }
        WorkspaceSearch::NotFound => Err(Spec002ApiError::not_found(format!(
            "Agent '{id}' not found"
        ))),
        WorkspaceSearch::Unavailable(u) => Err(WorkspaceUnavailable::many_into_api_error(&u)),
    }
}

/// Everything a preflight or a start reads, gathered now from the definitions, the catalog and
/// the workspace's invocations (read-only).
async fn gather(
    st: &AppState,
    scope: &HostModuleScope,
    experiment: LabExperiment,
    confirmed_hash: Blake3Hash,
) -> ApiResult<runner::LabJob> {
    let root = root(scope)?;
    let (baseline_revision, target_agent, node_override) = match &experiment.target {
        PromptTarget::AgentSystemPrompt { agent_id }
        | PromptTarget::AgentMainPrompt { agent_id } => {
            let (rev, agent) = agent(st, agent_id).await?;
            (rev, agent, None)
        }
        PromptTarget::FlowNodeTask { flow_id, node_id } => {
            let missing = || Spec002ApiError::not_found(format!("No node '{node_id}'"));
            let flow = st.db.get_flow(flow_id).await?.ok_or_else(missing)?;
            let node = flow.nodes.into_iter().find(|n| &n.id == node_id);
            let Some(NodeKind::Agent {
                agent_id: Some(agent_id),
                overrides,
                ..
            }) = node.map(|n| n.kind)
            else {
                return Err(missing());
            };
            let dir = flow_history_dir(&st.data_dir, flow_id)
                .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
            (
                current_revision(&dir),
                agent(st, &agent_id).await?.1,
                overrides,
            )
        }
    };
    let judge_agent = match &experiment.scoring {
        LabScoring::ChecksOnly => None,
        LabScoring::BlindJudge { judge_agent_id } => Some(agent(st, judge_agent_id).await?.1),
    };
    let saved = read_catalog(&st.data_dir).await?;
    let catalogs: BTreeMap<_, _> = (st.harness_registry.descriptors().into_iter())
        .map(|d| {
            let entry = saved.harnesses.get(&d.harness_id);
            let default = entry
                .and_then(|e| e.default_model.clone())
                .or(d.default_model);
            let models = merge_harness_catalog(&d.models, entry);
            (d.harness_id, HarnessCatalogView::new(models, default))
        })
        .collect();
    let (mut past_runs, mut recorded_input_tokens, mut recorded_inputs) =
        (Vec::new(), BTreeMap::new(), BTreeMap::new());
    if let WorkspaceLookup::Open(ws) = st.workspaces.lookup(root).await? {
        let pool = ws.db().pool();
        let rows = sqlx::query(
            "SELECT input_tokens, output_tokens FROM invocations WHERE agent_id = ?1 \
             AND succeeded = 1 AND is_demo = 0 ORDER BY started_at_utc_ms DESC LIMIT ?2",
        )
        .bind(target_agent.id.as_str())
        .bind(PAST_RUNS)
        .fetch_all(pool)
        .await
        .map_err(crate::error::DaemonError::from)?;
        let tokens = |v: i64| u64::try_from(v).unwrap_or(0);
        for r in rows {
            let (input, output): (i64, i64) = (r.get(0), r.get(1));
            past_runs.push(TokenUsage {
                input_tokens: tokens(input),
                output_tokens: tokens(output),
            });
        }
        for case in &experiment.cases {
            let LabCaseInput::RecordedInvocation { invocation_id } = &case.input else {
                continue;
            };
            let sql = "SELECT prompt_parts_json, input_tokens FROM invocations WHERE id = ?1";
            let row: Option<(Option<String>, i64)> = sqlx::query_as(sql)
                .bind(invocation_id)
                .fetch_optional(pool)
                .await
                .map_err(crate::error::DaemonError::from)?;
            let Some((prompt, input_tokens)) = row else {
                continue;
            };
            let prompt: Option<ComposedPromptBundle> =
                prompt.and_then(|p| serde_json::from_str(&p).ok());
            let parts = prompt.map(|p| p.main_parts).unwrap_or_default();
            let text: Vec<String> = parts.into_iter().map(|p| p.content).collect();
            recorded_input_tokens.insert(invocation_id.clone(), tokens(input_tokens));
            recorded_inputs.insert(case.case_id.clone(), text.join("\n\n"));
        }
    }
    Ok(runner::LabJob {
        workspace_root: root.to_path_buf(),
        plugin_id: scope.plugin_id.clone(),
        experiment,
        baseline_revision,
        target_agent,
        node_override,
        judge_agent,
        catalogs,
        plan_labels: BTreeMap::new(),
        past_runs,
        recorded_input_tokens,
        recorded_inputs,
        confirmed_hash,
    })
}

fn compute(job: &runner::LabJob) -> ApiResult<LabPreflight> {
    compute_lab_preflight(&LabPreflightInput {
        experiment: &job.experiment,
        baseline_revision: job.baseline_revision,
        target_agent: &job.target_agent,
        node_override: job.node_override.as_ref(),
        judge_agent: job.judge_agent.as_ref(),
        catalogs: &job.catalogs,
        plan_labels: &job.plan_labels,
        past_runs: &job.past_runs,
        recorded_input_tokens: &job.recorded_input_tokens,
    })
    .map_err(refusal)
}

async fn preflight(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    AxumPath(id): AxumPath<LabExperimentId>,
) -> ApiResult<Json<LabPreflight>> {
    let exp = load(&lab_store(&scope)?, &id).await?;
    let job = gather(&st, &scope, exp, Blake3Hash::new(String::new())).await?;
    Ok(Json(compute(&job)?))
}

#[derive(Deserialize)]
struct JudgeRequest {
    /// `None` takes the judge away.
    judge_agent_id: Option<AgentId>,
}

/// Asks a blind judge to compare each variant with the baseline (or takes it away): answers
/// the new preflight, whose `judge_runs` states the judge's run count. Nothing runs until the
/// user starts the experiment with that preflight's hash.
async fn judge(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(req): Json<JudgeRequest>,
) -> ApiResult<Json<LabPreflight>> {
    let store = lab_store(&scope)?;
    let _edit = labs.edits.lock().await;
    let mut exp = load(&store, &id).await?;
    exp.scoring = req
        .judge_agent_id
        .map_or(LabScoring::ChecksOnly, |judge_agent_id| {
            LabScoring::BlindJudge { judge_agent_id }
        });
    let job = gather(&st, &scope, exp, Blake3Hash::new(String::new())).await?;
    let preflight = compute(&job)?;
    store.save_experiment(&job.experiment).await?;
    Ok(Json(preflight))
}

#[derive(Deserialize)]
struct StartRequest {
    confirmed_preflight_hash: Blake3Hash,
}

/// Starts the experiment the user confirmed: 409 `preflight_changed` unless the hash is the
/// current preflight's, 422 over a limit, 409 while it already runs.
async fn start(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(req): Json<StartRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let exp = load(&lab_store(&scope)?, &id).await?;
    let job = gather(&st, &scope, exp, req.confirmed_preflight_hash).await?;
    let key = (root(&scope)?.to_path_buf(), id.clone());
    let (tx, mut rx) = broadcast::channel(256);
    let live = {
        let mut started = guard(&labs.started);
        if started
            .get(&key)
            .is_some_and(|l| !l.done.load(Ordering::SeqCst))
        {
            let msg = format!("Experiment '{id}' is already running");
            return Err(Spec002ApiError::conflict(msg, Vec::new()));
        }
        let handle = runner::start(st.clone(), job, tx).map_err(refusal)?;
        let live = Arc::new(Live {
            cancel: handle.cancel,
            log: Mutex::default(),
            feed: broadcast::channel(256).0,
            done: AtomicBool::new(false),
        });
        started.insert(key, Arc::clone(&live));
        live
    };
    if !labs.stop_hooked.swap(true, Ordering::SeqCst) {
        let labs = Arc::clone(&labs);
        (st.emergency_stop).register(move |_| Arc::new(LabsStopHook(Arc::clone(&labs))));
    }
    // Every event is kept for a later socket, then fed live; the run ends when its runner does.
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let mut log = guard(&live.log);
                    log.push(ev.clone());
                    drop(live.feed.send(ev));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
        let _log = guard(&live.log);
        live.done.store(true, Ordering::SeqCst);
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "experiment_id": id }))))
}

async fn cancel(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
) -> ApiResult<Json<Value>> {
    let key = (root(&scope)?.to_path_buf(), id);
    let running = labs.running(&key);
    if let Some(live) = labs.live(&key).filter(|_| running) {
        live.cancel.cancel();
    }
    Ok(Json(json!({ "cancelled": running })))
}

async fn put_mark(
    Extension(scope): Extension<HostModuleScope>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(mark): Json<LabMark>,
) -> ApiResult<Json<LabMark>> {
    if mark.cell.experiment_id != id {
        let msg = "The mark is for another experiment";
        return Err(field_err("cell.experiment_id", "other_experiment", msg));
    }
    ensure_no_secret(&mark)?;
    let store = lab_store(&scope)?;
    load(&store, &id).await?;
    store.save_mark(&mark).await?;
    Ok(Json(mark))
}

/// Replays every event of the experiment so far (from memory while this daemon started it,
/// otherwise its stored cells and verdicts), then streams live ones until it finishes.
async fn progress(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let key = (root(&scope)?.to_path_buf(), id.clone());
    let (past, feed) = if let Some(live) = labs.live(&key) {
        let log = guard(&live.log);
        let feed = (!live.done.load(Ordering::SeqCst)).then(|| live.feed.subscribe());
        (log.clone(), feed)
    } else {
        let store = lab_store(&scope)?;
        load(&store, &id).await?;
        let cells = store.cells(&id).await?.into_iter();
        let verdicts = store.verdicts(&id).await?.into_iter();
        let past = (cells.map(|cell| LabRunEvent::CellChanged { cell }))
            .chain(verdicts.map(|verdict| LabRunEvent::VerdictRecorded { verdict }));
        (past.collect(), None)
    };
    Ok(ws.on_upgrade(move |socket| stream(socket, past, feed)))
}

async fn send(socket: &mut WebSocket, ev: &LabRunEvent) -> bool {
    let Ok(text) = serde_json::to_string(ev) else {
        return false;
    };
    socket.send(Message::Text(text.into())).await.is_ok()
}

async fn stream(
    mut socket: WebSocket,
    past: Vec<LabRunEvent>,
    feed: Option<broadcast::Receiver<LabRunEvent>>,
) {
    let finished = |ev: &LabRunEvent| matches!(ev, LabRunEvent::Finished { .. });
    let mut ended = past.last().is_some_and(finished);
    for ev in &past {
        if !send(&mut socket, ev).await {
            return;
        }
    }
    if let Some(mut feed) = feed.filter(|_| !ended) {
        while !ended {
            match feed.recv().await {
                Ok(ev) => {
                    ended = finished(&ev);
                    if !send(&mut socket, &ev).await {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
    drop(socket.send(Message::Close(None)).await);
}
