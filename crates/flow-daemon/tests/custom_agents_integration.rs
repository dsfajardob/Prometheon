#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentProfile, AgentRuntimeConfig, ApiErrorEnvelope, CliProviderDetector,
    CustomAgentCodeResponse, CustomAgentKpi, CustomAgentReportedToolCall, HarnessDetection,
    PrepareCustomAgentResponse, Project, RunStatus, StartRunResponse, TrialRunView, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, agent_configs::agent_config_path,
    start_daemon_with_detector,
};
use flow_harnesses::FACTORY_AGENT_PY;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct EmptyDetector;

#[async_trait]
impl CliProviderDetector for EmptyDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

fn install_fake_uv_shim(bin_dir: &Path) -> TestResult<PathBuf> {
    std::fs::create_dir_all(bin_dir)?;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-uv.mjs");
    let fixture_str = fixture.to_string_lossy();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shim = bin_dir.join("uv");
        let escaped = fixture_str.replace('\'', "'\\''");
        std::fs::write(
            &shim,
            format!("#!/usr/bin/env sh\nexec node '{escaped}' \"$@\"\n"),
        )?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        Ok(shim)
    }
    #[cfg(windows)]
    {
        let shim = bin_dir.join("uv.cmd");
        std::fs::write(&shim, format!("@node \"{fixture_str}\" %*\r\n"))?;
        Ok(shim)
    }
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, String, Vec<u8>)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?.to_vec();
    Ok((status, ct, bytes))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, _, bytes) = send_raw(daemon, method, uri, body).await?;
    let parsed = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "{uri} ({status}): {e}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn wait_for_trial(
    daemon: &RunningDaemon,
    run_id: &flow_contracts::RunId,
) -> TestResult<TrialRunView> {
    for _ in 0..150 {
        let (st, view): (_, TrialRunView) =
            send_json(daemon, Method::GET, &format!("/api/trials/{run_id}"), None).await?;
        assert_eq!(st, StatusCode::OK);
        if matches!(
            view.run.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            return Ok(view);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(format!("trial '{run_id}' timed out").into())
}

#[tokio::test]
async fn custom_agent_import_hash_gate_prepare_trial_and_library_sync() -> TestResult {
    if std::env::var_os("PROMETHEON_CUSTOM_AGENT_TEST_CHILD").is_none() {
        let shim_tmp = TempDir::new()?;
        let uv_shim = install_fake_uv_shim(shim_tmp.path())?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "custom_agent_import_hash_gate_prepare_trial_and_library_sync",
                "--nocapture",
            ])
            .env("PROMETHEON_CUSTOM_AGENT_TEST_CHILD", "1")
            .env("PROMETHEON_UV_BIN", &uv_shim)
            .env(
                "PROMETHEON_TEST_CUSTOM_KEY",
                "secret-token-value-must-never-leak",
            )
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "child failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        return Ok(());
    }

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let lib_dir = data_dir.join("library").join("src_1");
    std::fs::create_dir_all(&lib_dir)?;
    let lib_py = lib_dir.join("inside_lib.py");
    std::fs::write(&lib_py, "AGENT = {\"name\": \"Bad\", \"role\": \"Test\"}\n")?;

    let ws_root = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_root)?;

    let user_py = tmp.path().join("my_langgraph_agent.py");
    let initial_py = concat!(
        "from langgraph.graph import StateGraph\n",
        "AGENT = {\n",
        "    \"name\": \"My Custom Analyst\",\n",
        "    \"role\": \"Research analyst\",\n",
        "    \"env_names\": [\"PROMETHEON_TEST_CUSTOM_KEY\", \"PROMETHEON_ABSENT_VAR\"],\n",
        "    \"timeout_secs\": 30,\n",
        "}\n",
        "# fake-uv: check-env=PROMETHEON_TEST_CUSTOM_KEY\n",
    );
    std::fs::write(&user_py, initial_py)?;
    let initial_hash = blake3::hash(initial_py.as_bytes()).to_hex().to_string();

    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(EmptyDetector),
    )
    .await?;

    // 1. Refuse importing from inside FLOW_DATA_DIR/library/ with 422.
    let (bad_st, bad_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents/custom",
        Some(json!({ "source_path": lib_py })),
    )
    .await?;
    assert_eq!(bad_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad_err.fields.iter().any(|f| f.field == "source_path"));

    // 2. Import valid .py file in place -> 201 Created, enabled: true, D-060 AgentConfigFile written.
    let (imp_st, imported): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents/custom",
        Some(json!({ "source_path": user_py })),
    )
    .await?;
    assert_eq!(imp_st, StatusCode::CREATED);
    assert_eq!(imported.name, "My Custom Analyst");
    match &imported.runtime {
        AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
            declared_env_names,
            ..
        } => {
            assert_eq!(source_path, &std::fs::canonicalize(&user_py)?);
            assert_eq!(approved_hash.as_deref(), Some(initial_hash.as_str()));
            assert_eq!(recognized_framework.as_deref(), Some("LangGraph"));
            assert!(*enabled);
            assert_eq!(
                declared_env_names.as_deref(),
                Some(
                    &[
                        "PROMETHEON_TEST_CUSTOM_KEY".to_owned(),
                        "PROMETHEON_ABSENT_VAR".to_owned()
                    ][..]
                )
            );
        }
        AgentRuntimeConfig::CliHarness { .. } => return Err("expected CustomProgram".into()),
    }
    let cfg_path = agent_config_path(&data_dir, &imported.id);
    assert!(cfg_path.is_file(), "D-060 config file must exist");
    let disk_cfg: AgentConfigFile = serde_json::from_str(&std::fs::read_to_string(&cfg_path)?)?;
    assert_eq!(disk_cfg.runtime_kind.as_deref(), Some("custom_program"));
    assert_eq!(disk_cfg.custom_program_enabled, Some(true));

    // 3. GET /api/agents/{id}/code returns matching hash & boolean env_present only (HC2).
    let (code_st, code_raw_ct, code_bytes) = send_raw(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/code", imported.id),
        None,
    )
    .await?;
    assert_eq!(code_st, StatusCode::OK);
    let _ = code_raw_ct;
    let code_json_text = String::from_utf8(code_bytes.clone())?;
    assert!(
        !code_json_text.contains("secret-token-value-must-never-leak"),
        "HC2 violation!"
    );
    let code_resp: CustomAgentCodeResponse = serde_json::from_slice(&code_bytes)?;
    assert!(code_resp.hash_matches);
    assert_eq!(code_resp.current_hash, initial_hash);
    assert_eq!(
        code_resp.env_present.get("PROMETHEON_TEST_CUSTOM_KEY"),
        Some(&true)
    );
    assert_eq!(
        code_resp.env_present.get("PROMETHEON_ABSENT_VAR"),
        Some(&false)
    );

    // 4. GET /api/agents/custom/helper/factory_agent.py serves FACTORY_AGENT_PY.
    let (h_st, h_ct, h_bytes) = send_raw(
        &daemon,
        Method::GET,
        "/api/agents/custom/helper/factory_agent.py",
        None,
    )
    .await?;
    assert_eq!(h_st, StatusCode::OK);
    assert!(h_ct.contains("text/x-python"));
    assert_eq!(String::from_utf8(h_bytes)?, FACTORY_AGENT_PY);

    // 5. Edit .py file on disk -> hash_matches false; old enable returns 409; prepare & trial refuse.
    let edited_py = concat!(
        "from langgraph.graph import StateGraph\n",
        "AGENT = {\n",
        "    \"name\": \"My Custom Analyst\",\n",
        "    \"role\": \"Research analyst v2\",\n",
        "    \"env_names\": [\"PROMETHEON_TEST_CUSTOM_KEY\"],\n",
        "    \"timeout_secs\": 30,\n",
        "}\n",
        "# fake-uv: check-env=PROMETHEON_TEST_CUSTOM_KEY\n",
    );
    std::fs::write(&user_py, edited_py)?;
    let edited_hash = blake3::hash(edited_py.as_bytes()).to_hex().to_string();

    let (_, stale_code): (_, CustomAgentCodeResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/code", imported.id),
        None,
    )
    .await?;
    assert!(!stale_code.hash_matches);
    assert_eq!(stale_code.current_hash, edited_hash);
    assert_eq!(
        stale_code.approved_hash.as_deref(),
        Some(initial_hash.as_str())
    );

    let (old_en_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/enable", imported.id),
        Some(json!({ "approved_hash": initial_hash, "enabled": true })),
    )
    .await?;
    assert_eq!(old_en_st, StatusCode::CONFLICT);

    let (unprep_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/prepare", imported.id),
        None,
    )
    .await?;
    assert_eq!(unprep_st, StatusCode::CONFLICT);

    let (untrial_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/test", imported.id),
        Some(json!({ "workspace_root": ws_root, "brief": "Run custom" })),
    )
    .await?;
    assert_eq!(untrial_st, StatusCode::CONFLICT);

    // 6. Re-enable with new hash -> Prepare + Trial succeed via fake-uv.mjs & persist InvocationRecord.
    let (en_st, enabled_prof): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/enable", imported.id),
        Some(json!({ "approved_hash": edited_hash, "enabled": true })),
    )
    .await?;
    assert_eq!(en_st, StatusCode::OK);
    assert_eq!(enabled_prof.role, "Research analyst v2");

    let (prep_st, prep): (_, PrepareCustomAgentResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/prepare", imported.id),
        None,
    )
    .await?;
    assert_eq!(prep_st, StatusCode::OK);
    assert_eq!(prep.exit_code, 0);
    assert!(prep.uv_version.contains("fake-uv"));

    let (trial_st, started): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/test", imported.id),
        Some(json!({ "workspace_root": ws_root, "brief": "Analyze workspace" })),
    )
    .await?;
    assert_eq!(trial_st, StatusCode::ACCEPTED);
    let view = wait_for_trial(&daemon, &started.run_id).await?;
    assert_eq!(view.run.summary.status, RunStatus::Succeeded);

    let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(&ws_root).store_db).await?;
    let row = sqlx::query(
        "SELECT succeeded, input_tokens, output_tokens, reasoning_text, reported_tool_calls_json, custom_kpis_json
         FROM invocations WHERE run_id = ?1 AND agent_id = ?2",
    )
    .bind(started.run_id.as_str())
    .bind(imported.id.as_str())
    .fetch_one(ws_db.pool())
    .await?;
    assert_eq!(row.try_get::<i64, _>("succeeded")?, 1);
    assert_eq!(row.try_get::<i64, _>("input_tokens")?, 64);
    assert_eq!(row.try_get::<i64, _>("output_tokens")?, 32);
    assert_eq!(
        row.try_get::<Option<String>, _>("reasoning_text")?
            .as_deref(),
        Some("Analyzed payload via fake-uv")
    );
    let tools: Vec<CustomAgentReportedToolCall> =
        serde_json::from_str(&row.try_get::<String, _>("reported_tool_calls_json")?)?;
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "local_check");
    let kpis: Vec<CustomAgentKpi> =
        serde_json::from_str(&row.try_get::<String, _>("custom_kpis_json")?)?;
    assert_eq!(kpis.len(), 1);
    assert_eq!(kpis[0].label, "latency_ms");
    // Its usage record: a test run's real tokens, marked as one, with its KPIs (FTR-USAGE).
    let usage: (Option<i64>, Option<i64>, String, String) = sqlx::query_as(
        "SELECT input_tokens, output_tokens, source, custom_kpis_json FROM usage_records
         WHERE run_id = ?1 AND agent_id = ?2",
    )
    .bind(started.run_id.as_str())
    .bind(imported.id.as_str())
    .fetch_one(ws_db.pool())
    .await?;
    assert_eq!(
        (usage.0, usage.1, usage.2.as_str()),
        (Some(64), Some(32), "trial")
    );
    assert!(usage.3.contains("latency_ms"));

    // 7. Library CustomAgent installs disabled, blocks delete with 409, and auto-disables on update apply.
    let (_, _proj): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Lib WS", "description": "", "root_path": ws_root })),
    )
    .await?;
    let local_lib = tmp.path().join("local_lib");
    std::fs::create_dir_all(&local_lib)?;
    std::fs::write(
        local_lib.join("helper_worker.py"),
        "AGENT = {\"name\": \"Lib Worker\", \"role\": \"Library helper\"}\n",
    )?;
    let (prev_st, prev): (_, flow_contracts::LibraryScanPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources",
        Some(json!({ "location": local_lib })),
    )
    .await?;
    assert_eq!(prev_st, StatusCode::OK);
    let tail = prev.items[0]
        .id
        .as_str()
        .split_once("--")
        .map_or("", |(_, r)| r);
    let item_id = format!("src_local--{tail}");

    let (inst_st, _): (_, flow_contracts::LibrarySourceRecord) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_local/install",
        Some(json!({ "location": local_lib, "selected_item_ids": [item_id] })),
    )
    .await?;
    assert_eq!(inst_st, StatusCode::OK);

    let (_, all_agents): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    let lib_agent = all_agents
        .iter()
        .find(|a| a.name == "Lib Worker")
        .ok_or("missing installed library CustomAgent")?
        .clone();
    match &lib_agent.runtime {
        AgentRuntimeConfig::CustomProgram {
            enabled,
            approved_hash,
            library_item_id,
            ..
        } => {
            assert!(!*enabled, "library CustomAgent must start disabled");
            assert_eq!(*approved_hash, None);
            assert_eq!(
                library_item_id
                    .as_ref()
                    .map(flow_contracts::LibraryItemId::as_str),
                Some(item_id.as_str())
            );
        }
        AgentRuntimeConfig::CliHarness { .. } => return Err("expected CustomProgram".into()),
    }

    // Delete source is blocked with 409 SOURCE_IN_USE while custom agent references it.
    let (del_st, _, _): (_, _, _) = send_raw(
        &daemon,
        Method::DELETE,
        "/api/library/sources/src_local",
        None,
    )
    .await?;
    assert_eq!(del_st, StatusCode::CONFLICT);

    // Enable the library custom agent, then apply update -> resets enabled=false, approved_hash=None.
    let (_, lib_code): (_, CustomAgentCodeResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/code", lib_agent.id),
        None,
    )
    .await?;
    let (en_lib_st, en_lib): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/enable", lib_agent.id),
        Some(json!({ "approved_hash": lib_code.current_hash, "enabled": true })),
    )
    .await?;
    assert_eq!(en_lib_st, StatusCode::OK);
    assert!(matches!(
        en_lib.runtime,
        AgentRuntimeConfig::CustomProgram { enabled: true, .. }
    ));

    let (upd_st, _): (_, flow_contracts::LibraryUpdateDiff) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_local/update",
        Some(json!({ "apply": true })),
    )
    .await?;
    assert_eq!(upd_st, StatusCode::OK);
    let (_, after_upd): (_, AgentProfile) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}", lib_agent.id),
        None,
    )
    .await?;
    match &after_upd.runtime {
        AgentRuntimeConfig::CustomProgram {
            enabled,
            approved_hash,
            ..
        } => {
            assert!(!*enabled, "update apply must reset enabled=false");
            assert_eq!(
                *approved_hash, None,
                "update apply must reset approved_hash=None"
            );
        }
        AgentRuntimeConfig::CliHarness { .. } => return Err("expected CustomProgram".into()),
    }

    daemon.shutdown().await;
    Ok(())
}
