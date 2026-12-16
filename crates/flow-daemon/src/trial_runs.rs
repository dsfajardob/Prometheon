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
const MAX_CAPTURED_TRIAL_ASSETS: usize = 64;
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

fn field_error(field: &str, code: &str, message: impl Into<String>) -> Spec002ApiError {
    let msg = message.into();
    let err = FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: msg.clone(),
    };
    Spec002ApiError::unprocessable(msg, vec![err])
}

pub(crate) fn empty_trial_brief_error() -> Spec002ApiError {
    field_error("brief", "required", "Provide a non-empty trial brief")
}

async fn require_agent(state: &AppState, agent_id: &AgentId) -> Result<(), Spec002ApiError> {
    match find_agent_location(state, agent_id, false).await? {
        WorkspaceSearch::Found(_) => Ok(()),
        WorkspaceSearch::NotFound => Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        ))),
        WorkspaceSearch::Unavailable(items) => {
            Err(WorkspaceUnavailable::many_into_api_error(&items))
        }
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
    let response = state
        .run_manager
        .start_run(RunLaunch::Trial {
            agent_id,
            workspace_root: req.workspace_root,
            brief: req.brief,
        })
        .await?;
    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn get_trial_run(
    State(state): State<AppState>,
    AxumPath(raw_run_id): AxumPath<String>,
) -> Result<Json<TrialRunView>, Spec002ApiError> {
    let run_id = RunId::new(raw_run_id);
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
    Query(query): Query<ListAgentTrialsQuery>,
) -> Result<Json<Vec<TrialRunSummary>>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    require_agent(&state, &agent_id).await?;
    let raw_root = query.workspace_root.ok_or_else(|| {
        field_error(
            "workspace_root",
            "required",
            "Query parameter 'workspace_root' is required",
        )
    })?;
    let validated = validate_workspace_dir(&raw_root, state.workspaces.data_dir())
        .await
        .map_err(|err| field_error("workspace_root", "invalid_directory", err.to_string()))?;

    match state.workspaces.lookup(&validated.workspace_root).await? {
        WorkspaceLookup::Open(store) => {
            Ok(Json(store.db().list_agent_trial_runs(&agent_id).await?))
        }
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
    if let Some(id) = errors.iter().find_map(|e| match e {
        ValidationError::UnknownAgent { agent_id, .. } => Some(agent_id),
        ValidationError::AgentNotChosen { .. }
        | ValidationError::AgentNotRunnable { .. }
        | ValidationError::DuplicateNodeId { .. }
        | ValidationError::DuplicateEdgeId { .. }
        | ValidationError::MissingNode { .. }
        | ValidationError::MissingPort { .. }
        | ValidationError::IncompatiblePortTypes { .. }
        | ValidationError::InvalidLoopBackTarget { .. }
        | ValidationError::InvalidEndConnection { .. }
        | ValidationError::UnguardedCycle { .. }
        | ValidationError::RawCommandNode { .. }
        | ValidationError::InvalidOutputGlob { .. } => None,
    }) {
        return DaemonError::NotFound(format!("Agent '{id}' not found")).into();
    }
    let fields: Vec<FieldValidationError> = errors
        .into_iter()
        .map(|err| {
            let (field, code, message) = match err {
                ValidationError::AgentNotRunnable {
                    agent_id, reason, ..
                } => match reason {
                    AgentNotRunnableReason::HarnessNotInstalled { harness_id } => {
                        let name = agents
                            .get(&agent_id)
                            .map_or(agent_id.as_str(), |a| a.name.as_str());
                        let (disp, bin) = harnesses
                            .iter()
                            .find(|h| h.descriptor.harness_id == harness_id)
                            .map_or((harness_id.as_str(), harness_id.as_str()), |h| {
                                (
                                    h.descriptor.display_name.as_str(),
                                    h.descriptor.binary_name.as_str(),
                                )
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
                | ValidationError::UnknownAgent { .. }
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
            FieldValidationError {
                field: field.to_owned(),
                code: code.to_owned(),
                message,
            }
        })
        .collect();
    let detail = fields.first().map_or_else(
        || "Trial agent is not ready".to_owned(),
        |f| f.message.clone(),
    );
    StartRunError::Spec002(Spec002ApiError::unprocessable(detail, fields))
}

async fn run_trial_git<I, S>(cwd: &Path, args: I) -> Result<Vec<u8>, DaemonError>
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
        .map_err(|e| DaemonError::Contract(ContractError::Git(format!("git spawn failed: {e}"))))?;
    if !out.status.success() {
        return Err(DaemonError::Contract(ContractError::Git(format!(
            "git failed in '{}': {}",
            cwd.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))));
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
        run_trial_git(repo_dir, args).await?;
    }
    let sha = String::from_utf8_lossy(&run_trial_git(repo_dir, ["rev-parse", "HEAD"]).await?)
        .trim()
        .to_owned();
    if sha.is_empty() {
        return Err(DaemonError::Contract(ContractError::Git(
            "empty trial initial HEAD".to_owned(),
        )));
    }
    Ok(sha)
}

pub(crate) async fn prune_old_trial_repos(workspace: &WorkspacePaths, db: &WorkspaceDb) {
    let Ok(ids) = db.list_trial_run_ids_newest_first().await else {
        return;
    };
    let trials_root = workspace.root.join("trials");
    for old_id in ids.into_iter().skip(MAX_RETAINED_TRIAL_REPOS) {
        if let Some(dir) = workspace
            .trial_repo(&old_id)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            && dir != trials_root
        {
            let _ = tokio::fs::remove_dir_all(&dir).await;
        }
    }
}

fn classify_trial_file(path: &Path) -> (AssetKind, &'static str) {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => (AssetKind::Image, "image/png"),
        Some("jpg" | "jpeg") => (AssetKind::Image, "image/jpeg"),
        Some("webp") => (AssetKind::Image, "image/webp"),
        Some("svg") => (AssetKind::Image, "image/svg+xml"),
        Some("gif") => (AssetKind::Image, "image/gif"),
        Some("mp4") => (AssetKind::Video, "video/mp4"),
        Some("webm") => (AssetKind::Video, "video/webm"),
        Some("md") => (AssetKind::Text, "text/markdown"),
        Some("txt" | "csv" | "html" | "htm") => (AssetKind::Text, "text/plain"),
        Some("json") => (AssetKind::Code, "application/json"),
        Some("rs" | "ts" | "tsx" | "js" | "py" | "toml" | "yaml" | "yml") => {
            (AssetKind::Code, "text/plain")
        }
        Some(_) | None => (AssetKind::Binary, "application/octet-stream"),
    }
}

fn is_result_envelope(val: &Value) -> bool {
    val.as_object()
        .and_then(|m| m.get("type"))
        .and_then(Value::as_str)
        == Some("result")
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
    let text_json = text.and_then(|s| serde_json::from_str::<Value>(s.trim()).ok());
    let non_env_json = json.filter(|j| !is_result_envelope(j));

    match kind {
        OutputKind::Any | OutputKind::Code => (
            text.map(|s| FlowValue::Text(s.to_owned())).or_else(|| {
                outputs
                    .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE))
                    .cloned()
            }),
            Vec::new(),
        ),
        OutputKind::Text => (text.map(|s| FlowValue::Text(s.to_owned())), Vec::new()),
        OutputKind::Asset => (
            outputs
                .get(&PortId::from(ports::HARNESS_OUT_ASSET))
                .cloned(),
            Vec::new(),
        ),
        OutputKind::Data => (
            text_json
                .or_else(|| {
                    json.and_then(Value::as_object)
                        .and_then(|m| m.get("data"))
                        .cloned()
                })
                .or_else(|| non_env_json.cloned())
                .map(FlowValue::Json)
                .or_else(|| text.map(|s| FlowValue::Text(s.to_owned()))),
            Vec::new(),
        ),
        OutputKind::Verdict => (
            if let Some(s) = text {
                Some(text_json.map_or_else(|| FlowValue::Text(s.to_owned()), FlowValue::Json))
            } else {
                json.filter(|j| {
                    !is_result_envelope(j)
                        || j.as_object().is_some_and(|m| m.contains_key("verdict"))
                })
                .cloned()
                .map(FlowValue::Json)
            },
            Vec::new(),
        ),
        OutputKind::Cards => {
            let cards_of = |v: &Value| {
                serde_json::from_value::<Vec<StructuredCardDraft>>(v.clone())
                    .ok()
                    .or_else(|| {
                        v.as_object()
                            .and_then(|m| m.get("cards"))
                            .and_then(|c| serde_json::from_value(c.clone()).ok())
                    })
            };
            let cards = text_json
                .as_ref()
                .and_then(cards_of)
                .or_else(|| json.and_then(cards_of))
                .unwrap_or_default();
            (non_env_json.cloned().map(FlowValue::Json), cards)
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
    let commits = run_trial_git(
        trial_repo,
        ["rev-list", "--count", &format!("{initial_commit}..HEAD")],
    )
    .await
    .ok()
    .and_then(|b| String::from_utf8_lossy(&b).trim().parse::<u32>().ok());
    let clean = run_trial_git(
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
        if let Ok(bytes) = run_trial_git(trial_repo, args).await {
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
    let mut seen = BTreeSet::new();
    if let Some(FlowValue::Asset(handle)) = outputs.get(&PortId::from(ports::HARNESS_OUT_ASSET)) {
        seen.insert(handle.filename.clone());
        assets.push(handle.clone());
    }
    for rel in changed_files.iter().take(MAX_CAPTURED_TRIAL_ASSETS) {
        let full = trial_repo.join(rel);
        if is_safe_relative_path(rel)
            && !seen.contains(rel)
            && tokio::fs::symlink_metadata(&full)
                .await
                .is_ok_and(|m| m.file_type().is_file())
        {
            let (kind, mime) = classify_trial_file(&full);
            if let Ok(mut handle) = asset_store.put_file(&full, kind, mime, node_id).await {
                handle.filename.clone_from(rel);
                assets.push(handle);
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
