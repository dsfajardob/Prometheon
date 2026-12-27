//! Trial runs: `POST /api/agents/{id}/test` and the routes that read a trial back (FTR-TRIAL).

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AgentId, AgentNotRunnableReason, AgentProfile, AgentRuntimeConfig, AssetKind, AssetStore,
    ContractError, EnvAuditSummary, EnvScope, FieldValidationError, FlowValue, GitEvidence,
    InvocationRecord, NodeExecutionSnapshot, NodeId, NodeRunStatus, OutputCheckContext,
    OutputContract, OutputEvidence, OutputKind, PortId, QuotaStatus, ReportedTokens, RunId,
    RunStatus, StartRunResponse, StartTrialRunRequest, StructuredCardDraft, TokenUsage,
    TrialRunSummary, TrialRunView, ValidationError, WorkspacePaths, is_safe_relative_path,
    now_utc_ms, ports,
};
use flow_engine::{
    LOCAL_MODEL_PREFIX, TRIAL_AGENT_NODE_ID,
    custom_program::parse_custom_program_stdout,
    mask_json_text, mask_json_value, mask_secrets,
    output_checks::{answer_verdict, is_result_envelope},
    secret_mask::MaskedStream,
    trial_flow,
};
use flow_harnesses::{
    CustomInvocationKind, CustomProgramPaths, CustomProgramRequest, CustomProgramRunner,
    CustomProgramStdinPayload, custom_program_runner::custom_program_basic_env_names,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::{
    custom_agents_routes::{uv_bin_from_env, verify_approved_custom},
    db::{WorkspaceDb, now_unix_ms},
    env_policy::{EnvFor, workspace_process_env},
    error::{DaemonError, Spec002ApiError},
    projects_routes::find_agent_location,
    routes::AppState,
    run_manager::{RunLaunch, StartRunError},
    settings::read_local_model_server_url,
    workspace_stores::{
        WorkspaceLookup, WorkspaceSearch, WorkspaceUnavailable, validate_workspace_dir,
    },
};

const MAX_RETAINED_TRIAL_REPOS: usize = 10;
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
const GIT_ENV_CLEAR: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

pub(crate) struct TrialExec {
    pub contract: OutputContract,
    pub repo: PathBuf,
    pub base: String,
}

#[derive(Debug, Default, Deserialize)]
struct TrialsQuery {
    workspace_root: Option<PathBuf>,
}

pub fn trial_router() -> Router<AppState> {
    Router::new()
        .route("/agents/{id}/test", post(start_agent_trial))
        .route("/agents/{id}/trials", get(list_agent_trials))
        .route("/trials/{run_id}", get(get_trial_run))
}

pub(crate) fn field_err(field: &str, code: &str, msg: impl Into<String>) -> Spec002ApiError {
    let message = msg.into();
    Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

async fn load_agent_ro(state: &AppState, id: &AgentId) -> Result<AgentProfile, Spec002ApiError> {
    match find_agent_location(state, id, false).await? {
        WorkspaceSearch::Found((_, agent)) => Ok(agent),
        WorkspaceSearch::NotFound => Err(Spec002ApiError::not_found(format!(
            "Agent '{id}' not found"
        ))),
        WorkspaceSearch::Unavailable(u) => Err(WorkspaceUnavailable::many_into_api_error(&u)),
    }
}

fn mask_trial_bytes(bytes: &[u8]) -> Cow<'_, [u8]> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return match mask_secrets(text) {
            Cow::Borrowed(_) => Cow::Borrowed(bytes),
            Cow::Owned(masked) => Cow::Owned(masked.into_bytes()),
        };
    }
    let mut stream = MaskedStream::default();
    let mut out = stream.push(bytes);
    out.extend(stream.finish());
    if stream.take_removed() {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(bytes)
    }
}

fn mask_trial_value(value: Value) -> Value {
    mask_json_value(value)
}

/// The invocation row of a custom program's trial, with the names of the variables it was given
/// and held back, and its usage record, in one transaction.
async fn insert_invocation_record(
    db: &WorkspaceDb,
    inv: &InvocationRecord,
    env_audit: &EnvAuditSummary,
) {
    let tools_raw = serde_json::to_string(&inv.reported_tool_calls).unwrap_or_else(|_| "[]".into());
    let tools = mask_json_text(&tools_raw);
    let kpis_raw = serde_json::to_string(&inv.custom_kpis).unwrap_or_else(|_| "[]".into());
    let kpis = mask_json_text(&kpis_raw);
    let audit = serde_json::to_string(env_audit)
        .ok()
        .map(|raw| mask_json_text(&raw).into_owned());
    let reasoning = inv.reasoning_text.as_deref().map(mask_secrets);
    let write = async {
        let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
        "INSERT INTO invocations (id,run_id,node_id,agent_id,iteration,is_demo,succeeded,started_at_utc_ms,duration_ms,input_tokens,output_tokens,cost_usd,incomplete_metrics,reasoning_text,reported_tool_calls_json,custom_kpis_json,env_audit_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
    )
    .bind(&inv.id).bind(inv.run_id.as_str()).bind(inv.node_id.as_str()).bind(inv.agent_id.as_str())
    .bind(i64::from(inv.iteration)).bind(i64::from(inv.is_demo)).bind(i64::from(inv.succeeded))
    .bind(inv.started_at_utc_ms).bind(i64::try_from(inv.duration_ms).unwrap_or(i64::MAX))
    .bind(i64::try_from(inv.input_tokens).unwrap_or(i64::MAX)).bind(i64::try_from(inv.output_tokens).unwrap_or(i64::MAX))
    .bind(inv.cost_usd).bind(i64::from(inv.incomplete_metrics)).bind(reasoning.as_deref())
    .bind(tools.as_ref()).bind(kpis.as_ref()).bind(audit).execute(&mut *tx).await?;
        crate::usage_db::insert_trial_record(&mut tx, inv, &kpis).await?;
        tx.commit().await
    };
    if let Err(e) = write.await {
        tracing::warn!(run_id = %inv.run_id, error = %e, "failed to record invocation");
    }
}

async fn start_custom_program_trial(
    state: &AppState,
    agent: AgentProfile,
    req: StartTrialRunRequest,
) -> Result<(StatusCode, Json<StartRunResponse>), Spec002ApiError> {
    if req.brief.trim().is_empty() {
        return Err(field_err(
            "brief",
            "required",
            "Provide a non-empty trial brief",
        ));
    }
    let workspace = validate_workspace_dir(&req.workspace_root, Some(state.data_dir.as_path()))
        .await
        .map_err(Spec002ApiError::from)?;
    let (source_path, model_hint, decl) = verify_approved_custom(&agent).await?;
    // It inherits what the run environment filter passes of its declared names (kept) and of
    // the basics it needs to start (the project's rules decide those); its audit is kept with
    // the invocation.
    let inherits = [custom_program_basic_env_names(), decl.env_names.clone()].concat();
    let program = EnvFor {
        scope: EnvScope::Agent,
        agent_id: Some(&agent.id),
        keep_names: &decl.env_names,
        own_names: &[],
        harness: None,
        only: Some(&inherits),
    };
    let (catalog, registry) = (&state.environment.catalog, state.harness_registry.as_ref());
    let root = &workspace.workspace_root;
    let env_audit = (workspace_process_env(catalog, Some(registry), root, &program).await)
        .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;
    let run_id = RunId::new(uuid::Uuid::new_v4().to_string());
    let (store, run_guard) = state
        .workspaces
        .open_for_run(&workspace.workspace_root, run_id.clone())
        .await?;
    let (db, asset_store) = (store.db().clone(), Arc::clone(store.asset_store()));
    let authored = trial_flow(&agent.id, &req.brief);
    let (started_unix_ms, started_utc_ms) = (now_unix_ms(), now_utc_ms());
    db.insert_run(&run_id, &authored, RunStatus::Running, started_unix_ms)
        .await?;
    let (_, trial_exec) = start_trial_repo(
        &workspace,
        &db,
        &run_id,
        (
            agent.id.clone(),
            req.brief.clone(),
            agent.output_contract.clone(),
        ),
    )
    .await?;
    let nid = NodeId::from(TRIAL_AGENT_NODE_ID);
    let scratch_dir = store
        .paths()
        .run_scratch_dir(&run_id, &nid)
        .ok_or_else(|| DaemonError::Internal("invalid run_id".into()))?;
    let timeout = Duration::from_secs(u64::from(
        decl.timeout_secs
            .unwrap_or(agent.budgets.timeout_secs.get())
            .max(1),
    ));
    // A program on a `local/<id>` model gets the id as the server lists it and the server's
    // address from the app settings; never a key.
    let mut model = decl.model_hint.or(model_hint);
    let local_id = model
        .as_deref()
        .and_then(|m| m.strip_prefix(LOCAL_MODEL_PREFIX))
        .map(str::to_owned);
    let local_model_server_url = match local_id {
        Some(id) => {
            model = Some(id);
            read_local_model_server_url(&state.data_dir).await
        }
        None => None,
    };
    let runner =
        uv_bin_from_env().map_or_else(CustomProgramRunner::new, CustomProgramRunner::with_uv_bin);
    let program_req = CustomProgramRequest {
        node_id: nid.clone(),
        source_path,
        declared_env_names: env_audit.passed.clone(),
        timeout,
        payload: CustomProgramStdinPayload {
            kind: CustomInvocationKind::Work,
            run_key: run_id.as_str().to_owned(),
            turn_id: None,
            iteration: 1,
            prompt: req.brief,
            system_prompt: agent.role,
            inputs: Value::Object(Map::new()),
            paths: CustomProgramPaths {
                workspace_root: workspace.workspace_root,
                working_dir: trial_exec.repo.clone(),
                scratch_dir,
            },
            model,
            local_model_server_url,
            brain_write: agent.ui_meta.as_ref().is_some_and(|m| m.brain_write),
        },
    };
    let resp = StartRunResponse {
        run_id: run_id.clone(),
        flow_id: authored.id,
        status: RunStatus::Queued,
    };

    tokio::spawn(async move {
        let _run_guard = run_guard;
        let mut snap = NodeExecutionSnapshot {
            node_id: nid.clone(),
            status: NodeRunStatus::Running,
            iteration: 1,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            break_reason: None,
            outputs: BTreeMap::new(),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        let _ = db.upsert_node_run(&run_id, &snap).await;
        let (log_tx, mut log_rx) = tokio::sync::mpsc::channel::<flow_contracts::RawLogChunk>(64);
        let drain = tokio::spawn(async move {
            let mut buf = Vec::new();
            while let Some(c) = log_rx.recv().await {
                if buf.len() < 256 * 1024 {
                    buf.extend_from_slice(&c.bytes);
                }
            }
            buf
        });
        let outcome = runner
            .run(program_req, log_tx, CancellationToken::new())
            .await;
        let mut log_bytes = drain.await.unwrap_or_default();
        let mut inv = InvocationRecord {
            id: format!("inv_{}", uuid::Uuid::new_v4()),
            run_id: run_id.clone(),
            node_id: nid.clone(),
            agent_id: agent.id.clone(),
            iteration: 1,
            is_demo: false,
            succeeded: false,
            started_at_utc_ms: started_utc_ms,
            duration_ms: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: None,
            incomplete_metrics: true,
            reasoning_text: None,
            reported_tool_calls: Vec::new(),
            custom_kpis: Vec::new(),
            prompt: None,
            output_validation: Vec::new(),
            usage: Vec::new(),
            error_class: None,
            error_message: None,
            stuck: None,
            moved: None,
            kind: None,
            session_id: None,
            turn_id: None,
            card_id: None,
            sub_agent_count: None,
            reported_tokens: None,
        };
        let mut err_msg: Option<String> = None;
        match outcome {
            Ok(raw) => {
                inv.duration_ms = raw.duration_ms;
                let mut combined = raw.stdout.as_bytes().to_vec();
                if !raw.stderr.is_empty() {
                    combined.extend_from_slice(b"\n--- stderr ---\n");
                    combined.extend_from_slice(raw.stderr.as_bytes());
                }
                if !combined.is_empty() {
                    log_bytes = combined;
                }
                if raw.timed_out {
                    err_msg = Some("custom program timed out".into());
                } else if raw.exit_code != 0 {
                    err_msg = Some(format!("exited {}: {}", raw.exit_code, raw.stderr.trim()));
                } else {
                    match parse_custom_program_stdout(&raw.stdout) {
                        Ok(p) => {
                            inv.succeeded = true;
                            inv.input_tokens = p.input_tokens;
                            inv.output_tokens = p.output_tokens;
                            inv.cost_usd = p.cost_usd;
                            inv.incomplete_metrics = p.incomplete_metrics;
                            inv.reported_tokens = Some(ReportedTokens {
                                input_tokens: p.reported_input_tokens,
                                output_tokens: p.reported_output_tokens,
                                cached_tokens: None,
                            });
                            inv.reasoning_text = p.reasoning.map(|r| mask_secrets(&r).into_owned());
                            inv.reported_tool_calls = p.tool_calls;
                            inv.custom_kpis = p.kpis;
                            let raw_text = p.brief.unwrap_or_else(|| {
                                serde_json::to_string(&p.data).unwrap_or_default()
                            });
                            let text = mask_secrets(&raw_text).into_owned();
                            let data_val = mask_trial_value(Value::Object(p.data));
                            snap.outputs.insert(
                                PortId::from(ports::HARNESS_OUT_RESULT),
                                FlowValue::Json(data_val),
                            );
                            snap.outputs.insert(
                                PortId::from(ports::HARNESS_OUT_TEXT),
                                FlowValue::Text(text),
                            );
                        }
                        Err(e) => {
                            err_msg = Some(format!("invalid custom program stdout JSON: {e}"))
                        }
                    }
                }
            }
            Err(e) => err_msg = Some(e.to_string()),
        }
        let err_msg = err_msg.map(|m| mask_secrets(&m).into_owned());
        let tokens = TokenUsage {
            input_tokens: inv.input_tokens,
            output_tokens: inv.output_tokens,
        };
        insert_invocation_record(&db, &inv, &env_audit).await;
        snap.log_asset = if log_bytes.is_empty() {
            None
        } else {
            let masked_log = mask_trial_bytes(&log_bytes);
            asset_store
                .put_bytes(
                    &masked_log,
                    "trial.log",
                    AssetKind::Text,
                    "text/plain",
                    &nid,
                )
                .await
                .ok()
        };
        snap.status = if inv.succeeded {
            NodeRunStatus::Succeeded
        } else {
            NodeRunStatus::Failed
        };
        snap.token_usage = tokens;
        snap.error = err_msg.clone();
        let _ = db.upsert_node_run(&run_id, &snap).await;
        if inv.succeeded {
            let mut nodes = BTreeMap::new();
            nodes.insert(nid, snap);
            store_trial_check(&db, &run_id, &trial_exec, &nodes, asset_store.as_ref()).await;
        }
        let st = if inv.succeeded {
            RunStatus::Succeeded
        } else {
            RunStatus::Failed
        };
        let _ = db
            .update_run_terminal(&run_id, st, now_unix_ms(), tokens, err_msg.as_deref(), None)
            .await;
    });

    Ok((StatusCode::ACCEPTED, Json(resp)))
}

async fn start_agent_trial(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<StartTrialRunRequest>,
) -> Result<(StatusCode, Json<StartRunResponse>), Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let agent = load_agent_ro(&state, &agent_id).await?;
    if matches!(agent.runtime, AgentRuntimeConfig::CustomProgram { .. }) {
        return start_custom_program_trial(&state, agent, req).await;
    }
    let resp = state
        .run_manager
        .start_run(RunLaunch::Trial {
            agent_id,
            workspace_root: req.workspace_root,
            brief: req.brief,
            agent: None,
            lab: None,
            review: None,
        })
        .await?;
    Ok((StatusCode::ACCEPTED, Json(resp)))
}

async fn get_trial_run(
    State(state): State<AppState>,
    AxumPath(raw_id): AxumPath<String>,
) -> Result<Json<TrialRunView>, Spec002ApiError> {
    let id = RunId::new(raw_id);
    let view = state.run_manager.get_trial_run_view(&id).await?;
    view.map(Json)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Trial run '{id}' not found")))
}

async fn list_agent_trials(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TrialsQuery>,
) -> Result<Json<Vec<TrialRunSummary>>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let _ = load_agent_ro(&state, &agent_id).await?;
    let raw = q
        .workspace_root
        .ok_or_else(|| field_err("workspace_root", "required", "workspace_root is required"))?;
    let ws = validate_workspace_dir(&raw, state.workspaces.data_dir())
        .await
        .map_err(|e| field_err("workspace_root", "invalid_directory", e.to_string()))?;

    match state.workspaces.lookup(&ws.workspace_root).await? {
        WorkspaceLookup::Open(s) => Ok(Json(s.db().list_agent_trial_runs(&agent_id).await?)),
        WorkspaceLookup::Uninitialized(_) => Ok(Json(Vec::new())),
        WorkspaceLookup::Outdated(p) => {
            Err(WorkspaceUnavailable::outdated(&p.workspace_root).into_api_error())
        }
        WorkspaceLookup::Unavailable(u) => Err(u.into_api_error()),
    }
}

pub(crate) fn map_trial_bind_errors(errors: Vec<ValidationError>) -> StartRunError {
    for err in &errors {
        if let ValidationError::UnknownAgent { agent_id, .. } = err {
            return DaemonError::NotFound(format!("Agent '{agent_id}' not found")).into();
        }
        if let ValidationError::AgentNotRunnable { reason, .. } = err {
            let (f, c, m) = match reason {
                AgentNotRunnableReason::HarnessNotInstalled { harness_id } => (
                    "runtime.provider",
                    "provider_not_installed",
                    format!("CLI provider '{harness_id}' is not installed"),
                ),
                AgentNotRunnableReason::UnknownHarness { harness_id } => (
                    "runtime.provider",
                    "unknown_harness",
                    format!("Unknown CLI harness '{harness_id}'"),
                ),
                AgentNotRunnableReason::CustomProgram => (
                    "runtime",
                    "unsupported_runtime_kind",
                    "CustomProgram execution is not supported".to_owned(),
                ),
            };
            return StartRunError::Spec002(field_err(f, c, m));
        }
    }
    DaemonError::Validation(errors).into()
}

pub(crate) async fn run_git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, DaemonError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in GIT_ENV_CLEAR {
        cmd.env_remove(key);
    }
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| DaemonError::Contract(ContractError::Git("git timed out".into())))?
        .map_err(|e| DaemonError::Contract(ContractError::Git(format!("git spawn: {e}"))))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(DaemonError::Contract(ContractError::Git(stderr)));
    }
    Ok(out.stdout)
}

pub(crate) async fn start_trial_repo(
    ws: &WorkspacePaths,
    db: &WorkspaceDb,
    run_id: &RunId,
    meta: (AgentId, String, OutputContract),
) -> Result<(WorkspacePaths, TrialExec), DaemonError> {
    let repo = ws
        .trial_repo(run_id)
        .ok_or_else(|| DaemonError::Internal(format!("invalid run_id '{run_id}'")))?;
    tokio::fs::create_dir_all(&repo).await?;
    for args in [
        &["init"][..],
        &["config", "--local", "user.name", "Prometheon Trial"],
        &["config", "--local", "user.email", "trial@prometheon.local"],
        &["config", "--local", "commit.gpgsign", "false"],
        &["commit", "--allow-empty", "--no-verify", "-m", "trial init"],
    ] {
        run_git(&repo, args).await?;
    }
    let base = String::from_utf8_lossy(&run_git(&repo, &["rev-parse", "HEAD"]).await?)
        .trim()
        .to_owned();
    db.insert_trial_run(run_id, &meta.0, &meta.1).await?;

    // A review's folder is removed when it ends, so its row keeps no place among the kept ones.
    let sql = "SELECT t.run_id FROM trial_runs t JOIN runs r ON r.id = t.run_id \
               WHERE t.review_id IS NULL ORDER BY r.started_at_ms DESC, t.rowid DESC";
    if let Ok(ids) = sqlx::query_scalar::<_, String>(sql)
        .fetch_all(db.pool())
        .await
    {
        let root = ws.root.join("trials");
        for old in ids.into_iter().skip(MAX_RETAINED_TRIAL_REPOS) {
            if let Some(dir) = ws
                .trial_repo(&RunId::new(old))
                .and_then(|p| p.parent().map(Path::to_path_buf))
                && dir != root
            {
                let _ = tokio::fs::remove_dir_all(&dir).await;
            }
        }
    }
    let mut exec_ws = ws.clone();
    exec_ws.workspace_root.clone_from(&repo);
    Ok((
        exec_ws,
        TrialExec {
            contract: meta.2,
            repo,
            base,
        },
    ))
}

pub(crate) fn classify_file(path: &Path) -> (AssetKind, &'static str) {
    match path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => (AssetKind::Image, "image/png"),
        Some("jpg" | "jpeg") => (AssetKind::Image, "image/jpeg"),
        Some("webp") => (AssetKind::Image, "image/webp"),
        Some("svg") => (AssetKind::Image, "image/svg+xml"),
        Some("mp4" | "webm") => (AssetKind::Video, "video/mp4"),
        Some("md") => (AssetKind::Text, "text/markdown"),
        Some("txt" | "csv" | "html") => (AssetKind::Text, "text/plain"),
        Some("json") => (AssetKind::Code, "application/json"),
        Some("rs" | "ts" | "tsx" | "js" | "py" | "toml") => (AssetKind::Code, "text/plain"),
        Some(_) | None => (AssetKind::Binary, "application/octet-stream"),
    }
}

pub(crate) fn extract_value_and_cards(
    kind: OutputKind,
    outputs: &BTreeMap<PortId, FlowValue>,
) -> (Option<FlowValue>, Vec<StructuredCardDraft>) {
    let port = |p: &str| outputs.get(&PortId::from(p));
    let text = match port(ports::HARNESS_OUT_TEXT) {
        Some(FlowValue::Text(s)) if !s.trim().is_empty() => Some(s.as_str()),
        Some(_) | None => None,
    };
    let json = match port(ports::HARNESS_OUT_RESULT) {
        Some(FlowValue::Json(v)) => Some(v),
        Some(_) | None => None,
    };
    let t_json = text.and_then(|s| serde_json::from_str::<Value>(s.trim()).ok());
    let p_json = json.filter(|j| !is_result_envelope(j));

    match kind {
        OutputKind::Any | OutputKind::Code | OutputKind::Text => {
            (text.map(|s| FlowValue::Text(s.to_owned())), Vec::new())
        }
        OutputKind::Asset => (port(ports::HARNESS_OUT_ASSET).cloned(), Vec::new()),
        OutputKind::Data => {
            let v = t_json
                .or_else(|| json.and_then(|j| j.get("data")).cloned())
                .or_else(|| p_json.cloned());
            (v.map(FlowValue::Json), Vec::new())
        }
        // One reading with a loop's `approved` (`answer_approval`).
        OutputKind::Verdict => (
            answer_verdict(
                port(ports::HARNESS_OUT_TEXT),
                port(ports::HARNESS_OUT_RESULT),
            ),
            Vec::new(),
        ),
        OutputKind::Cards => {
            let as_cards = |v: &Value| {
                serde_json::from_value::<Vec<StructuredCardDraft>>(v.clone())
                    .ok()
                    .or_else(|| {
                        v.get("cards")
                            .and_then(|c| serde_json::from_value(c.clone()).ok())
                    })
            };
            let cards = t_json
                .as_ref()
                .and_then(as_cards)
                .or_else(|| json.and_then(as_cards));
            (
                p_json.cloned().map(FlowValue::Json),
                cards.unwrap_or_default(),
            )
        }
    }
}

/// The value of a session step's node, by the step's output `kind`, never a CLI's raw result:
/// Text, Code and Any take the captured file, else the answer text (an empty answer gives
/// empty text); Asset the captured file;
/// Verdict and Data what a trial run takes; Cards that, else the non-empty answer text. A node
/// with none of a CLI's output ports (a loop or a router) gives its first output, as before.
pub(crate) fn step_value(
    kind: OutputKind,
    outputs: &BTreeMap<PortId, FlowValue>,
) -> Option<FlowValue> {
    let port = |p: &str| outputs.get(&PortId::from(p));
    let (asset, text) = (
        port(ports::HARNESS_OUT_ASSET),
        port(ports::HARNESS_OUT_TEXT),
    );
    if asset.is_none() && text.is_none() && port(ports::HARNESS_OUT_RESULT).is_none() {
        return outputs.values().next().cloned();
    }
    match kind {
        OutputKind::Any | OutputKind::Code | OutputKind::Text => asset.or(text).cloned(),
        OutputKind::Asset => asset.cloned(),
        OutputKind::Verdict | OutputKind::Data => extract_value_and_cards(kind, outputs).0,
        OutputKind::Cards => extract_value_and_cards(kind, outputs).0.or_else(|| {
            let answer = |v: &&FlowValue| matches!(v, FlowValue::Text(s) if !s.trim().is_empty());
            text.filter(answer).cloned()
        }),
    }
}

pub(crate) async fn store_trial_check(
    db: &WorkspaceDb,
    run_id: &RunId,
    trial: &TrialExec,
    nodes: &BTreeMap<NodeId, NodeExecutionSnapshot>,
    asset_store: &dyn AssetStore,
) {
    let nid = NodeId::from(TRIAL_AGENT_NODE_ID);
    let empty = BTreeMap::new();
    let outputs = nodes.get(&nid).map_or(&empty, |s| &s.outputs);
    let range = format!("{}..HEAD", trial.base);
    let commits = run_git(&trial.repo, &["rev-list", "--count", &range])
        .await
        .ok()
        .and_then(|b| String::from_utf8_lossy(&b).trim().parse::<u32>().ok());
    let clean = run_git(&trial.repo, &["status", "--porcelain", "-z", "-uall"])
        .await
        .ok()
        .map(|b| b.is_empty());
    let git = commits.zip(clean).map(|(c, t)| GitEvidence {
        commits_after_start: c,
        tree_clean: t,
    });
    let mut changed = BTreeSet::new();
    for args in [
        &["diff", "--name-only", "-z", trial.base.as_str()][..],
        &["ls-files", "--others", "--exclude-standard", "-z"],
    ] {
        if let Ok(bytes) = run_git(&trial.repo, args).await {
            changed.extend(
                bytes
                    .split(|&b| b == 0)
                    .filter_map(|p| std::str::from_utf8(p).ok())
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned),
            );
        }
    }
    let changed_files: Vec<String> = changed.into_iter().collect();

    let mut assets = Vec::new();
    for rel in changed_files.iter().take(64) {
        let full = trial.repo.join(rel);
        if is_safe_relative_path(rel)
            && tokio::fs::symlink_metadata(&full)
                .await
                .is_ok_and(|m| m.file_type().is_file())
        {
            let (kind, mime) = classify_file(&full);
            let put = match kind {
                AssetKind::Text | AssetKind::Code | AssetKind::Log | AssetKind::Data => {
                    match tokio::fs::read_to_string(&full).await {
                        Ok(text) => {
                            let masked = mask_secrets(&text);
                            asset_store
                                .put_bytes(masked.as_bytes(), rel, kind, mime, &nid)
                                .await
                        }
                        Err(_) => asset_store.put_file(&full, kind, mime, &nid).await,
                    }
                }
                AssetKind::Image
                | AssetKind::Video
                | AssetKind::Model3d
                | AssetKind::Binary
                | AssetKind::Audio
                | AssetKind::Font
                | AssetKind::Scene => asset_store.put_file(&full, kind, mime, &nid).await,
            };
            if let Ok(mut h) = put {
                h.filename = mask_secrets(rel).into_owned();
                assets.push(h);
            }
        }
    }

    let (value, card_drafts) = extract_value_and_cards(trial.contract.kind(), outputs);
    let res = flow_engine::output_check_for(trial.contract.kind()).check(&OutputCheckContext {
        contract: trial.contract.clone(),
        value,
        evidence: OutputEvidence {
            changed_files,
            check_command: None,
            assets,
            card_drafts,
            git,
            owned_paths: None,
            owner_routes: None,
            asset_output: None,
        },
    });
    let _ = db.update_trial_output_check(run_id, &res).await;
}

#[cfg(test)]
mod step_value_tests {
    use std::collections::BTreeMap;

    use flow_contracts::{
        AssetHandle, AssetKind, Blake3Hash, FlowValue, NodeId, OutputKind, PortId, ports,
    };
    use serde_json::json;

    use super::step_value;

    #[test]
    fn a_step_value_follows_its_kind_and_skips_a_result_envelope() {
        let text = |s: &str| FlowValue::Text(s.to_owned());
        let file = FlowValue::Asset(AssetHandle {
            hash: Blake3Hash::new("ab".repeat(32)),
            kind: AssetKind::Text,
            mime: "text/markdown".to_owned(),
            size_bytes: 3,
            filename: "out/a.md".to_owned(),
            producer_node: NodeId::from("n"),
        });
        let envelope = FlowValue::Json(json!({"type": "result", "result": "approved"}));
        let map = |pairs: &[(&str, &FlowValue)]| -> BTreeMap<PortId, FlowValue> {
            (pairs.iter())
                .map(|(p, v)| (PortId::from(*p), (*v).clone()))
                .collect()
        };
        let (a, r, t) = (
            ports::HARNESS_OUT_ASSET,
            ports::HARNESS_OUT_RESULT,
            ports::HARNESS_OUT_TEXT,
        );
        let (answer, cards) = (
            text("approved\nfine"),
            text(r#"[{"title":"x","brief":"y"}]"#),
        );
        let empty = text("");
        let loop_out = map(&[("break_reason", &empty)]);
        // (kind, the node's outputs, the value)
        let cases = [
            (
                OutputKind::Text,
                map(&[(r, &envelope), (t, &answer)]),
                Some(answer.clone()),
            ),
            (
                OutputKind::Code,
                map(&[(a, &file), (r, &envelope), (t, &answer)]),
                Some(file.clone()),
            ),
            (OutputKind::Any, map(&[(t, &empty)]), Some(empty.clone())),
            (
                OutputKind::Asset,
                map(&[(r, &envelope), (t, &answer)]),
                None,
            ),
            (
                OutputKind::Asset,
                map(&[(a, &file), (t, &answer)]),
                Some(file.clone()),
            ),
            (
                OutputKind::Verdict,
                map(&[(a, &file), (r, &envelope), (t, &answer)]),
                Some(answer.clone()),
            ),
            (
                OutputKind::Verdict,
                map(&[(t, &text("{\"verdict\":\"approved\"}"))]),
                Some(FlowValue::Json(json!({"verdict": "approved"}))),
            ),
            (OutputKind::Data, map(&[(r, &envelope), (t, &answer)]), None),
            (
                OutputKind::Cards,
                map(&[(a, &file), (r, &envelope), (t, &cards)]),
                Some(cards.clone()),
            ),
            (OutputKind::Text, loop_out.clone(), Some(empty.clone())),
            // No JSON anywhere (a CLI whose end event carries none): no Data value; a Cards
            // step takes its answer text, which its check refuses.
            (OutputKind::Data, map(&[(t, &answer)]), None),
            (
                OutputKind::Cards,
                map(&[(t, &answer)]),
                Some(answer.clone()),
            ),
        ];
        for (kind, outputs, want) in cases {
            assert_eq!(step_value(kind, &outputs), want, "{kind:?} {outputs:?}");
        }
    }

    #[test]
    fn a_loop_and_a_session_read_one_verdict_from_one_answer() {
        use flow_contracts::{OutputCheckContext, OutputContract, OutputEvidence};
        use flow_engine::{
            output_check_for, output_checks::answer_approval, session_engine::state::read_verdict,
        };
        let text = |s: &str| Some(FlowValue::Text(s.to_owned()));
        let json = |v: serde_json::Value| Some(FlowValue::Json(v));
        // (text port, result port, what both read)
        let rows = [
            (text("approved\nAll tests pass."), None, Some(true)),
            (text("rejected\nLogin fails"), None, Some(false)),
            (text("rejected: login fails"), None, Some(false)),
            (text("Ok, but login fails"), None, None),
            (
                text("Looks fine to me"),
                json(json!({"verdict": "approved"})),
                None,
            ),
            (
                text(""),
                json(json!({"type": "result", "verdict": "rejected"})),
                Some(false),
            ),
            (
                text(&json!({"type": "result", "verdict": "approved"}).to_string()),
                None,
                Some(true),
            ),
            (text("  "), json(json!({"approved": true})), Some(true)),
            (
                text(""),
                json(json!({"type": "result", "result": "approved"})),
                None,
            ),
        ];
        let mut differ = Vec::new();
        for (t, r, want) in rows {
            let outputs: BTreeMap<PortId, FlowValue> = [
                (ports::HARNESS_OUT_TEXT, t.clone()),
                (ports::HARNESS_OUT_RESULT, r.clone()),
            ]
            .into_iter()
            .filter_map(|(p, v)| v.map(|v| (PortId::from(p), v)))
            .collect();
            let looped = answer_approval(t.as_ref(), r.as_ref());
            let value = step_value(OutputKind::Verdict, &outputs);
            let checked = output_check_for(OutputKind::Verdict).check(&OutputCheckContext {
                contract: OutputContract::Verdict,
                value: value.clone(),
                evidence: OutputEvidence::default(),
            });
            let session = checked
                .passed()
                .then(|| read_verdict(value.as_ref()).ok())
                .flatten();
            if (looped, session) != (want, want) {
                differ.push(format!(
                    "{t:?} / {r:?}: loop {looped:?}, session {session:?}"
                ));
            }
        }
        assert!(differ.is_empty(), "{differ:#?}");
    }
}
