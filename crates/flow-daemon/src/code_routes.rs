//! HTTP routes for `NodeKind::Code` test-runs and import-review approval (`CODE-03`).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path as AxumPath, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::{
    CodeLanguage, CodeNodeStdinPayload, CodeNodeTestRunResponse, CodeProgramDef, EnvScope, FlowId,
    FlowValue, NodeId, NodeKind, OutputKind, PortId, ProjectEnvPolicy, RunId, StepId,
    VersionedEntityKind, ports, projects_agents::DataFieldDef,
};
use flow_engine::{
    authored_graph,
    code_program::{
        CodeHostOs, code_command_line, code_input_env, inline_script_extension,
        is_code_input_env_name,
    },
    custom_program::is_valid_env_var_name,
};
use flow_harnesses::DEFAULT_GRACE_PERIOD_MS;
use serde::{Deserialize, Serialize};

use crate::{
    code_executor::{
        ProgramStart, RunWatch, build_cmd, parse_and_check_code_output, prepare_program,
        run_program, runtime_env_names,
    },
    definition_history::{
        check_if_match_response, etag_header, flow_history_dir, lock_definition_writes,
        map_path_err,
    },
    definitions::ensure_no_secret,
    env_policy::{EnvFor, process_env, workspace_process_env},
    error::DaemonError,
    flow_configs::{persist_flow_file_first, validate_flow_for_write, validate_safe_flow_id},
    routes::AppState,
};

const DEFAULT_CODE_TIMEOUT_SECS: u32 = 300;
const MAX_CODE_TIMEOUT_SECS: u32 = 600;

fn clamp_code_timeout_secs(timeout_secs: u32) -> Result<u32, DaemonError> {
    if timeout_secs == 0 {
        return Err(DaemonError::Unprocessable(
            "timeout_secs must be > 0".to_owned(),
        ));
    }
    Ok(timeout_secs.clamp(1, MAX_CODE_TIMEOUT_SECS))
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct PartialTestRunRequest {
    #[serde(default)]
    workspace_root: Option<PathBuf>,
    #[serde(default)]
    language: Option<CodeLanguage>,
    #[serde(default)]
    script: Option<String>,
    #[serde(default)]
    output_kind: Option<OutputKind>,
    #[serde(default)]
    writes_code: Option<bool>,
    #[serde(default)]
    timeout_secs: Option<u32>,
    #[serde(default)]
    env_names: Option<Vec<String>>,
    #[serde(default)]
    inputs: Option<BTreeMap<PortId, FlowValue>>,
    #[serde(default)]
    data_fields: Option<Vec<DataFieldDef>>,
    #[serde(default)]
    program: Option<CodeProgramDef>,
}

struct StoredCodeDefaults {
    label: String,
    language: CodeLanguage,
    script: String,
    output_kind: OutputKind,
    writes_code: bool,
    timeout_secs: u32,
    env_names: Vec<String>,
    data_fields: Option<Vec<DataFieldDef>>,
    program: Option<CodeProgramDef>,
    step_id: Option<StepId>,
}

struct ResolvedTestRun {
    workspace_root: Option<PathBuf>,
    label: String,
    language: CodeLanguage,
    script: String,
    output_kind: OutputKind,
    timeout_secs: u32,
    env_names: Vec<String>,
    inputs: BTreeMap<PortId, FlowValue>,
    data_fields: Option<Vec<DataFieldDef>>,
    program: Option<CodeProgramDef>,
    step_id: Option<StepId>,
}

struct EphemeralTempDir(Option<PathBuf>);

impl EphemeralTempDir {
    async fn create() -> std::io::Result<Self> {
        let base = std::env::temp_dir();
        tokio::fs::create_dir_all(&base).await?;
        let dir = base.join(format!("prometheon-code-test-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir(&dir).await?;
        Ok(Self(Some(dir)))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    async fn cleanup(mut self) {
        if let Some(dir) = self.0.take() {
            let _ = tokio::fs::remove_dir_all(dir).await;
        }
    }
}

impl Drop for EphemeralTempDir {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                drop(handle.spawn_blocking(move || {
                    let _ = std::fs::remove_dir_all(dir);
                }));
            } else {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

/// Sub-router for `NodeKind::Code` test-run and review approval endpoints (nested under `/api`).
pub fn code_routes_router() -> Router<AppState> {
    Router::new()
        .route(
            "/flows/{id}/nodes/{node_id}/test-run",
            post(test_run_code_node),
        )
        .route(
            "/flows/{id}/nodes/{node_id}/review-code",
            post(review_code_node),
        )
}

fn uv_bin_from_env() -> PathBuf {
    std::env::var_os("FLOW_UV_BIN")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("PROMETHEON_UV_BIN").filter(|v| !v.is_empty()))
        .map_or_else(|| PathBuf::from("uv"), PathBuf::from)
}

fn map_safe_id_err(err: std::io::Error) -> DaemonError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        DaemonError::BadRequest(err.to_string())
    } else {
        DaemonError::Io(err)
    }
}

fn non_empty_path_ids(id: String, node_id: String) -> Result<(FlowId, NodeId), DaemonError> {
    if id.trim().is_empty() {
        return Err(DaemonError::BadRequest(
            "flow id path parameter must not be empty".to_owned(),
        ));
    }
    if node_id.trim().is_empty() {
        return Err(DaemonError::BadRequest(
            "node id path parameter must not be empty".to_owned(),
        ));
    }
    Ok((FlowId::new(id), NodeId::new(node_id)))
}

/// A test run that did not get to its program's output.
fn refused_run(
    duration_ms: u64,
    stdout: String,
    stderr: String,
    error: String,
) -> CodeNodeTestRunResponse {
    CodeNodeTestRunResponse {
        ok: false,
        exit_code: None,
        timed_out: false,
        duration_ms,
        parsed_output: None,
        brief: None,
        stdout,
        stderr,
        error: Some(error),
    }
}

async fn test_run_code_node(
    State(state): State<AppState>,
    AxumPath((id, raw_node_id)): AxumPath<(String, String)>,
    body: Bytes,
) -> Result<Json<CodeNodeTestRunResponse>, DaemonError> {
    let (flow_id, node_id) = non_empty_path_ids(id, raw_node_id)?;
    let Some(flow) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };

    let stored = match flow.nodes.iter().find(|n| n.id == node_id) {
        Some(node) => match &node.kind {
            NodeKind::Code {
                language,
                script,
                output_kind,
                writes_code,
                timeout_secs,
                env_names,
                reviewed: _,
                data_fields,
                program,
            } => Some(StoredCodeDefaults {
                label: node.label.clone(),
                language: *language,
                script: script.clone(),
                output_kind: *output_kind,
                writes_code: *writes_code,
                timeout_secs: *timeout_secs,
                env_names: env_names.clone(),
                data_fields: data_fields.clone(),
                program: program.clone(),
                step_id: node.ui_meta.as_ref().and_then(|m| m.turn_id.clone()),
            }),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {
                return Err(DaemonError::BadRequest(format!(
                    "node '{node_id}' is not a Code node"
                )));
            }
        },
        None => None,
    };

    let override_req = if body.iter().all(u8::is_ascii_whitespace) {
        PartialTestRunRequest::default()
    } else {
        serde_json::from_slice::<PartialTestRunRequest>(&body).map_err(|err| {
            DaemonError::BadRequest(format!("invalid CodeNodeTestRunRequest payload: {err}"))
        })?
    };

    let flow_ws_root = flow.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Input {
            value: FlowValue::Workspace(snap),
        } if !snap.repo_root.as_os_str().is_empty() => Some(snap.repo_root.clone()),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => None,
    });

    let resolved = resolve_test_run(&flow_id, &node_id, stored, flow_ws_root, override_req)?;
    let scanned = (
        &resolved.script,
        &resolved.inputs,
        &resolved.data_fields,
        &resolved.program,
    );
    ensure_no_secret(&scanned)?;
    let effective_timeout_secs = clamp_code_timeout_secs(resolved.timeout_secs)?;
    if let Some(bad) = (resolved.env_names.iter())
        .find(|name| !is_valid_env_var_name(name) || is_code_input_env_name(name))
    {
        return Err(DaemonError::Unprocessable(format!(
            "invalid env var '{bad}'"
        )));
    }
    let root = (resolved.workspace_root.as_deref()).filter(|p| !p.as_os_str().is_empty());
    // A project file is read from the project folder itself, never from the app's own folder.
    let wants_file = (resolved.program.as_ref()).is_some_and(|p| p.file.is_some());
    if wants_file && !root.is_some_and(|r| r.is_absolute() && r.is_dir()) {
        return Err(DaemonError::Unprocessable(
            "A test run of a project file needs the project's folder (workspace_root)".to_owned(),
        ));
    }
    let Some(loose_cli) = state.emergency_stop.loose_clis().start() else {
        return Err(DaemonError::Conflict {
            message: "An emergency stop is under way; nothing new starts".to_owned(),
            current_version: 0,
        });
    };
    let cancel_token = loose_cli.token();

    // As in a run: its basics and what it declares, through the run environment filter, under
    // the rules of the workspace it names (else the default rules).
    let inherits: Vec<String> = runtime_env_names()
        .chain(resolved.env_names.iter().cloned())
        .collect();
    let node = EnvFor {
        scope: EnvScope::Agent,
        agent_id: None,
        keep_names: &resolved.env_names,
        own_names: &[],
        harness: None,
        only: Some(&inherits),
    };
    let (catalog, registry) = (&state.environment.catalog, state.harness_registry.as_ref());
    let audit = match root {
        Some(root) => (workspace_process_env(catalog, Some(registry), root, &node).await)
            .map_err(DaemonError::Unprocessable)?,
        None => process_env(catalog, Some(registry), &ProjectEnvPolicy::default(), &node),
    };

    let tmp_dir = EphemeralTempDir::create().await?;
    let given = BTreeMap::new();
    let program = (
        resolved.program.as_ref(),
        resolved.language,
        resolved.script.as_str(),
    );
    let project = root.unwrap_or_else(|| tmp_dir.path());
    let prepared =
        match prepare_program(program, &resolved.label, project, &resolved.inputs, &given).await {
            Ok(prepared) => prepared,
            Err(msg) => return Ok(Json(refused_run(0, String::new(), String::new(), msg))),
        };
    let inline = if prepared.file.is_some() {
        None
    } else {
        let Some(ext) = inline_script_extension(prepared.runner, CodeHostOs::current()) else {
            let msg = format!("Code node '{}' needs a file to start", resolved.label);
            return Ok(Json(refused_run(0, String::new(), String::new(), msg)));
        };
        let at = tmp_dir.path().join(format!("test_script.{ext}"));
        tokio::fs::write(&at, &resolved.script).await?;
        Some(std::path::absolute(&at).unwrap_or(at))
    };
    let Some(file) = prepared.file.as_ref().or(inline.as_ref()) else {
        return Err(DaemonError::Internal("no program file".to_owned()));
    };
    let os = CodeHostOs::current();
    let line = match code_command_line(prepared.runner, file, &prepared.args, os) {
        Ok(line) => line,
        Err(msg) => return Ok(Json(refused_run(0, String::new(), String::new(), msg))),
    };

    let payload_ws_root = root.map_or_else(|| tmp_dir.path().to_path_buf(), Path::to_path_buf);
    let prompt = match resolved.inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT)) {
        Some(FlowValue::Text(t)) => Some(t.clone()),
        None
        | Some(
            FlowValue::Skip | FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_),
        ) => None,
    };
    let input_env = prepared.named.as_ref().map_or_default(code_input_env);
    let mut stdin_bytes = serde_json::to_vec(&CodeNodeStdinPayload {
        run_id: RunId::from("test-run"),
        node_id: node_id.clone(),
        step_id: resolved.step_id,
        iteration: 1,
        output_kind: resolved.output_kind,
        workspace_root: payload_ws_root,
        inputs: resolved.inputs,
        prompt,
        folders: None,
        named: prepared.named.clone(),
    })?;
    stdin_bytes.push(b'\n');

    let uv_bin = uv_bin_from_env();
    let start = ProgramStart {
        uv_bin: &uv_bin,
        line: &line,
        runner: prepared.runner,
    };
    // It runs in its throw-away folder, so it writes nothing into the project by a relative path.
    let cmd = build_cmd(&start, tmp_dir.path(), &audit.passed, None, &input_env.vars);
    let started = Instant::now();
    let watch = RunWatch {
        cancel: &cancel_token,
        timeout: Duration::from_secs(u64::from(effective_timeout_secs)),
        grace_period_ms: DEFAULT_GRACE_PERIOD_MS,
        live: None,
    };
    let ran = run_program(&start, cmd, stdin_bytes, watch)
        .await
        .map_err(|e| DaemonError::Internal(format!("code test-run: {e}")));
    drop(loose_cli);
    tmp_dir.cleanup().await;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let ran = match ran? {
        Ok(ran) => ran,
        Err(msg) => {
            return Ok(Json(refused_run(
                duration_ms,
                String::new(),
                String::new(),
                msg,
            )));
        }
    };

    let raw_stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    let stdout = String::from_utf8_lossy(&ran.stdout_masked).into_owned();
    let stderr = String::from_utf8_lossy(&ran.stderr).into_owned();
    let response = if ran.cancelled {
        let stopped = format!("code node '{node_id}' was stopped by an emergency stop");
        refused_run(duration_ms, stdout, stderr, stopped)
    } else if let Some(error) = ran.failure(effective_timeout_secs) {
        CodeNodeTestRunResponse {
            exit_code: ran.code,
            timed_out: ran.timed_out,
            ..refused_run(duration_ms, stdout, stderr, error)
        }
    } else {
        match parse_and_check_code_output(
            &raw_stdout,
            resolved.output_kind,
            resolved.data_fields.as_deref(),
        ) {
            Ok(parsed) => CodeNodeTestRunResponse {
                ok: true,
                exit_code: Some(0),
                timed_out: false,
                duration_ms,
                parsed_output: Some(parsed.value),
                brief: parsed.brief,
                stdout,
                stderr,
                error: None,
            },
            Err(err) => CodeNodeTestRunResponse {
                exit_code: Some(0),
                ..refused_run(duration_ms, stdout, stderr, err)
            },
        }
    };

    Ok(Json(response))
}

fn resolve_test_run(
    flow_id: &FlowId,
    node_id: &NodeId,
    stored: Option<StoredCodeDefaults>,
    flow_ws_root: Option<PathBuf>,
    req: PartialTestRunRequest,
) -> Result<ResolvedTestRun, DaemonError> {
    let missing_node = || {
        DaemonError::NotFound(format!(
            "code node '{node_id}' not found in flow '{flow_id}'"
        ))
    };
    let resolved = match stored {
        Some(s) => {
            let _ = req.writes_code.unwrap_or(s.writes_code);
            ResolvedTestRun {
                workspace_root: req.workspace_root.or(flow_ws_root),
                label: s.label,
                language: req.language.unwrap_or(s.language),
                script: req.script.unwrap_or(s.script),
                output_kind: req.output_kind.unwrap_or(s.output_kind),
                timeout_secs: req.timeout_secs.unwrap_or(s.timeout_secs),
                env_names: req.env_names.unwrap_or(s.env_names),
                inputs: req.inputs.unwrap_or_default(),
                data_fields: req.data_fields.or(s.data_fields),
                program: req.program.or(s.program),
                step_id: s.step_id,
            }
        }
        None => ResolvedTestRun {
            workspace_root: req.workspace_root.or(flow_ws_root),
            label: node_id.to_string(),
            language: req.language.ok_or_else(missing_node)?,
            script: req.script.ok_or_else(missing_node)?,
            output_kind: req.output_kind.ok_or_else(missing_node)?,
            timeout_secs: req.timeout_secs.unwrap_or(DEFAULT_CODE_TIMEOUT_SECS),
            env_names: req.env_names.unwrap_or_default(),
            inputs: req.inputs.unwrap_or_default(),
            data_fields: req.data_fields,
            program: req.program,
            step_id: None,
        },
    };
    Ok(resolved)
}

async fn review_code_node(
    State(state): State<AppState>,
    AxumPath((id, raw_node_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, DaemonError> {
    let (flow_id, node_id) = non_empty_path_ids(id, raw_node_id)?;
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;

    let _write_guard = lock_definition_writes().await;
    let history_dir = flow_history_dir(&state.data_dir, &flow_id).map_err(map_path_err)?;
    if let Some(resp) = check_if_match_response(&headers, &history_dir, VersionedEntityKind::Flow) {
        return Ok(resp);
    }

    let Some(mut flow) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };

    let Some(node) = flow.nodes.iter_mut().find(|n| n.id == node_id) else {
        return Err(DaemonError::NotFound(format!(
            "code node '{node_id}' not found in flow '{flow_id}'"
        )));
    };
    match &mut node.kind {
        NodeKind::Code { reviewed, .. } => {
            *reviewed = true;
        }
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => {
            return Err(DaemonError::BadRequest(format!(
                "node '{node_id}' is not a Code node"
            )));
        }
    }

    validate_flow_for_write(&flow)?;
    let graph = authored_graph(flow);
    let rev = persist_flow_file_first(&state.db, &state.data_dir, &graph, None).await?;
    Ok((etag_header(rev), Json(graph)).into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use flow_contracts::{
        FlowGraph, FlowNode, NodePosition,
        projects_agents::{DataFieldDef, DataFieldType},
    };

    use super::*;

    #[test]
    fn a_key_in_a_code_node_field_description_is_refused_where_the_flow_is_written() {
        let graph = FlowGraph {
            id: FlowId::from("flw_fields"),
            name: "Fields".to_owned(),
            description: String::new(),
            nodes: vec![FlowNode {
                id: NodeId::from("code-1"),
                label: "Price".to_owned(),
                position: NodePosition { x: 0.0, y: 0.0 },
                kind: NodeKind::Code {
                    language: CodeLanguage::Python,
                    script: "print('{}')".to_owned(),
                    output_kind: OutputKind::Data,
                    writes_code: false,
                    timeout_secs: 300,
                    env_names: Vec::new(),
                    reviewed: true,
                    data_fields: Some(vec![DataFieldDef {
                        name: "total_eur".to_owned(),
                        field_type: DataFieldType::Number,
                        required: true,
                        description: Some(format!("sk-{}", "a1".repeat(12))),
                    }]),
                    program: None,
                },
                inputs: Vec::new(),
                outputs: Vec::new(),
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        let Err(DaemonError::FieldValidation(refused)) = validate_flow_for_write(&graph) else {
            panic!("a key in a field description must be refused");
        };
        let named: Vec<(&str, &str)> = refused
            .iter()
            .map(|e| (e.code.as_str(), e.field.as_str()))
            .collect();
        assert_eq!(
            named,
            [(
                "forbidden_secret",
                "nodes[0].kind.Code.data_fields[0].description"
            )]
        );
        assert_eq!(
            DaemonError::FieldValidation(refused)
                .into_response()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[test]
    fn clamp_code_timeout_rejects_zero_and_caps_at_600_seconds() {
        assert!(matches!(
            clamp_code_timeout_secs(0),
            Err(DaemonError::Unprocessable(_))
        ));
        assert_eq!(clamp_code_timeout_secs(1).ok(), Some(1));
        assert_eq!(clamp_code_timeout_secs(300).ok(), Some(300));
        assert_eq!(clamp_code_timeout_secs(600).ok(), Some(600));
        assert_eq!(
            clamp_code_timeout_secs(u32::MAX).ok(),
            Some(MAX_CODE_TIMEOUT_SECS)
        );
    }
}
