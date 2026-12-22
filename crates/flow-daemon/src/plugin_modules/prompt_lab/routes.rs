//! The Prompt Lab's routes, served only behind the module gate (`/api/modules/prompt_lab/…`,
//! `?project_id=`): experiments with their cases and variants, the preflight, start, cancel,
//! progress over a WebSocket, the user's marks, judge requests, the rubric and the scores, and
//! adopting a variant as the target prompt's new version (the only writer of a `lab_experiment`
//! version). An experiment starts only here, from a user's confirmed preflight hash and within its
//! limits (D-088); nothing else starts one.
//! GETs read the lab file read-only and start nothing. Every write holds the plugin while it runs
//! (a running experiment for its whole life), so no uninstall deletes the lab file under it, and
//! nothing is read or written through a symlinked folder. Cancel is also served outside the gate,
//! for a lab still running after its plugin was turned off.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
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
        Path as AxumPath, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use flow_contracts::HarnessId;
use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, Blake3Hash,
    ComposedPromptBundle, ContractResult, EmergencyStopCounts, FieldValidationError, FlowId,
    LabAdoptResponse, LabCancelResponse, LabCase, LabCaseId, LabCaseInput, LabCellStatus,
    LabExperiment, LabExperimentId, LabExperimentSummary, LabExperimentView, LabJudgeRequest,
    LabLimits, LabMark, LabPreflight, LabRubric, LabRunEvent, LabScoring, LabStartRequest,
    LabStartResponse, LabVariantId, NodeId, NodeKind, PluginRefusal, ProjectId, PromptTarget,
    PromptVariant, TokenUsage, VariantScore, VersionOrigin, VersionedEntityKind, now_utc_ms,
    traits::{EmergencyStopHook, HostModuleScope},
};
use flow_engine::{
    HarnessCatalogView, LabRefusal, compute_lab_preflight, merge_harness_catalog, score_experiment,
    validate_rubric,
};
use serde::Deserialize;
use sqlx::Row;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::{
    MODULE_ID, runner,
    store::{LabStore, Stale},
};
use crate::{
    catalog_routes::read_catalog,
    definition_history::{
        agent_history_dir_for, check_if_match_response, current_revision, etag_header,
        flow_history_dir, lock_definition_writes, read_versions_ascending,
    },
    error::Spec002ApiError,
    plugin_context::PluginHold,
    plugin_host_routes::{PluginScope, effective_for},
    plugin_modules::{not_enabled, open_scope},
    projects_routes::{find_agent_location, save_agent},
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
}

/// The experiments this daemon is running (one module, so one set, per daemon, shared by the
/// gated routes and the stop route); a lab leaves the set when its runner ends.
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

    pub(super) fn running(&self, key: &LabKey) -> bool {
        guard(&self.started).contains_key(key)
    }

    /// 409 while the experiment runs: an edit, a start or a judge request waits for its end.
    fn idle(&self, key: &LabKey) -> ApiResult<()> {
        if self.running(key) {
            let msg = format!("Experiment '{}' is running; wait for it or stop it", key.1);
            return Err(Spec002ApiError::conflict(msg, Vec::new()));
        }
        Ok(())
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

pub(super) fn router(labs: Arc<Labs>) -> Router<AppState> {
    let exp = "/experiments/{id}";
    Router::new()
        .route("/experiments", get(list).post(create))
        .route(exp, get(get_experiment))
        .route(&format!("{exp}/cases"), post(put_case))
        .route(&format!("{exp}/cases/{{case_id}}"), delete(delete_case))
        .route(&format!("{exp}/variants"), post(put_variant))
        .route(
            &format!("{exp}/variants/{{variant_id}}"),
            delete(delete_variant),
        )
        .route(&format!("{exp}/variants/{{variant_id}}/adopt"), post(adopt))
        .route(&format!("{exp}/preflight"), post(preflight))
        .route(&format!("{exp}/start"), post(start))
        .route(&format!("{exp}/ws"), get(progress))
        .route(&format!("{exp}/marks"), put(put_mark))
        .route(&format!("{exp}/judge"), post(judge))
        .route(&format!("{exp}/rubric"), put(put_rubric))
        .route(&format!("{exp}/limits"), put(put_limits))
        .route(&format!("{exp}/scores"), get(scores))
        .layer(Extension(labs))
}

/// Cancel, outside the module gate: it stops a lab this daemon runs even after its plugin was
/// turned off, and with nothing to stop it refuses like the gate while the plugin is off.
pub(super) fn stop_router(labs: Arc<Labs>) -> Router<AppState> {
    Router::new()
        .route("/experiments/{id}/cancel", post(cancel))
        .layer(Extension(labs))
}

pub(super) fn root(scope: &HostModuleScope) -> ApiResult<&Path> {
    let app_wide = || Spec002ApiError::not_found("Experiments live in a project");
    scope.workspace_root.as_deref().ok_or_else(app_wide)
}

fn key(scope: &HostModuleScope, id: &LabExperimentId) -> ApiResult<LabKey> {
    Ok((root(scope)?.to_path_buf(), id.clone()))
}

/// Ids are 1 to 64 ASCII letters, digits, `-` or `_`: they key the lab file's records.
pub(super) fn safe_id(field: &str, id: &str) -> ApiResult<()> {
    let ok = (1..=64).contains(&id.len())
        && (id.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if ok {
        return Ok(());
    }
    let msg = "An id is 1 to 64 letters, digits, '-' or '_'";
    Err(field_err(field, "unsafe_id", msg))
}

/// The lab file of the scope's workspace; 409 `symlinked_workspace_folder` when a folder on its
/// way (or the file) is a symlink, so nothing is read or written through it.
pub(super) async fn lab_store(scope: &HostModuleScope) -> ApiResult<LabStore> {
    let unsafe_id = || Spec002ApiError::internal("The plugin id is not a safe folder name");
    let store = LabStore::of(root(scope)?, &scope.plugin_id).ok_or_else(unsafe_id)?;
    if store.through_symlink().await {
        let detail = "A workspace's .prometheon folder or one inside it is a symlink: the lab does not use it.";
        let mut err = Spec002ApiError::conflict(detail, Vec::new());
        err.0.plugin_refusal = Some(Box::new(PluginRefusal::SymlinkedWorkspaceFolder));
        return Err(err);
    }
    Ok(store)
}

/// A hold of the scope's plugin for a write, taken after the gate: 409 while it is being
/// uninstalled, and the gate's 404 when it was turned off or uninstalled since.
pub(super) async fn hold(st: &AppState, scope: &HostModuleScope) -> ApiResult<PluginHold> {
    let Some(hold) = st.tool_service.plugin_inflight.hold(&scope.plugin_id) else {
        let mut err = Spec002ApiError::conflict("The plugin is being uninstalled.", Vec::new());
        err.0.plugin_refusal = Some(Box::new(PluginRefusal::PluginUninstalling));
        return Err(err);
    };
    let on = PluginScope::Project(root(scope)?);
    if effective_for(&st.data_dir, on, scope.plugin_id.as_str())
        .await
        .is_none()
    {
        let mut err =
            Spec002ApiError::not_found(format!("No plugin naming module '{MODULE_ID}' is on here"));
        err.0.plugin_refusal = Some(Box::new(PluginRefusal::PluginNotEnabled));
        return Err(err);
    }
    Ok(hold)
}

async fn load(store: &LabStore, id: &LabExperimentId) -> ApiResult<LabExperiment> {
    let missing = || Spec002ApiError::not_found(format!("Experiment '{id}' not found"));
    store.experiment(id).await?.ok_or_else(missing)
}

async fn create(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    Json(exp): Json<LabExperiment>,
) -> ApiResult<(StatusCode, Json<LabExperiment>)> {
    if !matches!(exp.scoring, LabScoring::ChecksOnly) {
        let msg = "A judge is asked for with its own request, after the preflight states its runs";
        return Err(field_err("scoring", "judge_by_request", msg));
    }
    safe_id("experiment_id", exp.experiment_id.as_str())?;
    for (i, c) in exp.cases.iter().enumerate() {
        safe_id(&format!("cases[{i}].case_id"), c.case_id.as_str())?;
    }
    for (i, v) in exp.variants.iter().enumerate() {
        safe_id(&format!("variants[{i}].variant_id"), v.variant_id.as_str())?;
    }
    if let Some(rubric) = &exp.rubric {
        validate_rubric(rubric).map_err(invalid)?;
    }
    ensure_no_secret(&exp)?;
    let store = lab_store(&scope).await?;
    let _edit = labs.edits.lock().await;
    let _hold = hold(&st, &scope).await?;
    if store.experiment(&exp.experiment_id).await?.is_some() {
        let msg = format!("Experiment '{}' already exists", exp.experiment_id);
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    }
    store.save_experiment(&exp).await?;
    Ok((StatusCode::CREATED, Json(exp)))
}

async fn list(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
) -> ApiResult<Json<Vec<LabExperimentSummary>>> {
    let all = lab_store(&scope).await?.experiments().await?;
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(all.len());
    for e in all {
        out.push(LabExperimentSummary {
            running: labs.running(&key(&scope, &e.experiment_id)?),
            case_count: count(e.cases.len()),
            variant_count: count(e.variants.len()),
            experiment_id: e.experiment_id,
            name: e.name,
            target: e.target,
            created_at_utc_ms: e.created_at_utc_ms,
        });
    }
    Ok(Json(out))
}

fn invalid(f: FieldValidationError) -> Spec002ApiError {
    field_err(&f.field, &f.code, f.message)
}

/// Changes a stored experiment under the edit lock and drops what the change made stale (no
/// score or judge-only run may use it after), in one transaction; 409 while it runs.
async fn edit(
    (st, scope, labs): (&AppState, &HostModuleScope, &Labs),
    id: &LabExperimentId,
    change: impl FnOnce(&mut LabExperiment) -> Stale,
) -> ApiResult<Json<LabExperiment>> {
    let store = lab_store(scope).await?;
    // The edit lock first, as `start` and `judge` take it, so the plugin check is current.
    let _edit = labs.edits.lock().await;
    let _hold = hold(st, scope).await?;
    labs.idle(&key(scope, id)?)?;
    let mut exp = load(&store, id).await?;
    let stale = change(&mut exp);
    store.save_edit(&exp, &stale).await?;
    Ok(Json(exp))
}

async fn put_case(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(case): Json<LabCase>,
) -> ApiResult<Json<LabExperiment>> {
    safe_id("case_id", case.case_id.as_str())?;
    ensure_no_secret(&case)?;
    edit((&st, &scope, &labs), &id, |exp| {
        match exp.cases.iter_mut().find(|c| c.case_id == case.case_id) {
            Some(old) if old.input == case.input => {
                *old = case;
                Stale::Nothing
            }
            Some(old) => Stale::Case(std::mem::replace(old, case).case_id),
            None => {
                exp.cases.push(case);
                Stale::Nothing
            }
        }
    })
    .await
}

async fn delete_case(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath((id, case_id)): AxumPath<(LabExperimentId, LabCaseId)>,
) -> ApiResult<Json<LabExperiment>> {
    edit((&st, &scope, &labs), &id, |exp| {
        exp.cases.retain(|c| c.case_id != case_id);
        Stale::Case(case_id)
    })
    .await
}

async fn put_variant(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(variant): Json<PromptVariant>,
) -> ApiResult<Json<LabExperiment>> {
    safe_id("variant_id", variant.variant_id.as_str())?;
    ensure_no_secret(&variant)?;
    edit((&st, &scope, &labs), &id, |exp| {
        let old = (exp.variants.iter_mut()).find(|v| v.variant_id == variant.variant_id);
        match old {
            Some(old) if old.text == variant.text => {
                *old = variant;
                Stale::Nothing
            }
            Some(old) => Stale::Variant(std::mem::replace(old, variant).variant_id),
            None => {
                exp.variants.push(variant);
                Stale::Nothing
            }
        }
    })
    .await
}

/// Updates the experiment's caps without dropping stored cells, marks or verdicts.
async fn put_limits(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(limits): Json<LabLimits>,
) -> ApiResult<Json<LabExperiment>> {
    if let Some(cost) = limits.max_estimated_cost_usd
        && (!cost.is_finite() || cost < 0.0)
    {
        return Err(field_err(
            "max_estimated_cost_usd",
            "invalid_limit",
            "Cost limit must be a non-negative finite number",
        ));
    }
    edit((&st, &scope, &labs), &id, |exp| {
        exp.limits = limits;
        Stale::Nothing
    })
    .await
}

async fn delete_variant(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath((id, variant_id)): AxumPath<(LabExperimentId, LabVariantId)>,
) -> ApiResult<Json<LabExperiment>> {
    edit((&st, &scope, &labs), &id, |exp| {
        exp.variants.retain(|v| v.variant_id != variant_id);
        Stale::Variant(variant_id)
    })
    .await
}

/// Sets the rubric a judge scores (`null` removes it); checked purely first. When its set of
/// criterion ids changes, the verdicts scored under the old ones are dropped with it.
async fn put_rubric(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(rubric): Json<Option<LabRubric>>,
) -> ApiResult<Json<LabExperiment>> {
    if let Some(r) = &rubric {
        validate_rubric(r).map_err(invalid)?;
    }
    // What the judge is asked: each criterion's id and label (weights and must-pass are never
    // sent to it), so a change to either makes the stored verdicts answer another question.
    let ids = |r: &Option<LabRubric>| -> BTreeSet<(String, String)> {
        (r.iter().flat_map(|r| &r.criteria))
            .map(|c| (c.criterion_id.clone(), c.label.clone()))
            .collect()
    };
    edit((&st, &scope, &labs), &id, |exp| {
        let changed = ids(&exp.rubric) != ids(&rubric);
        exp.rubric = rubric;
        if changed {
            Stale::Verdicts
        } else {
            Stale::Nothing
        }
    })
    .await
}

/// Each arm's evidence in its own columns, from the stored cells, marks and verdicts; no run.
async fn scores(
    Extension(scope): Extension<HostModuleScope>,
    AxumPath(id): AxumPath<LabExperimentId>,
) -> ApiResult<Json<Vec<VariantScore>>> {
    let store = lab_store(&scope).await?;
    let exp = load(&store, &id).await?;
    let (cells, marks) = (store.cells(&id).await?, store.marks(&id).await?);
    let verdicts = store.verdicts(&id).await?;
    Ok(Json(score_experiment(&exp, &cells, &marks, &verdicts)))
}

/// Use this variant: writes the variant's stored text into the experiment's target prompt, and
/// nothing else of its definition, as a version from the experiment, through the generic save
/// (secret scan, file first, history). Needs `If-Match` with the definition's revision: 428
/// without it, 409 when the definition changed since.
async fn adopt(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    AxumPath((id, variant_id)): AxumPath<(LabExperimentId, LabVariantId)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    if !headers.contains_key(header::IF_MATCH) {
        let msg = "Send If-Match with the revision of the definition you looked at";
        return Err(Spec002ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            msg,
            Vec::new(),
        ));
    }
    let store = lab_store(&scope).await?;
    let _hold = hold(&st, &scope).await?;
    let experiment = load(&store, &id).await?;
    let variant = (experiment.variants.into_iter()).find(|v| v.variant_id == variant_id);
    let missing = || Spec002ApiError::not_found(format!("Variant '{variant_id}' not found"));
    let text = variant.ok_or_else(missing)?.text;
    let origin = VersionOrigin::LabExperiment { experiment_id: id };
    let _write_guard = lock_definition_writes().await;
    match experiment.target {
        PromptTarget::AgentSystemPrompt { agent_id } => {
            adopt_agent_prompt(&st, &headers, &agent_id, true, text, origin).await
        }
        PromptTarget::AgentMainPrompt { agent_id } => {
            adopt_agent_prompt(&st, &headers, &agent_id, false, text, origin).await
        }
        PromptTarget::FlowNodeTask { flow_id, node_id } => {
            adopt_flow_task(&st, &headers, (&flow_id, &node_id), text, origin).await
        }
    }
}

/// The adopt answer with the new `ETag`; `before` is the revision the write replaced, or `None`
/// when the history write did not record a new revision (`after <= prev_rev`).
fn adopted(
    definition: Result<serde_json::Value, serde_json::Error>,
    dir: &Path,
    prev_rev: u32,
    after: u32,
    changed: bool,
) -> ApiResult<Response> {
    let definition = definition.map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    let before = if changed {
        if after <= prev_rev {
            None
        } else {
            (read_versions_ascending(dir).into_iter())
                .map(|v| v.revision)
                .rfind(|&rev| rev < after)
        }
    } else {
        (after > 0).then_some(after)
    };
    let body = LabAdoptResponse {
        definition,
        before,
        after,
        changed,
    };
    Ok((etag_header(after), Json(body)).into_response())
}

async fn adopt_agent_prompt(
    st: &AppState,
    headers: &HeaderMap,
    agent_id: &AgentId,
    system: bool,
    text: String,
    origin: VersionOrigin,
) -> ApiResult<Response> {
    let (entry, mut agent) = find_agent_location(st, agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let dir = agent_history_dir_for(&st.data_dir, entry.as_ref(), &agent.id)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    if let Some(conflict) = check_if_match_response(headers, &dir, VersionedEntityKind::Agent) {
        return Ok(conflict);
    }
    let AgentRuntimeConfig::CliHarness {
        system_prompt,
        main_prompt,
        ..
    } = &mut agent.runtime
    else {
        return Err(refusal(LabRefusal::NotPromptAgent));
    };
    let prev_rev = current_revision(&dir);
    let prompt = if system { system_prompt } else { main_prompt };
    if *prompt == text {
        return adopted(
            serde_json::to_value(&agent),
            &dir,
            prev_rev,
            prev_rev,
            false,
        );
    }
    *prompt = text;
    agent.updated_at_utc_ms = now_utc_ms().max(agent.created_at_utc_ms.saturating_add(1));
    // As with any edit, a plugin's agent becomes the user's own copy (PLUGDEF-01).
    agent.ui_meta = (agent.ui_meta).map(|meta| AgentUiMetadata {
        source_plugin_id: None,
        ..meta
    });
    let (saved, after) = save_agent(st, entry.as_ref(), agent, true, None, Some(origin)).await?;
    adopted(serde_json::to_value(&saved), &dir, prev_rev, after, true)
}

async fn adopt_flow_task(
    st: &AppState,
    headers: &HeaderMap,
    (flow_id, node_id): (&FlowId, &NodeId),
    text: String,
    origin: VersionOrigin,
) -> ApiResult<Response> {
    let dir = flow_history_dir(&st.data_dir, flow_id)
        .map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    let missing =
        || Spec002ApiError::not_found(format!("No agent step '{node_id}' in '{flow_id}'"));
    let mut graph = st.db.get_flow(flow_id).await?.ok_or_else(missing)?;
    if let Some(conflict) = check_if_match_response(headers, &dir, VersionedEntityKind::Flow) {
        return Ok(conflict);
    }
    let node = graph.nodes.iter_mut().find(|n| &n.id == node_id);
    let Some(NodeKind::Agent { overrides, .. }) = node.map(|n| &mut n.kind) else {
        return Err(missing());
    };
    let prev_rev = current_revision(&dir);
    let task = &mut overrides
        .get_or_insert_with(AgentOverride::default)
        .main_prompt;
    if task.as_deref() == Some(text.as_str()) {
        return adopted(
            serde_json::to_value(&graph),
            &dir,
            prev_rev,
            prev_rev,
            false,
        );
    }
    *task = Some(text);
    let (saved, after) = crate::routes::save_flow_update(st, graph, Some(origin)).await?;
    adopted(serde_json::to_value(&saved), &dir, prev_rev, after, true)
}

async fn get_experiment(
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
) -> ApiResult<Json<LabExperimentView>> {
    let store = lab_store(&scope).await?;
    let experiment = load(&store, &id).await?;
    Ok(Json(LabExperimentView {
        experiment,
        cells: store.cells(&id).await?,
        marks: store.marks(&id).await?,
        verdicts: store.verdicts(&id).await?,
        running: labs.running(&key(&scope, &id)?),
    }))
}

pub(super) fn refusal(r: LabRefusal) -> Spec002ApiError {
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

pub(super) async fn agent(st: &AppState, id: &AgentId) -> ApiResult<(u32, AgentProfile)> {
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

/// Each CLI's model catalog: its descriptor's models with the user's saved catalog over them.
pub(super) async fn catalogs(st: &AppState) -> ApiResult<BTreeMap<HarnessId, HarnessCatalogView>> {
    let saved = read_catalog(&st.data_dir).await?;
    Ok((st.harness_registry.descriptors().into_iter())
        .map(|d| {
            let entry = saved.harnesses.get(&d.harness_id);
            let default = entry
                .and_then(|e| e.default_model.clone())
                .or(d.default_model);
            let models = merge_harness_catalog(&d.models, entry);
            (d.harness_id, HarnessCatalogView::new(models, default))
        })
        .collect())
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
    let catalogs = catalogs(st).await?;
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
    compute_lab_preflight(&job.input()).map_err(refusal)
}

async fn preflight(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    AxumPath(id): AxumPath<LabExperimentId>,
) -> ApiResult<Json<LabPreflight>> {
    let exp = load(&lab_store(&scope).await?, &id).await?;
    let job = gather(&st, &scope, exp, Blake3Hash::new(String::new())).await?;
    Ok(Json(compute(&job)?))
}

/// Asks a blind judge to compare each variant's stored output with the baseline's. Without a
/// hash it answers the judge's own preflight (its run count, no cell run); with that preflight's
/// hash it starts the judge runs only: 409 `preflight_changed` unless the hash is current, 422
/// over a limit, 409 while the experiment runs. No cell runs again.
async fn judge(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(req): Json<LabJudgeRequest>,
) -> ApiResult<Response> {
    let (store, key) = (lab_store(&scope).await?, key(&scope, &id)?);
    let _edit = labs.edits.lock().await;
    labs.idle(&key)?;
    let exp = load(&store, &id).await?;
    let confirmed = req.confirmed_preflight_hash;
    let unconfirmed = || Blake3Hash::new(String::new());
    let mut job = gather(
        &st,
        &scope,
        exp,
        confirmed.clone().unwrap_or_else(unconfirmed),
    )
    .await?;
    job.judge_agent = Some(agent(&st, &req.judge_agent_id).await?.1);
    let outputs = runner::stored_outputs(&st, store.cells(&id).await?).await;
    let preflight = runner::judge_preflight(&job, &outputs).map_err(refusal)?;
    if preflight.judge_runs == 0 {
        let msg = "No case has both the current version's and a draft's output to compare yet";
        return Err(crate::trial_runs::field_err(
            "cells",
            "nothing_to_judge",
            msg,
        ));
    }
    if confirmed.is_none() {
        return Ok(Json(preflight).into_response());
    }
    let held = hold(&st, &scope).await?;
    let started = launch(&st, &labs, (key, held), |tx| {
        runner::judge(st.clone(), job, &outputs, tx)
    })?;
    Ok(started.into_response())
}

/// Starts the experiment the user confirmed: 409 `preflight_changed` unless the hash is the
/// current preflight's, 422 over a limit, 409 while it already runs.
async fn start(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(req): Json<LabStartRequest>,
) -> ApiResult<(StatusCode, Json<LabStartResponse>)> {
    let (store, key) = (lab_store(&scope).await?, key(&scope, &id)?);
    // Held until the lab is registered, so no edit lands between what runs and what is kept.
    let _edit = labs.edits.lock().await;
    let exp = load(&store, &id).await?;
    let job = gather(&st, &scope, exp, req.confirmed_preflight_hash).await?;
    let held = hold(&st, &scope).await?;
    launch(&st, &labs, (key, held), |tx| {
        runner::start(st.clone(), job, tx)
    })
}

type Started = Result<runner::LabRunHandle, LabRefusal>;

/// Registers a lab that `run` starts with the plugin hold it keeps for its whole life, keeps its
/// events for later sockets and feeds them live, and drops it when its runner ends. Emergency Stop
/// reaches it from before it starts.
fn launch(
    st: &AppState,
    labs: &Arc<Labs>,
    (key, held): (LabKey, PluginHold),
    run: impl FnOnce((broadcast::Sender<LabRunEvent>, PluginHold)) -> Started,
) -> ApiResult<(StatusCode, Json<LabStartResponse>)> {
    if !labs.stop_hooked.swap(true, Ordering::SeqCst) {
        let labs = Arc::clone(labs);
        (st.emergency_stop).register(move |_| Arc::new(LabsStopHook(Arc::clone(&labs))));
    }
    let (tx, mut rx) = broadcast::channel(256);
    let live = {
        let mut started = guard(&labs.started);
        if started.contains_key(&key) {
            let msg = format!("Experiment '{}' is already running", key.1);
            return Err(Spec002ApiError::conflict(msg, Vec::new()));
        }
        let handle = run((tx, held)).map_err(refusal)?;
        let live = Arc::new(Live {
            cancel: handle.cancel,
            log: Mutex::default(),
            feed: broadcast::channel(256).0,
        });
        started.insert(key.clone(), Arc::clone(&live));
        live
    };
    let experiment_id = key.1.clone();
    let labs = Arc::clone(labs);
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
        let mut started = guard(&labs.started);
        if started.get(&key).is_some_and(|l| Arc::ptr_eq(l, &live)) {
            started.remove(&key);
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(LabStartResponse { experiment_id }),
    ))
}

#[derive(Deserialize)]
struct ProjectQuery {
    project_id: Option<ProjectId>,
}

/// Stops a lab this daemon runs in the project, whether or not its plugin is still on; reads and
/// writes nothing. With nothing running there, 404 `plugin_not_enabled` while the plugin is off
/// (as the gate answers), otherwise `cancelled: false`.
async fn cancel(
    State(st): State<AppState>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    uri: Uri,
) -> Response {
    let query = Query::<ProjectQuery>::try_from_uri(&uri).ok();
    let project = query.and_then(|Query(q)| q.project_id);
    let root = match &project {
        Some(p) => st
            .db
            .get_workspace(p)
            .await
            .ok()
            .flatten()
            .map(|w| w.root_path),
        None => None,
    };
    if let Some(live) = root.and_then(|r| labs.live(&(r, id))) {
        live.cancel.cancel();
        return Json(LabCancelResponse { cancelled: true }).into_response();
    }
    if open_scope(&st, MODULE_ID, project.as_ref()).await.is_none() {
        return not_enabled(MODULE_ID);
    }
    Json(LabCancelResponse { cancelled: false }).into_response()
}

/// Keeps the user's mark on a stored cell, under the edit lock so no edit drops the cell
/// meanwhile; 422 `no_such_cell` when the cell is not stored.
async fn put_mark(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    AxumPath(id): AxumPath<LabExperimentId>,
    Json(mark): Json<LabMark>,
) -> ApiResult<Json<LabMark>> {
    if mark.cell.experiment_id != id {
        let msg = "The mark is for another experiment";
        return Err(field_err("cell.experiment_id", "other_experiment", msg));
    }
    ensure_no_secret(&mark)?;
    let store = lab_store(&scope).await?;
    // The edit lock, then the plugin hold, as `edit` takes them; no mark while a run may
    // rewrite the cell (a rerun drops its marks), and only on an output the user could see.
    let _edit = labs.edits.lock().await;
    let _hold = hold(&st, &scope).await?;
    labs.idle(&key(&scope, &id)?)?;
    load(&store, &id).await?;
    let finished =
        |s: &LabCellStatus| matches!(s, LabCellStatus::Succeeded | LabCellStatus::Failed);
    if !store
        .cells(&id)
        .await?
        .iter()
        .any(|c| c.cell == mark.cell && finished(&c.status))
    {
        let msg = "No stored output to mark: run this case on this side first";
        return Err(field_err("cell", "no_such_cell", msg));
    }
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
    let (past, feed) = if let Some(live) = labs.live(&key(&scope, &id)?) {
        let log = guard(&live.log);
        (log.clone(), Some(live.feed.subscribe()))
    } else {
        let store = lab_store(&scope).await?;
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
