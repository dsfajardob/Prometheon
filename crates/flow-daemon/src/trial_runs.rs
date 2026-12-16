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
    AgentId, AgentNotRunnableReason, AgentProfile, AssetKind, AssetStore, ContractError,
    FieldValidationError, FlowValue, GitEvidence, HarnessOverview, NodeId, OutputCheckContext,
    OutputCheckResult, OutputContract, OutputEvidence, OutputKind, PortId, RunId, StartRunResponse,
    StartTrialRunRequest, StructuredCardDraft, TrialRunSummary, TrialRunView, ValidationError,
    WorkspacePaths, is_safe_relative_path, ports,
};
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

pub(crate) const MAX_RETAINED_TRIAL_REPOS: usize = 10;
const TRIAL_GIT_TIMEOUT: Duration = Duration::from_secs(10);
const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

#[derive(Debug, Default, Deserialize)]
struct ListAgentTrialsQuery {
    #[serde(default)]
    workspace_root: Option<PathBuf>,
}

pub fn trial_router() -> Router<AppState> {
    Router::new()
        .route("/agents/{id}/test", post(start_agent_trial))
        .route("/agents/{id}/trials", get(list_agent_trials))
        .route("/trials/{run_id}", get(get_trial_run))
}

fn field_err(field: &str, code: &str, msg: impl Into<String>) -> Spec002ApiError {
    let message = msg.into();
    let f = FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::unprocessable(message, vec![f])
}

pub(crate) fn empty_trial_brief_error() -> Spec002ApiError {
    field_err("brief", "required", "Provide a non-empty trial brief")
}

async fn require_agent(state: &AppState, agent_id: &AgentId) -> Result<(), Spec002ApiError> {
    match find_agent_location(state, agent_id, false).await? {
        WorkspaceSearch::Found(_) => Ok(()),
        WorkspaceSearch::NotFound => Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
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
        return Err(empty_trial_brief_error());
    }
    let res = state
        .run_manager
        .start_run(RunLaunch::Trial {
            agent_id,
            workspace_root: req.workspace_root,
            brief: req.brief,
        })
        .await?;
    Ok((StatusCode::ACCEPTED, Json(res)))
}

async fn get_trial_run(
    State(state): State<AppState>,
    AxumPath(raw_id): AxumPath<String>,
) -> Result<Json<TrialRunView>, Spec002ApiError> {
    let run_id = RunId::new(raw_id);
    let view = state
        .run_manager
        .get_trial_run_view(&run_id)
        .await?
        .ok_or_else(|| Spec002ApiError::not_found(format!("Trial run '{run_id}' not found")))?;
    Ok(Json(view))
}

async fn list_agent_trials(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<ListAgentTrialsQuery>,
) -> Result<Json<Vec<TrialRunSummary>>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    require_agent(&state, &agent_id).await?;
    let raw = q.workspace_root.ok_or_else(|| {
        field_err(
            "workspace_root",
            "required",
            "Query parameter 'workspace_root' is required",
        )
    })?;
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

pub(crate) fn map_trial_bind_errors(
    errors: Vec<ValidationError>,
    agents: &BTreeMap<AgentId, AgentProfile>,
    harnesses: &[HarnessOverview],
) -> StartRunError {
    let mut fields = Vec::with_capacity(errors.len());
    for err in errors {
        let (field, code, message) = match err {
            ValidationError::UnknownAgent { agent_id, .. } => {
                return DaemonError::NotFound(format!("Agent '{agent_id}' not found")).into();
            }
            ValidationError::AgentNotRunnable {
                agent_id, reason, ..
            } => match reason {
                AgentNotRunnableReason::HarnessNotInstalled { harness_id } => {
                    let name = agents.get(&agent_id).map_or(agent_id.as_str(), |a| &a.name);
                    let (disp, bin) = harnesses
                        .iter()
                        .find(|h| h.descriptor.harness_id == harness_id)
                        .map_or((harness_id.as_str(), harness_id.as_str()), |h| {
                            (&h.descriptor.display_name, &h.descriptor.binary_name)
                        });
                    (
                        "runtime.provider",
                        "provider_not_installed",
                        format!(
                            "Agent '{name}' requires CLI provider '{disp}' ({bin}) which is not installed"
                        ),
                    )
                }
                AgentNotRunnableReason::UnknownHarness { harness_id } => (
                    "runtime.provider",
                    "unknown_harness",
                    format!("Agent '{agent_id}' references unknown CLI harness '{harness_id}'"),
                ),
                AgentNotRunnableReason::CustomProgram => (
                    "runtime",
                    "unsupported_runtime_kind",
                    "CustomProgram execution is not supported in trials".to_owned(),
                ),
            },
            ValidationError::AgentNotChosen { .. }
            | ValidationError::DuplicateNodeId { .. }
            | ValidationError::DuplicateEdgeId { .. }
            | ValidationError::MissingNode { .. }
            | ValidationError::MissingPort { .. }
            | ValidationError::IncompatiblePortTypes { .. }
            | ValidationError::InvalidLoopBackTarget { .. }
            | ValidationError::InvalidEndConnection { .. }
            | ValidationError::UnguardedCycle { .. }
            | ValidationError::RawCommandNode { .. }
            | ValidationError::InvalidOutputGlob { .. } => {
                ("flow", "validation_failed", format!("{err:?}"))
            }
        };
        fields.push(FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        });
    }
    let detail = fields
        .first()
        .map_or_else(|| "Trial is not ready".to_owned(), |f| f.message.clone());
    StartRunError::Spec002(Spec002ApiError::unprocessable(detail, fields))
}

async fn run_git<I, S>(cwd: &Path, args: I) -> Result<Vec<u8>, DaemonError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    let out = tokio::time::timeout(TRIAL_GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| DaemonError::Contract(ContractError::Git("git timed out".to_owned())))?
        .map_err(|e| DaemonError::Contract(ContractError::Git(format!("git spawn: {e}"))))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(DaemonError::Contract(ContractError::Git(
            msg.trim().to_owned(),
        )));
    }
    Ok(out.stdout)
}

pub(crate) async fn init_trial_scratch_repo(repo_dir: &Path) -> Result<String, DaemonError> {
    tokio::fs::create_dir_all(repo_dir).await?;
    for args in [
        &["init"][..],
        &["config", "--local", "user.name", "Prometheon Trial"],
        &["config", "--local", "user.email", "trial@prometheon.local"],
        &["config", "--local", "commit.gpgsign", "false"],
        &[
            "commit",
            "--allow-empty",
            "--no-verify",
            "-m",
            "trial initial commit",
        ],
    ] {
        run_git(repo_dir, args).await?;
    }
    Ok(
        String::from_utf8_lossy(&run_git(repo_dir, ["rev-parse", "HEAD"]).await?)
            .trim()
            .to_owned(),
    )
}

pub(crate) async fn prune_old_trial_repos(workspace: &WorkspacePaths, db: &WorkspaceDb) {
    let Ok(ids) = db.list_trial_run_ids_newest_first().await else {
        return;
    };
    let root = workspace.root.join("trials");
    for old_id in ids.into_iter().skip(MAX_RETAINED_TRIAL_REPOS) {
        if let Some(dir) = workspace
            .trial_repo(&old_id)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            && dir != root
        {
            let _ = tokio::fs::remove_dir_all(&dir).await;
        }
    }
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
        Some("mp4") => (AssetKind::Video, "video/mp4"),
        Some("webm") => (AssetKind::Video, "video/webm"),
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
    let text = match outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT)) {
        Some(FlowValue::Text(s)) if !s.trim().is_empty() => Some(s.as_str()),
        Some(_) | None => None,
    };
    let json = match outputs.get(&PortId::from(ports::HARNESS_OUT_RESULT)) {
        Some(FlowValue::Json(v)) => Some(v),
        Some(_) | None => None,
    };
    let is_env = |v: &Value| v.get("type").and_then(Value::as_str) == Some("result");
    let text_json = text.and_then(|s| serde_json::from_str::<Value>(s.trim()).ok());
    let plain_json = json.filter(|j| !is_env(j));

    match kind {
        OutputKind::Any | OutputKind::Code | OutputKind::Text => {
            (text.map(|s| FlowValue::Text(s.to_owned())), Vec::new())
        }
        OutputKind::Asset => (
            outputs
                .get(&PortId::from(ports::HARNESS_OUT_ASSET))
                .cloned(),
            Vec::new(),
        ),
        OutputKind::Data => (
            text_json
                .or_else(|| json.and_then(|j| j.get("data")).cloned())
                .or_else(|| plain_json.cloned())
                .map(FlowValue::Json)
                .or_else(|| text.map(|s| FlowValue::Text(s.to_owned()))),
            Vec::new(),
        ),
        OutputKind::Verdict => (
            if let Some(s) = text {
                Some(text_json.map_or_else(|| FlowValue::Text(s.to_owned()), FlowValue::Json))
            } else {
                json.filter(|j| !is_env(j) || j.get("verdict").is_some())
                    .cloned()
                    .map(FlowValue::Json)
            },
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
            let cards = text_json
                .as_ref()
                .and_then(as_cards)
                .or_else(|| json.and_then(as_cards));
            (
                plain_json.cloned().map(FlowValue::Json),
                cards.unwrap_or_default(),
            )
        }
    }
}

pub(crate) async fn evaluate_trial_output_check(
    trial_repo: &Path,
    initial_commit: &str,
    contract: &OutputContract,
    node_id: &NodeId,
    outputs: &BTreeMap<PortId, FlowValue>,
    asset_store: &dyn AssetStore,
) -> OutputCheckResult {
    let commits = run_git(
        trial_repo,
        ["rev-list", "--count", &format!("{initial_commit}..HEAD")],
    )
    .await
    .ok()
    .and_then(|b| String::from_utf8_lossy(&b).trim().parse::<u32>().ok());
    let clean = run_git(
        trial_repo,
        ["status", "--porcelain", "-z", "--untracked-files=all"],
    )
    .await
    .ok()
    .map(|b| b.is_empty());
    let git = commits
        .zip(clean)
        .map(|(commits_after_start, tree_clean)| GitEvidence {
            commits_after_start,
            tree_clean,
        });

    let mut changed_set = BTreeSet::new();
    for args in [
        &["diff", "--name-only", "-z", initial_commit][..],
        &["ls-files", "--others", "--exclude-standard", "-z"],
    ] {
        if let Ok(bytes) = run_git(trial_repo, args).await {
            for part in bytes.split(|&b| b == 0) {
                if let Ok(rel) = std::str::from_utf8(part)
                    && !rel.trim().is_empty()
                {
                    changed_set.insert(rel.to_owned());
                }
            }
        }
    }
    let changed_files: Vec<String> = changed_set.into_iter().collect();

    let mut assets = Vec::new();
    for rel in changed_files.iter().take(64) {
        let full = trial_repo.join(rel);
        if is_safe_relative_path(rel)
            && tokio::fs::symlink_metadata(&full)
                .await
                .is_ok_and(|m| m.file_type().is_file())
        {
            let (kind, mime) = classify_file(&full);
            if let Ok(mut h) = asset_store.put_file(&full, kind, mime, node_id).await {
                h.filename.clone_from(rel);
                assets.push(h);
            }
        }
    }

    let (value, card_drafts) = extract_value_and_cards(contract.kind(), outputs);
    flow_engine::output_check_for(contract.kind()).check(&OutputCheckContext {
        contract: contract.clone(),
        value,
        evidence: OutputEvidence {
            changed_files,
            check_command: None,
            assets,
            card_drafts,
            git,
        },
    })
}
