//! HTTP routes for local Python custom-program agents (`CustomProgram`).

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use flow_contracts::*;
use flow_engine::custom_program::*;
use flow_harnesses::*;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::*, definition_history::*, definitions::ensure_no_secret, error::Spec002ApiError,
    projects_db::WorkspaceListEntry, projects_routes::*, routes::AppState, workspace_stores::*,
};

pub(crate) fn fve(f: &str, c: &str, m: impl Into<String>) -> FieldValidationError {
    FieldValidationError {
        field: f.into(),
        code: c.into(),
        message: m.into(),
    }
}
pub(crate) fn bad(f: &str, c: &str, m: impl Into<String>) -> Spec002ApiError {
    let msg = m.into();
    Spec002ApiError::unprocessable(msg.clone(), vec![fve(f, c, msg)])
}
pub(crate) fn uv_bin_from_env() -> Option<PathBuf> {
    std::env::var_os("PROMETHEON_UV_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) async fn read_and_hash_py(path: &Path) -> Result<(String, String), Spec002ApiError> {
    let bytes = tokio::fs::read(path).await.map_err(|e| {
        bad(
            "source_path",
            "source_not_found",
            format!("Read failed: {e}"),
        )
    })?;
    let hash = blake3::hash(&bytes).to_hex().to_string();
    let code = String::from_utf8(bytes)
        .map_err(|_| bad("source_path", "invalid_utf8", "File must be UTF-8"))?;
    Ok((code, hash))
}

pub(crate) async fn verify_approved_custom(
    agent: &AgentProfile,
) -> Result<(PathBuf, Option<String>, ParsedPythonAgentDeclaration), Spec002ApiError> {
    let AgentRuntimeConfig::CustomProgram {
        source_path,
        approved_hash,
        enabled,
        model_hint,
        ..
    } = &agent.runtime
    else {
        return Err(bad(
            "runtime.runtime_kind",
            "unsupported_runtime_kind",
            "Not a CustomProgram",
        ));
    };
    let (code, cur) = read_and_hash_py(source_path).await?;
    if !*enabled {
        return Err(bad(
            "runtime.enabled",
            "custom_program_disabled",
            "Agent is disabled",
        ));
    }
    if approved_hash.as_deref() != Some(cur.as_str()) {
        return Err(Spec002ApiError::conflict(
            "File changed on disk since approval",
            vec![fve(
                "approved_hash",
                "hash_mismatch",
                "Re-approve modified file",
            )],
        ));
    }
    let decl = parse_python_agent_declaration(&code)
        .map_err(|m| bad("source_path", "invalid_agent_declaration", m))?;
    Ok((source_path.clone(), model_hint.clone(), decl))
}

pub(crate) struct CustomProfileSpec<'a> {
    pub id: AgentId,
    pub project_id: Option<ProjectId>,
    pub source_path: PathBuf,
    pub code: &'a str,
    pub approved_hash: Option<String>,
    pub enabled: bool,
    pub library_item_id: Option<LibraryItemId>,
    pub entry_rel_path: Option<String>,
    pub ts: i64,
}

pub(crate) fn build_custom_profile(
    spec: CustomProfileSpec<'_>,
) -> Result<AgentProfile, Spec002ApiError> {
    let CustomProfileSpec {
        id,
        project_id,
        source_path,
        code,
        approved_hash,
        enabled,
        library_item_id,
        entry_rel_path,
        ts,
    } = spec;
    let d = parse_python_agent_declaration(code)
        .map_err(|m| bad("source_path", "invalid_agent_declaration", m))?;
    let timeout = NonZeroU32::new(d.timeout_secs.unwrap_or(300).max(1)).unwrap_or(NonZeroU32::MIN);
    let envs = (!d.env_names.is_empty()).then_some(d.env_names);
    let config_file_path = project_id.is_none().then(|| format!("agents/{id}.json"));
    let profile = AgentProfile {
        id,
        project_id,
        name: d.name,
        role: d.role,
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework: Some(detect_python_framework(code).into()),
            enabled,
            library_item_id,
            entry_rel_path,
            declared_env_names: envs.clone(),
            declared_timeout_secs: d.timeout_secs,
            model_hint: d.model_hint,
            declaration_hash: Some(d.declaration_hash),
            declared_inputs: (!d.inputs.is_empty()).then_some(d.inputs),
            declared_outputs: (!d.outputs.is_empty()).then_some(d.outputs),
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: timeout,
            max_turns: None,
            max_consults: None,
        },
        ui_meta: Some(AgentUiMetadata {
            category: AgentCategory::Dev,
            stop_on_repeat: true,
            backing_kind: Some(AgentBackingKind::ConfigFile),
            harness_class: Some("CustomProgram".into()),
            config_file_path,
            env_names: envs,
            ..AgentUiMetadata::default()
        }),
        created_at_utc_ms: ts,
        updated_at_utc_ms: ts,
        loop_guard: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };
    ensure_no_secret(&profile)?;
    Ok(profile)
}

pub(crate) async fn save_custom_agent(
    st: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    profile: &AgentProfile,
    is_update: bool,
) -> Result<AgentProfile, Spec002ApiError> {
    let Some(e) = entry_opt else {
        return Ok(persist_global_custom_program_file_first(
            &st.db,
            &st.data_dir,
            profile,
            is_update,
            None,
        )
        .await?
        .0);
    };
    let store = open_project_store_for_write(st, &e.root_path).await?;
    let saved = if is_update {
        store.db().update_agent(profile).await?.ok_or_else(|| {
            Spec002ApiError::not_found(format!("Agent '{}' not found", profile.id))
        })?
    } else {
        store.db().create_agent(profile).await?
    };
    let val = export_custom_program_config_file(&saved).map_or_else(
        || serde_json::to_value(&saved),
        |c| serde_json::to_value(&c),
    );
    let _ = record_version_best_effort(
        agent_history_dir_for(&st.data_dir, Some(e), &saved.id),
        val,
        None,
    )
    .await;
    Ok(saved)
}

async fn load_custom_ro(st: &AppState, id: &AgentId) -> Result<AgentProfile, Spec002ApiError> {
    match find_agent_location(st, id, false).await? {
        WorkspaceSearch::Found((_, a)) => Ok(a),
        WorkspaceSearch::NotFound => Err(Spec002ApiError::not_found(format!(
            "Agent '{id}' not found"
        ))),
        WorkspaceSearch::Unavailable(u) => Err(WorkspaceUnavailable::many_into_api_error(&u)),
    }
}

async fn import_custom_agent(
    State(st): State<AppState>,
    Json(req): Json<ImportCustomAgentRequest>,
) -> Result<(StatusCode, Json<AgentProfile>), Spec002ApiError> {
    ensure_no_secret(&req)?;
    let sp = |c, m: &str| bad("source_path", c, m);
    let trimmed = req.source_path.trim();
    if trimmed.is_empty() {
        return Err(sp("required", "source_path required"));
    }
    let raw = Path::new(trimmed);
    if raw.extension().and_then(|e| e.to_str()) != Some("py") {
        return Err(sp("invalid_extension", "Must be .py"));
    }
    let path = tokio::fs::canonicalize(raw)
        .await
        .map_err(|e| bad("source_path", "source_not_found", format!("{e}")))?;
    if !tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file()) {
        return Err(sp("not_a_file", "Not a file"));
    }
    let canon_data = tokio::fs::canonicalize(&st.data_dir)
        .await
        .unwrap_or_else(|_| st.data_dir.clone());
    if path.starts_with(&canon_data) || raw.starts_with(&st.data_dir) {
        return Err(sp(
            "forbidden_data_dir_path",
            "Path cannot be inside FLOW_DATA_DIR",
        ));
    }
    let (code, hash) = read_and_hash_py(&path).await?;
    let _guard = lock_definition_writes().await;
    let entry = match &req.project_id {
        Some(pid) => Some(
            st.db
                .get_workspace(pid)
                .await?
                .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{pid}' not found")))?,
        ),
        None => None,
    };
    let profile = build_custom_profile(CustomProfileSpec {
        id: AgentId::generate(),
        project_id: req.project_id,
        source_path: path,
        code: &code,
        approved_hash: Some(hash),
        enabled: true,
        library_item_id: req.library_item_id,
        entry_rel_path: None,
        ts: now_utc_ms(),
    })?;
    Ok((
        StatusCode::CREATED,
        Json(save_custom_agent(&st, entry.as_ref(), &profile, false).await?),
    ))
}

async fn get_custom_agent_code(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<CustomAgentCodeResponse>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let agent = load_custom_ro(&st, &agent_id).await?;
    let AgentRuntimeConfig::CustomProgram {
        source_path,
        approved_hash,
        recognized_framework,
        declared_env_names,
        ..
    } = agent.runtime
    else {
        return Err(bad(
            "runtime.runtime_kind",
            "unsupported_runtime_kind",
            "Not a CustomProgram",
        ));
    };
    let (source_code, current_hash) = read_and_hash_py(&source_path).await?;
    let hash_matches = approved_hash.as_deref() == Some(current_hash.as_str());
    let env_present: BTreeMap<_, _> = declared_env_names
        .into_iter()
        .flatten()
        .filter(|n| is_valid_env_var_name(n))
        .map(|n| {
            let ok = std::env::var_os(&n).is_some();
            (n, ok)
        })
        .collect();
    Ok(Json(CustomAgentCodeResponse {
        agent_id,
        source_path: source_path.to_string_lossy().into_owned(),
        source_code,
        current_hash,
        approved_hash,
        hash_matches,
        env_present,
        recognized_framework,
    }))
}

async fn enable_custom_agent(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<EnableCustomAgentRequest>,
) -> Result<Json<AgentProfile>, Spec002ApiError> {
    ensure_no_secret(&req)?;
    let _guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let (entry_opt, mut existing) = find_agent_location(&st, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let AgentRuntimeConfig::CustomProgram {
        source_path,
        library_item_id,
        entry_rel_path,
        ..
    } = existing.runtime.clone()
    else {
        return Err(bad(
            "runtime.runtime_kind",
            "unsupported_runtime_kind",
            "Not a CustomProgram",
        ));
    };
    let (code, cur) = read_and_hash_py(&source_path).await?;
    if req.enabled {
        if req.approved_hash != cur {
            return Err(Spec002ApiError::conflict(
                "File changed on disk",
                vec![fve(
                    "approved_hash",
                    "hash_mismatch",
                    format!("Expected '{cur}'"),
                )],
            ));
        }
        let r = build_custom_profile(CustomProfileSpec {
            id: existing.id.clone(),
            project_id: existing.project_id.clone(),
            source_path,
            code: &code,
            approved_hash: Some(cur),
            enabled: true,
            library_item_id,
            entry_rel_path,
            ts: existing.created_at_utc_ms,
        })?;
        (
            existing.name,
            existing.role,
            existing.runtime,
            existing.budgets,
        ) = (r.name, r.role, r.runtime, r.budgets);
        if let (Some(u), Some(nu)) = (&mut existing.ui_meta, r.ui_meta) {
            u.env_names = nu.env_names;
        }
    } else if let AgentRuntimeConfig::CustomProgram {
        ref mut enabled, ..
    } = existing.runtime
    {
        *enabled = false;
    }
    existing.updated_at_utc_ms = now_utc_ms().max(existing.created_at_utc_ms.saturating_add(1));
    Ok(Json(
        save_custom_agent(&st, entry_opt.as_ref(), &existing, true).await?,
    ))
}

async fn prepare_custom_agent(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<PrepareCustomAgentResponse>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let agent = load_custom_ro(&st, &agent_id).await?;
    let (source_path, _, _) = verify_approved_custom(&agent).await?;
    let uv_bin = uv_bin_from_env();
    let ver = Command::new(uv_bin.as_deref().unwrap_or_else(|| Path::new("uv")))
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let uv_version = tokio::time::timeout(Duration::from_secs(5), ver)
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "uv".into());
    let started = Instant::now();
    let report = prepare_custom_program(
        uv_bin.as_deref(),
        &source_path,
        DEFAULT_PREPARE_TIMEOUT,
        CancellationToken::new(),
    )
    .await
    .map_err(|e| match e {
        CustomProgramError::SourceNotFound { .. }
        | CustomProgramError::InvalidSourcePath { .. }
        | CustomProgramError::Spawn { .. } => bad("source_path", "prepare_failed", e.to_string()),
        CustomProgramError::Cancelled
        | CustomProgramError::InvalidEnvVarName { .. }
        | CustomProgramError::SerializePayload(_)
        | CustomProgramError::ProcessGuard(_)
        | CustomProgramError::Io(_) => Spec002ApiError::internal(e.to_string()),
    })?;
    Ok(Json(PrepareCustomAgentResponse {
        agent_id,
        uv_version,
        exit_code: report.exit_code.unwrap_or(-1),
        stdout: String::new(),
        stderr: report.stderr,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }))
}

async fn get_factory_agent_helper() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/x-python; charset=utf-8")],
        FACTORY_AGENT_PY,
    )
}

pub fn custom_agents_router() -> Router<AppState> {
    Router::new()
        .route("/agents/custom", post(import_custom_agent))
        .route(
            "/agents/custom/helper/factory_agent.py",
            get(get_factory_agent_helper),
        )
        .route("/agents/{id}/code", get(get_custom_agent_code))
        .route("/agents/{id}/enable", post(enable_custom_agent))
        .route("/agents/{id}/prepare", post(prepare_custom_agent))
}
