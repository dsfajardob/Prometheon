//! HTTP routes for `NodeKind::Code` test-runs and import-review approval (`CODE-03`).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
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
    CodeLanguage, CodeNodeStdinPayload, CodeNodeTestRunResponse, EnvScope, FlowId, FlowValue,
    NodeId, NodeKind, OutputKind, PortId, ProjectEnvPolicy, RunId, StepId, VersionedEntityKind,
    ports, projects_agents::DataFieldDef,
};
use flow_engine::{authored_graph, custom_program::is_valid_env_var_name};
use flow_harnesses::{
    DEFAULT_GRACE_PERIOD_MS, ProcessTreeGuard, configure_process_group, terminate_process_tree,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    task::JoinHandle,
};

use crate::{
    code_executor::parse_and_check_code_output,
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

const MAX_STREAM: usize = 1024 * 1024;
const DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const DEFAULT_CODE_TIMEOUT_SECS: u32 = 300;
const MAX_CODE_TIMEOUT_SECS: u32 = 600;
const RUNTIME_ENV: [&str; 5] = ["PATH", "HOME", "TMPDIR", "USERPROFILE", "SYSTEMROOT"];

/// Aborts a spawned helper task if the owning future is dropped/cancelled early.
struct AbortOnDrop<T>(Option<JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    const fn new(handle: JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    fn take(&mut self) -> Option<JoinHandle<T>> {
        self.0.take()
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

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
}

struct StoredCodeDefaults {
    language: CodeLanguage,
    script: String,
    output_kind: OutputKind,
    writes_code: bool,
    timeout_secs: u32,
    env_names: Vec<String>,
    data_fields: Option<Vec<DataFieldDef>>,
    step_id: Option<StepId>,
}

struct ResolvedTestRun {
    workspace_root: Option<PathBuf>,
    language: CodeLanguage,
    script: String,
    output_kind: OutputKind,
    timeout_secs: u32,
    env_names: Vec<String>,
    inputs: BTreeMap<PortId, FlowValue>,
    data_fields: Option<Vec<DataFieldDef>>,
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

async fn drain_stream<R: tokio::io::AsyncRead + Unpin>(mut reader: R) -> Vec<u8> {
    let (mut out, mut buf) = (Vec::new(), [0_u8; 4096]);
    while let Ok(n) = reader.read(&mut buf).await {
        let Some(slice) = buf.get(..n).filter(|s| !s.is_empty()) else {
            break;
        };
        if let Some(k) = slice.get(..slice.len().min(MAX_STREAM.saturating_sub(out.len()))) {
            out.extend_from_slice(k);
        }
    }
    out
}

async fn drain_reader(task: Option<AbortOnDrop<Vec<u8>>>) -> (Vec<u8>, bool) {
    let Some(mut task) = task else {
        return (Vec::new(), false);
    };
    let Some(handle) = task.0.as_mut() else {
        return (Vec::new(), false);
    };
    if let Ok(res) = tokio::time::timeout(DRAIN_TIMEOUT, handle).await {
        task.0 = None;
        (res.unwrap_or_default(), false)
    } else {
        if let Some(handle) = task.take() {
            handle.abort();
            let _ = handle.await;
        }
        (Vec::new(), true)
    }
}

/// The test run's command, with only the variables named in `inherited` of the daemon's
/// environment.
fn build_test_cmd(
    uv_bin: &Path,
    lang: CodeLanguage,
    script_path: &Path,
    workdir: &Path,
    inherited: &[String],
) -> Command {
    let mut cmd = match lang {
        CodeLanguage::Python => {
            let mut c = Command::new(uv_bin);
            c.args(["run", "--no-project", "--script"]).arg(script_path);
            c
        }
        CodeLanguage::Shell => {
            #[cfg(unix)]
            let mut c = Command::new("sh");
            #[cfg(windows)]
            let mut c = {
                let mut w = Command::new("cmd");
                w.arg("/C");
                w
            };
            c.arg(script_path);
            c
        }
    };
    cmd.current_dir(workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear();
    for key in inherited {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    configure_process_group(&mut cmd);
    cmd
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
                program: _,
            } => Some(StoredCodeDefaults {
                language: *language,
                script: script.clone(),
                output_kind: *output_kind,
                writes_code: *writes_code,
                timeout_secs: *timeout_secs,
                env_names: env_names.clone(),
                data_fields: data_fields.clone(),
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
    ensure_no_secret(&(&resolved.script, &resolved.inputs, &resolved.data_fields))?;
    let effective_timeout_secs = clamp_code_timeout_secs(resolved.timeout_secs)?;
    if let Some(bad) = resolved
        .env_names
        .iter()
        .find(|name| !is_valid_env_var_name(name))
    {
        return Err(DaemonError::Unprocessable(format!(
            "invalid env var '{bad}'"
        )));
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
    let inherits: Vec<String> = (RUNTIME_ENV.iter().map(|n| (*n).to_owned()))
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
    let root = (resolved.workspace_root.as_deref()).filter(|p| !p.as_os_str().is_empty());
    let audit = match root {
        Some(root) => (workspace_process_env(catalog, Some(registry), root, &node).await)
            .map_err(DaemonError::Unprocessable)?,
        None => process_env(catalog, Some(registry), &ProjectEnvPolicy::default(), &node),
    };

    let tmp_dir = EphemeralTempDir::create().await?;
    let ext = match resolved.language {
        CodeLanguage::Python => "py",
        CodeLanguage::Shell if cfg!(windows) => "cmd",
        CodeLanguage::Shell => "sh",
    };
    let script_path = tmp_dir.path().join(format!("test_script.{ext}"));
    tokio::fs::write(&script_path, &resolved.script).await?;

    let payload_ws_root = resolved
        .workspace_root
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| tmp_dir.path().to_path_buf());
    let prompt = match resolved.inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT)) {
        Some(FlowValue::Text(t)) => Some(t.clone()),
        None
        | Some(
            FlowValue::Skip | FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_),
        ) => None,
    };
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
        named: None,
    })?;
    stdin_bytes.push(b'\n');

    let mut cmd = build_test_cmd(
        &uv_bin_from_env(),
        resolved.language,
        &script_path,
        tmp_dir.path(),
        &audit.passed,
    );
    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| DaemonError::Internal(format!("spawn code test-run: {e}")))?;
    let mut guard = ProcessTreeGuard::attach(&child)
        .map_err(|e| DaemonError::Internal(format!("attach process guard: {e}")))?;

    let stdin_task = child.stdin.take().map(|mut pipe| {
        AbortOnDrop::new(tokio::spawn(async move {
            let _ = pipe.write_all(&stdin_bytes).await;
            let _ = pipe.shutdown().await;
        }))
    });
    let out_task = child
        .stdout
        .take()
        .map(|r| AbortOnDrop::new(tokio::spawn(drain_stream(r))));
    let err_task = child
        .stderr
        .take()
        .map(|r| AbortOnDrop::new(tokio::spawn(drain_stream(r))));

    let timeout = Duration::from_secs(u64::from(effective_timeout_secs));
    let (exit_code, timed_out, cancelled, wait_err) = tokio::select! {
        biased;
        () = cancel_token.cancelled() => (None, false, true, None),
        res = tokio::time::timeout(timeout, child.wait()) => match res {
            Ok(Ok(status)) => (status.code(), false, false, None),
            Ok(Err(err)) => (None, false, false, Some(err)),
            Err(_) => (None, true, false, None),
        },
    };
    if let Some(mut guard_task) = stdin_task
        && let Some(t) = guard_task.take()
    {
        t.abort();
        let _ = t.await;
    }
    if timed_out || cancelled || wait_err.is_some() {
        terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
    }
    let ((out_bytes, _oc), (err_bytes, _ec)) =
        tokio::join!(drain_reader(out_task), drain_reader(err_task));
    // Always terminate the process group even after a clean direct-child exit so detached
    // background descendants (including those with redirected stdio) cannot outlive the request.
    if !timed_out && !cancelled && wait_err.is_none() {
        terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
    }
    drop(loose_cli);
    tmp_dir.cleanup().await;

    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let stdout = String::from_utf8_lossy(&out_bytes).into_owned();
    let stderr = String::from_utf8_lossy(&err_bytes).into_owned();

    let response = if cancelled {
        CodeNodeTestRunResponse {
            ok: false,
            exit_code: None,
            timed_out: false,
            duration_ms,
            parsed_output: None,
            brief: None,
            stdout,
            stderr,
            error: Some(format!(
                "code node '{node_id}' was stopped by an emergency stop"
            )),
        }
    } else if timed_out {
        CodeNodeTestRunResponse {
            ok: false,
            exit_code: None,
            timed_out: true,
            duration_ms,
            parsed_output: None,
            brief: None,
            stdout,
            stderr,
            error: Some(format!(
                "code node '{node_id}' timed out after {effective_timeout_secs}s"
            )),
        }
    } else if let Some(err) = wait_err {
        CodeNodeTestRunResponse {
            ok: false,
            exit_code: None,
            timed_out: false,
            duration_ms,
            parsed_output: None,
            brief: None,
            stdout,
            stderr,
            error: Some(err.to_string()),
        }
    } else if exit_code != Some(0) {
        CodeNodeTestRunResponse {
            ok: false,
            exit_code,
            timed_out: false,
            duration_ms,
            parsed_output: None,
            brief: None,
            stdout,
            stderr,
            error: Some(format!(
                "code node '{node_id}' exited with status {}",
                exit_code.unwrap_or(-1)
            )),
        }
    } else {
        match parse_and_check_code_output(
            &stdout,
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
                ok: false,
                exit_code: Some(0),
                timed_out: false,
                duration_ms,
                parsed_output: None,
                brief: None,
                stdout,
                stderr,
                error: Some(err),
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
    let (language, script, output_kind, timeout_secs, env_names, data_fields, step_id) =
        match stored {
            Some(s) => {
                let _ = req.writes_code.unwrap_or(s.writes_code);
                (
                    req.language.unwrap_or(s.language),
                    req.script.unwrap_or(s.script),
                    req.output_kind.unwrap_or(s.output_kind),
                    req.timeout_secs.unwrap_or(s.timeout_secs),
                    req.env_names.unwrap_or(s.env_names),
                    req.data_fields.or(s.data_fields),
                    s.step_id,
                )
            }
            None => (
                req.language.ok_or_else(missing_node)?,
                req.script.ok_or_else(missing_node)?,
                req.output_kind.ok_or_else(missing_node)?,
                req.timeout_secs.unwrap_or(DEFAULT_CODE_TIMEOUT_SECS),
                req.env_names.unwrap_or_default(),
                req.data_fields,
                None,
            ),
        };
    Ok(ResolvedTestRun {
        workspace_root: req.workspace_root.or(flow_ws_root),
        language,
        script,
        output_kind,
        timeout_secs,
        env_names,
        inputs: req.inputs.unwrap_or_default(),
        data_fields,
        step_id,
    })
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

    #[tokio::test]
    async fn abort_on_drop_aborts_background_task_on_cancellation() {
        let task = tokio::spawn(std::future::pending::<()>());
        let handle = task.abort_handle();
        let guard = AbortOnDrop::new(task);
        assert!(!handle.is_finished());
        drop(guard);
        tokio::task::yield_now().await;
        assert!(handle.is_finished());
    }
}
