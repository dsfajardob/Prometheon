//! Trial runs: `POST /api/agents/{id}/test` and the routes that read a trial back (FTR-TRIAL).

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AgentId, AgentNotRunnableReason, AssetKind, AssetStore, ContractError, FieldValidationError,
    FlowValue, GitEvidence, NodeExecutionSnapshot, NodeId, OutputCheckContext, OutputContract,
    OutputEvidence, OutputKind, PortId, RunId, StartRunResponse, StartTrialRunRequest,
    StructuredCardDraft, TrialRunSummary, TrialRunView, ValidationError, WorkspacePaths,
    is_safe_relative_path, ports,
};
use flow_engine::TRIAL_AGENT_NODE_ID;
use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;

use crate::{
    db::WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    projects_routes::find_agent_location,
    routes::AppState,
    run_manager::{RunLaunch, StartRunError},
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
    #[serde(default)]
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
    let f = FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::unprocessable(message, vec![f])
}

async fn require_agent(state: &AppState, id: &AgentId) -> Result<(), Spec002ApiError> {
    match find_agent_location(state, id, false).await? {
        WorkspaceSearch::Found(_) => Ok(()),
        WorkspaceSearch::NotFound => Err(Spec002ApiError::not_found(format!(
            "Agent '{id}' not found"
        ))),
        WorkspaceSearch::Unavailable(u) => Err(WorkspaceUnavailable::many_into_api_error(&u)),
    }
}

async fn start_agent_trial(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<StartTrialRunRequest>,
) -> Result<(StatusCode, Json<StartRunResponse>), Spec002ApiError> {
    let agent_id = AgentId::new(id);
    require_agent(&state, &agent_id).await?;
    if req.brief.trim().is_empty() {
        return Err(field_err("brief", "required", "Trial brief is required"));
    }
    let launch = RunLaunch::Trial {
        agent_id,
        workspace_root: req.workspace_root,
        brief: req.brief,
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(state.run_manager.start_run(launch).await?),
    ))
}

async fn get_trial_run(
    State(state): State<AppState>,
    AxumPath(raw_id): AxumPath<String>,
) -> Result<Json<TrialRunView>, Spec002ApiError> {
    let id = RunId::new(raw_id);
    state
        .run_manager
        .get_trial_run_view(&id)
        .await?
        .map(Json)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Trial run '{id}' not found")))
}

async fn list_agent_trials(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TrialsQuery>,
) -> Result<Json<Vec<TrialRunSummary>>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    require_agent(&state, &agent_id).await?;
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

async fn run_git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, DaemonError> {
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

    let sql = "SELECT t.run_id FROM trial_runs t JOIN runs r ON r.id = t.run_id ORDER BY r.started_at_ms DESC, t.rowid DESC";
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

fn classify_file(path: &Path) -> (AssetKind, &'static str) {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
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

fn extract_value_and_cards(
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
    let is_env = |v: &Value| v.get("type").and_then(Value::as_str) == Some("result");
    let t_json = text.and_then(|s| serde_json::from_str::<Value>(s.trim()).ok());
    let p_json = json.filter(|j| !is_env(j));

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
        OutputKind::Verdict => {
            let v = text
                .map(|s| {
                    t_json
                        .clone()
                        .map_or_else(|| FlowValue::Text(s.to_owned()), FlowValue::Json)
                })
                .or_else(|| {
                    json.filter(|j| !is_env(j) || j.get("verdict").is_some())
                        .cloned()
                        .map(FlowValue::Json)
                });
            (v, Vec::new())
        }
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
    let git = commits
        .zip(clean)
        .map(|(commits_after_start, tree_clean)| GitEvidence {
            commits_after_start,
            tree_clean,
        });

    let mut changed = BTreeSet::new();
    for args in [
        &["diff", "--name-only", "-z", trial.base.as_str()][..],
        &["ls-files", "--others", "--exclude-standard", "-z"],
    ] {
        if let Ok(bytes) = run_git(&trial.repo, args).await {
            for part in bytes.split(|&b| b == 0) {
                if let Ok(rel) = std::str::from_utf8(part)
                    && !rel.trim().is_empty()
                {
                    changed.insert(rel.to_owned());
                }
            }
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
            if let Ok(mut h) = asset_store.put_file(&full, kind, mime, &nid).await {
                h.filename.clone_from(rel);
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
        },
    });
    let _ = db.update_trial_output_check(run_id, &res).await;
}
