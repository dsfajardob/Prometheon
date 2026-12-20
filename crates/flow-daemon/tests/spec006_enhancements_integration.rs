#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentCategory, AgentConfigFile, AgentProfile, ApiErrorEnvelope, ApiErrorResponse, BoardColumn,
    CardSize, CliProviderDetector, CommitAuthorMode, CreateSessionRequest, CreateSessionTurnInput,
    DeliveryPolicy, EffortId, FlowConfigFile, FlowGraph, FlowId, FlowSummary, HarnessDetection,
    HarnessId, HarnessRegistry, InvocationBudgets, LoginState, NodeRunStatus, OutputContract,
    OutputKind, RunDetailsResponse, RunStatus, Session, SessionTemplateConfigFile,
    SessionTemplateDocument, SessionTemplateTurnDef, StartRunResponse, StructuredCardDraft,
    SyncTurnCardsRequest, ToolPermissions, TurnOutputRequirement, TurnOutputSpec,
    UpdateSessionCardRequest,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::agent_config_path, flow_configs::flow_config_path,
    start_daemon_with_detector,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tokio::process::Command;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 16 * 1024 * 1024;
const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct StubDetector {
    bin_dir: PathBuf,
}

#[async_trait]
impl CliProviderDetector for StubDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        DefaultHarnessRegistry::default()
            .descriptors()
            .into_iter()
            .map(|desc| {
                let ext = if cfg!(windows) { ".cmd" } else { "" };
                let bin_path = self.bin_dir.join(format!("{}{ext}", desc.binary_name));
                HarnessDetection {
                    harness_id: desc.harness_id,
                    installed: true,
                    version: Some("1.0.0-fake".to_owned()),
                    resolved_path: Some(bin_path),
                    login: LoginState::Unknown,
                    checked_versions: None,
                    checked_version_notice: None,
                }
            })
            .collect()
    }
}

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}

fn install_stub_cli_shims(bin_dir: &Path) -> TestResult {
    std::fs::create_dir_all(bin_dir)?;
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let fixture_str = fixture.to_string_lossy();
    for desc in DefaultHarnessRegistry::default().descriptors() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shim_path = bin_dir.join(&desc.binary_name);
            let script = format!(
                "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{}' --deliverable deliverable.txt --tokens-in 25 --tokens-out 10 \"$@\"\n",
                desc.binary_name
            );
            std::fs::write(&shim_path, script)?;
            std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(windows)]
        {
            let shim_path = bin_dir.join(format!("{}.cmd", desc.binary_name));
            let script = format!(
                "@node \"{fixture_str}\" --provider {} --deliverable deliverable.txt --tokens-in 25 --tokens-out 10 %*\r\n",
                desc.binary_name
            );
            std::fs::write(&shim_path, script)?;
        }
    }
    Ok(())
}

async fn run_git(cwd: &Path, args: &[&str]) -> TestResult {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = cmd.output().await?;
    if !output.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(())
}

async fn init_git_repo(dir: &Path) -> TestResult {
    tokio::fs::create_dir_all(dir).await?;
    run_git(dir, &["init"]).await?;
    run_git(dir, &["checkout", "-B", "main"]).await?;
    tokio::fs::write(dir.join("README.md"), "# Custom Factory Repo\n").await?;
    run_git(dir, &["add", "-A"]).await?;
    run_git(
        dir,
        &[
            "-c",
            "user.name=Prometheon Test",
            "-c",
            "user.email=test@prometheon.local",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--no-verify",
            "-m",
            "initial commit",
        ],
    )
    .await?;
    Ok(())
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let request = match body {
        Some(payload) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(serde_json::to_vec(&payload)?))?
        }
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    Ok((status, bytes.to_vec()))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode JSON response for {uri} ({status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

fn make_custom_flow_json(flow_id: &str, repo_root: &Path) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "flow_id": flow_id,
        "name": "Custom External Factory",
        "description": "Declarative 2-turn custom flow loaded from disk/import",
        "is_template": false,
        "template_badge": null,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {
            "node_id": "node-start",
            "label": "Start",
            "position": { "x": 40.0, "y": 240.0 }
        },
        "end_node": {
            "node_id": "node-end",
            "label": "End",
            "position": { "x": 1240.0, "y": 240.0 }
        },
        "rounds": [
            {
                "id": "round_1",
                "order_index": 1,
                "short_label": "R1",
                "title": "Round 1",
                "turn_ids": ["turn_1_plan", "turn_2_build"],
                "auto_advance": true
            }
        ],
        "turns": [
            {
                "id": "turn_1_plan",
                "order_index": 1,
                "title": "1 Plan",
                "description": "Emit structured Kanban cards"
            },
            {
                "id": "turn_2_build",
                "order_index": 2,
                "title": "2 Build",
                "description": "Implement planned work inside git worktree"
            }
        ],
        "inputs": [
            {
                "node_id": "input-workspace",
                "label": "Workspace",
                "media_kind": "Workspace",
                "value": {
                    "Workspace": {
                        "repo_root": repo_root.to_string_lossy(),
                        "commit_sha": "HEAD",
                        "hidden_ref": "HEAD",
                        "diff_asset": null
                    }
                },
                "turn_id": "turn_1_plan",
                "position": { "x": 240.0, "y": 140.0 }
            }
        ],
        "agents": [
            {
                "node_id": "node-planner",
                "label": "Custom Planner",
                "agent_id": "agt_custom_planner",
                "agent_name": "Custom Planner",
                "agent_role": "Wave Planner",
                "output_kind": "Cards",
                "overrides": {
                    "main_prompt": "Plan work for repository"
                },
                "turn_id": "turn_1_plan",
                "round_id": "round_1",
                "parent_loop_id": null,
                "gate_role": null,
                "consult_agent_names": null,
                "output_globs": null,
                "position": { "x": 540.0, "y": 240.0 }
            },
            {
                "node_id": "node-builder",
                "label": "Custom Builder",
                "agent_id": "agt_starter_backend",
                "agent_name": "Backend Dev",
                "agent_role": "Backend Engineer",
                "output_kind": "Code",
                "overrides": {
                    "main_prompt": "Build planned slice"
                },
                "turn_id": "turn_2_build",
                "round_id": "round_1",
                "parent_loop_id": null,
                "gate_role": null,
                "consult_agent_names": null,
                "output_globs": ["deliverable.txt"],
                "position": { "x": 880.0, "y": 240.0 }
            }
        ],
        "loops": [],
        "connections": [
            {
                "id": "e_start_planner",
                "from_node": "node-start",
                "from_port": "out",
                "to_node": "node-planner",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e_ws_planner",
                "from_node": "input-workspace",
                "from_port": "out",
                "to_node": "node-planner",
                "to_port": "workspace",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e_ws_builder",
                "from_node": "input-workspace",
                "from_port": "out",
                "to_node": "node-builder",
                "to_port": "workspace",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e_planner_builder",
                "from_node": "node-planner",
                "from_port": "text",
                "to_node": "node-builder",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ]
    })
}

fn make_custom_agent_config(agent_id: &str, name: &str) -> AgentConfigFile {
    AgentConfigFile {
        definition_version: None,
        extra: Default::default(),
        plugins: None,
        schema_version: 1,
        agent_id: flow_contracts::AgentId::new(agent_id),
        name: name.to_owned(),
        role: "Custom Planner".to_owned(),
        category: AgentCategory::Product,
        backing_kind: Some(flow_contracts::AgentBackingKind::ConfigFile),
        harness_class: "ClaudeCodeHarness".to_owned(),
        provider: HarnessId::new("ClaudeCode"),
        model: "claude-sonnet-4-6".to_owned(),
        effort: Some(EffortId::new("high")),
        system_prompt: "Decompose briefs into dependency-ordered Kanban cards.".to_owned(),
        main_prompt: "Plan {{brief}}".to_owned(),
        output_contract: OutputContract::Cards {
            placeholder_note: Some("Structured cards JSON".to_owned()),
        },
        tools: ToolPermissions {
            read: true,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: vec![],
        },
        fallback_models: vec![],
        fallback_when_judging: false,
        fallbacks: None,
        capabilities: vec!["structured-cards".to_owned()],
        budgets: InvocationBudgets {
            timeout_secs: nz(300),
            max_turns: Some(nz(6)),
            max_consults: Some(2),
        },
        icon_glyph: Some("kanban".to_owned()),
        icon_color: Some("#8b5cf6".to_owned()),
        context_mode: None,
        env_names: None,
        sort_index: None,
        brain_write: None,
        runtime_kind: None,
        source_path: None,
        approved_hash: None,
        recognized_framework: None,
        custom_program_enabled: None,
        library_item_id: None,
        entry_rel_path: None,
        declared_env_names: None,
        declared_timeout_secs: None,
        model_hint: None,
        declaration_hash: None,
        declared_inputs: None,
        declared_outputs: None,
        loop_guard: None,
    }
}

#[tokio::test]
async fn test_1_zero_code_external_definition_discovery_roundtrip_and_execution() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let repo_dir = tmp.path().join("repo");
    let bin_dir = tmp.path().join("fake-cli-bin");
    init_git_repo(&repo_dir).await?;
    install_stub_cli_shims(&bin_dir)?;

    // Drop a brand-new declarative agent JSON and declarative flow JSON onto disk BEFORE daemon boot.
    let custom_agent_cfg = make_custom_agent_config("agt_custom_planner", "Custom Planner");
    let custom_agent_path = agent_config_path(&data_dir, &custom_agent_cfg.agent_id);
    if let Some(parent) = custom_agent_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(
        &custom_agent_path,
        serde_json::to_string_pretty(&custom_agent_cfg)?,
    )
    .await?;

    let custom_flow_id = FlowId::from("flw_custom_factory");
    let custom_flow_value = make_custom_flow_json(custom_flow_id.as_str(), &repo_dir);
    let custom_flow_cfg: FlowConfigFile = serde_json::from_value(custom_flow_value.clone())?;
    let custom_flow_path = flow_config_path(&data_dir, &custom_flow_id);
    if let Some(parent) = custom_flow_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(
        &custom_flow_path,
        serde_json::to_string_pretty(&custom_flow_cfg)?,
    )
    .await?;

    // Boot daemon; verify start_daemon_with_detector automatically discovers disk flows and agents!
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        Arc::new(StubDetector { bin_dir }),
    )
    .await?;

    // 1. Custom disk agent is discovered and exports losslessly.
    let (agents_status, agents): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(agents_status, StatusCode::OK);
    let planner = agents
        .iter()
        .find(|a| a.id.as_str() == "agt_custom_planner")
        .ok_or("disk-dropped agt_custom_planner should be loaded on boot")?;
    assert_eq!(planner.output_contract.kind(), OutputKind::Cards);

    let (export_agent_status, exported_agent): (_, AgentConfigFile) = send_json(
        &daemon,
        Method::GET,
        "/api/agents/agt_custom_planner/export",
        None,
    )
    .await?;
    assert_eq!(export_agent_status, StatusCode::OK);
    assert_eq!(exported_agent, custom_agent_cfg);

    // 2. Custom disk flow is registered in SQLite and exports losslessly.
    let (flows_status, flows): (_, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    assert_eq!(flows_status, StatusCode::OK);
    assert!(flows.iter().any(|f| f.id == custom_flow_id));

    let (export_flow_status, exported_flow): (_, FlowConfigFile) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_custom_factory/export",
        None,
    )
    .await?;
    assert_eq!(export_flow_status, StatusCode::OK);
    assert_eq!(exported_flow, custom_flow_cfg);

    // 3. Also verify POST /api/flows/import accepts a declarative FlowConfigFile and round-trips losslessly.
    let imported_flow_id = FlowId::from("flw_imported_factory");
    let imported_flow_val = make_custom_flow_json(imported_flow_id.as_str(), &repo_dir);
    let imported_flow_expected: FlowConfigFile = serde_json::from_value(imported_flow_val.clone())?;
    let (import_status, imported_graph): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(imported_flow_val),
    )
    .await?;
    assert_eq!(import_status, StatusCode::CREATED);
    assert_eq!(imported_graph.id, imported_flow_id);

    let (export_imported_status, exported_imported): (_, FlowConfigFile) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_imported_factory/export",
        None,
    )
    .await?;
    assert_eq!(export_imported_status, StatusCode::OK);
    assert_eq!(exported_imported, imported_flow_expected);

    // 4. Seed default starter agents (agt_starter_backend) and execute flw_custom_factory end-to-end;
    // verify Start + Input + 2 Agent->Harness nodes succeed, while `node-end` is NEVER present in final_details.nodes.
    let (seed_status, _): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::POST, "/api/agents/seed-defaults", None).await?;
    assert_eq!(seed_status, StatusCode::OK);
    let (run_status, started): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_custom_factory/runs",
        None,
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);

    let deadline = Instant::now() + Duration::from_secs(15);
    let final_details = loop {
        let (details_status, details): (_, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        assert_eq!(details_status, StatusCode::OK);
        if matches!(
            details.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            break details;
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for flw_custom_factory run".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    assert_eq!(final_details.summary.status, RunStatus::Succeeded);
    assert_eq!(final_details.summary.total_tokens.input_tokens, 50);
    assert_eq!(final_details.summary.total_tokens.output_tokens, 20);

    for expected_node in [
        "node-start",
        "input-workspace",
        "node-planner",
        "node-builder",
    ] {
        let snap = final_details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == expected_node)
            .ok_or_else(|| format!("missing expected node snapshot '{expected_node}'"))?;
        assert_eq!(snap.status, NodeRunStatus::Succeeded);
    }
    assert!(
        !final_details
            .nodes
            .iter()
            .any(|n| n.node_id.as_str() == "node-end"),
        "node-end must NEVER appear in RunDetailsResponse.nodes"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn test_2_rejects_invalid_flow_agent_and_session_template_definitions_with_422() -> TestResult
{
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let repo_dir = tmp.path().join("repo");
    tokio::fs::create_dir_all(&repo_dir).await?;

    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir,
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    }))
    .await?;

    // 1. Flow import with edge touching node-end -> 422 containing InvalidEndConnection.
    let mut end_connected_flow = make_custom_flow_json("flw_bad_end", &repo_dir);
    if let Some(conns) = end_connected_flow
        .get_mut("connections")
        .and_then(|v| v.as_array_mut())
    {
        conns.push(serde_json::json!({
            "id": "e_illegal_end",
            "from_node": "node-builder",
            "from_port": "text",
            "to_node": "node-end",
            "to_port": "in",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }));
    }
    let (end_status, end_bytes) = send_raw(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(end_connected_flow),
    )
    .await?;
    assert_eq!(end_status, StatusCode::UNPROCESSABLE_ENTITY);
    let end_err: ApiErrorResponse = serde_json::from_slice(&end_bytes)?;
    let end_body = String::from_utf8_lossy(&end_bytes);
    assert!(
        end_body.contains("InvalidEndConnection")
            || end_err.validation_errors.iter().any(|e| matches!(
                e,
                flow_contracts::ValidationError::InvalidEndConnection { .. }
            )),
        "expected InvalidEndConnection in 422 response, got: {end_body}"
    );

    // 2. Flow import with dangling turn_id -> 422 naming turn_nonexistent.
    let mut bad_turn_flow = make_custom_flow_json("flw_bad_turn", &repo_dir);
    bad_turn_flow["agents"][0]["turn_id"] = serde_json::json!("turn_nonexistent");
    let (turn_status, turn_err): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(bad_turn_flow),
    )
    .await?;
    assert_eq!(turn_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        turn_err.message.contains("turn_nonexistent"),
        "expected error message naming 'turn_nonexistent', got: {}",
        turn_err.message
    );

    // 3. Flow import with unknown engine_class -> 422 naming the unknown engine_class.
    let mut bad_engine_flow = make_custom_flow_json("flw_bad_engine", &repo_dir);
    bad_engine_flow["engine_class"] = serde_json::json!("LegacyEngineClass");
    let (engine_status, engine_err): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(bad_engine_flow),
    )
    .await?;
    assert_eq!(engine_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        engine_err.message.contains("LegacyEngineClass"),
        "expected error message naming 'LegacyEngineClass', got: {}",
        engine_err.message
    );

    // 4. Flow import with dangling round_id, parent_loop_id, and loop member_node_ids -> 422.
    let mut bad_round_flow = make_custom_flow_json("flw_bad_round", &repo_dir);
    bad_round_flow["agents"][0]["round_id"] = serde_json::json!("round_ghost");
    let (round_status, round_err): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(bad_round_flow),
    )
    .await?;
    assert_eq!(round_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(round_err.message.contains("round_ghost"));

    let mut bad_loop_ref_flow = make_custom_flow_json("flw_bad_loop_ref", &repo_dir);
    bad_loop_ref_flow["agents"][0]["parent_loop_id"] = serde_json::json!("loop_ghost");
    let (loop_ref_status, loop_ref_err): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(bad_loop_ref_flow),
    )
    .await?;
    assert_eq!(loop_ref_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(loop_ref_err.message.contains("loop_ghost"));

    // 5. Agent import with mismatched harness_class -> 422.
    let mut mismatched_agent = make_custom_agent_config("agt_bad_harness", "Bad Harness Agent");
    mismatched_agent.harness_class = "CodexHarness".to_owned();
    let (mismatch_status, mismatch_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents/import",
        Some(serde_json::to_value(mismatched_agent)?),
    )
    .await?;
    assert_eq!(mismatch_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(mismatch_err.detail.contains("harness_class"));

    // 6. Agent import with embedded sk-ant-... and sk-live-... secrets -> 422.
    for secret in [
        "sk-ant-api03-forbidden-secret",
        "sk-live-a1a1a1a1a1a1a1a1a1a1",
    ] {
        let mut secret_agent = make_custom_agent_config("agt_bad_secret", "Secret Agent");
        secret_agent.system_prompt = format!("Use key {secret}");
        let (secret_status, secret_err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            "/api/agents/import",
            Some(serde_json::to_value(secret_agent)?),
        )
        .await?;
        assert_eq!(secret_status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            secret_err
                .fields
                .iter()
                .any(|f| f.code == "forbidden_secret")
        );
    }

    // 7. Session template import with empty turns, duplicate turn id, round 0, or secret -> 422.
    let empty_turns_tpl = SessionTemplateConfigFile {
        extra: Default::default(),
        schema_version: 1,
        template_id: "tpl_session_empty_turns".to_owned(),
        name: "Empty Turns".to_owned(),
        description: "Invalid".to_owned(),
        flow_id: None,
        delivery_policy: DeliveryPolicy::AfterEachRoundIntegration,
        commit_author_mode: CommitAuthorMode::KeepAgentName,
        yolo_default: false,
        turns: vec![],
        sort_index: None,
    };
    let (empty_tpl_status, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/session-templates/import",
        Some(serde_json::to_value(empty_turns_tpl)?),
    )
    .await?;
    assert_eq!(empty_tpl_status, StatusCode::UNPROCESSABLE_ENTITY);

    let dup_turn_tpl = SessionTemplateConfigFile {
        extra: Default::default(),
        schema_version: 1,
        template_id: "tpl_session_dup_turn".to_owned(),
        name: "Duplicate Turn".to_owned(),
        description: "Invalid duplicate turn id".to_owned(),
        flow_id: None,
        delivery_policy: DeliveryPolicy::Manual,
        commit_author_mode: CommitAuthorMode::KeepAgentName,
        yolo_default: false,
        turns: vec![
            SessionTemplateTurnDef {
                id: "turn_same".to_owned(),
                order_index: 1,
                round: 1,
                title: "First".to_owned(),
                requires: String::new(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: Some(OutputKind::Text),
                    description: String::new(),
                },
                human_gate: false,
                loop_label: None,
                agent_ids: vec![],
            },
            SessionTemplateTurnDef {
                id: "turn_same".to_owned(),
                order_index: 2,
                round: 0,
                title: "Second".to_owned(),
                requires: String::new(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: Some(OutputKind::Text),
                    description: String::new(),
                },
                human_gate: false,
                loop_label: None,
                agent_ids: vec![],
            },
        ],
        sort_index: None,
    };
    let (dup_tpl_status, dup_tpl_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/session-templates/import",
        Some(serde_json::to_value(dup_turn_tpl)?),
    )
    .await?;
    assert_eq!(dup_tpl_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        dup_tpl_err
            .fields
            .iter()
            .any(|f| f.code == "duplicate_turn_id")
    );
    assert!(dup_tpl_err.fields.iter().any(|f| f.code == "invalid_round"));

    let secret_tpl = SessionTemplateConfigFile {
        extra: Default::default(),
        schema_version: 1,
        template_id: "tpl_session_secret".to_owned(),
        name: "Secret Session".to_owned(),
        description: "sk-ant-a1a1a1a1a1a1a1a1a1a1".to_owned(),
        flow_id: None,
        delivery_policy: DeliveryPolicy::Manual,
        commit_author_mode: CommitAuthorMode::KeepAgentName,
        yolo_default: false,
        turns: vec![SessionTemplateTurnDef {
            id: "turn_1".to_owned(),
            order_index: 1,
            round: 1,
            title: "Plan".to_owned(),
            requires: String::new(),
            output_spec: TurnOutputSpec {
                requirement: TurnOutputRequirement::Optional,
                expected_kind: Some(OutputKind::Text),
                description: String::new(),
            },
            human_gate: false,
            loop_label: None,
            agent_ids: vec![],
        }],
        sort_index: None,
    };
    let (secret_tpl_status, secret_tpl_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/session-templates/import",
        Some(serde_json::to_value(secret_tpl)?),
    )
    .await?;
    assert_eq!(secret_tpl_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        secret_tpl_err
            .fields
            .iter()
            .any(|f| f.code == "forbidden_secret")
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn test_3_session_templates_structured_card_sync_wave_deps_and_isolation() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    }))
    .await?;

    // 1. GET /api/session-templates returns accurate has_cards_contract flags.
    let (tpl_status, templates): (_, Vec<SessionTemplateDocument>) =
        send_json(&daemon, Method::GET, "/api/session-templates", None).await?;
    assert_eq!(tpl_status, StatusCode::OK);

    let sf_tpl = templates
        .iter()
        .find(|t| t.template_id == "tpl_session_software_factory")
        .ok_or("missing tpl_session_software_factory")?;
    assert!(sf_tpl.has_cards_contract);

    let cv_tpl = templates
        .iter()
        .find(|t| t.template_id == "tpl_session_code_verification")
        .ok_or("missing tpl_session_code_verification")?;
    assert!(!cv_tpl.has_cards_contract);

    let dh_tpl = templates
        .iter()
        .find(|t| t.template_id == "tpl_session_direct_harness")
        .ok_or("missing tpl_session_direct_harness")?;
    assert!(!dh_tpl.has_cards_contract);

    // 2. Import and export a custom session template round-trip.
    let custom_tpl_cfg = SessionTemplateConfigFile {
        extra: Default::default(),
        schema_version: 1,
        template_id: "tpl_session_custom_cards".to_owned(),
        name: "Custom Cards Session".to_owned(),
        description: "Custom session template with structured PM card planning".to_owned(),
        flow_id: Some(FlowId::from("tpl_software_factory")),
        delivery_policy: DeliveryPolicy::AfterEachRoundIntegration,
        commit_author_mode: CommitAuthorMode::KeepAgentName,
        yolo_default: false,
        turns: vec![
            SessionTemplateTurnDef {
                id: "turn_plan".to_owned(),
                order_index: 1,
                round: 1,
                title: "1 Plan Waves".to_owned(),
                requires: "Product brief".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Cards),
                    description: "Structured Kanban cards".to_owned(),
                },
                human_gate: false,
                loop_label: None,
                agent_ids: vec![flow_contracts::AgentId::new("agt_starter_pm")],
            },
            SessionTemplateTurnDef {
                id: "turn_verify".to_owned(),
                order_index: 2,
                round: 1,
                title: "2 Verify".to_owned(),
                requires: "Implemented code".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Code),
                    description: "Passing tests".to_owned(),
                },
                human_gate: false,
                loop_label: Some("dev-loop".to_owned()),
                agent_ids: vec![flow_contracts::AgentId::new("agt_starter_backend")],
            },
        ],
        sort_index: None,
    };

    let (import_tpl_status, imported_tpl_doc): (_, SessionTemplateDocument) = send_json(
        &daemon,
        Method::POST,
        "/api/session-templates/import",
        Some(serde_json::to_value(&custom_tpl_cfg)?),
    )
    .await?;
    assert_eq!(import_tpl_status, StatusCode::CREATED);
    assert!(imported_tpl_doc.has_cards_contract);
    assert_eq!(imported_tpl_doc.config, custom_tpl_cfg);

    let (export_tpl_status, exported_tpl_cfg): (_, SessionTemplateConfigFile) = send_json(
        &daemon,
        Method::GET,
        "/api/session-templates/tpl_session_custom_cards/export",
        None,
    )
    .await?;
    assert_eq!(export_tpl_status, StatusCode::OK);
    assert_eq!(exported_tpl_cfg, custom_tpl_cfg);

    // 3. Create a Git-backed workspace project and Session A (Planning turn with Cards contract) + Session B (non-card verification).
    let ws_dir = TempDir::new()?;
    let git_status = tokio::process::Command::new("git")
        .arg("-C")
        .arg(ws_dir.path())
        .args(["init", "-b", "main"])
        .stdin(std::process::Stdio::null())
        .status()
        .await?;
    assert!(git_status.success(), "git init failed in test workspace");
    let (proj_status, project): (_, flow_contracts::Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(
            flow_contracts::CreateProjectRequest {
                name: "Alpha Workspace".to_owned(),
                description: String::new(),
                root_path: ws_dir.path().to_path_buf(),
                asset_output_subdir: None,
            },
        )?),
    )
    .await?;
    assert_eq!(proj_status, StatusCode::CREATED);

    let create_a_req = CreateSessionRequest {
        project_id: Some(project.id.clone()),
        flow_id: Some(FlowId::from("tpl_software_factory")),
        project_name: Some("Alpha Workspace".to_owned()),
        title: "Session A (Factory)".to_owned(),
        brief: "Ship Wave 1 & Wave 2 features".to_owned(),
        yolo_enabled: false,
        turns: vec![
            CreateSessionTurnInput {
                title: "1 Spec".to_owned(),
                round: 1,
                requires: "Brief".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Text),
                    description: "Spec".to_owned(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: vec!["Architect".to_owned(), "PM".to_owned()],
            },
            CreateSessionTurnInput {
                title: "2 Planning".to_owned(),
                round: 1,
                requires: "Architecture spec".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Cards),
                    description: "Kanban cards".to_owned(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: vec!["PM".to_owned()],
            },
        ],
        delivery_policy: None,
        commit_author_mode: None,
        disabled_node_ids: None,
        spec_id: None,
        spec_version: None,
        skip_spec_turn: None,
        skip_optional_steps: None,
        folder_bindings: None,
        ..Default::default()
    };
    let (status_a, session_a): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(create_a_req)?),
    )
    .await?;
    assert_eq!(status_a, StatusCode::CREATED);
    assert_eq!(
        session_a.flow_id,
        Some(FlowId::from("tpl_software_factory"))
    );
    assert!(session_a.cards.is_empty());

    let create_b_req = CreateSessionRequest {
        project_id: Some(project.id.clone()),
        flow_id: Some(FlowId::from("tpl_code_qa_loop")),
        project_name: Some("Alpha Workspace".to_owned()),
        title: "Session B (Verification)".to_owned(),
        brief: "Verify core invariants without Kanban cards".to_owned(),
        yolo_enabled: false,
        turns: vec![CreateSessionTurnInput {
            title: "2 Verify Loop".to_owned(),
            round: 1,
            requires: "Target crates".to_owned(),
            output_spec: TurnOutputSpec {
                requirement: TurnOutputRequirement::Required,
                expected_kind: Some(OutputKind::Code),
                description: "Passing workspace tests".to_owned(),
            },
            human_gate: false,
            loop_label: Some("verify-loop".to_owned()),
            agent_names: vec!["Backend Dev".to_owned(), "QA".to_owned()],
        }],
        delivery_policy: None,
        commit_author_mode: None,
        disabled_node_ids: None,
        spec_id: None,
        spec_version: None,
        skip_spec_turn: None,
        skip_optional_steps: None,
        folder_bindings: None,
        ..Default::default()
    };
    let (status_b, session_b): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(create_b_req)?),
    )
    .await?;
    assert_eq!(status_b, StatusCode::CREATED);
    assert!(session_b.cards.is_empty());

    let planning_turn_id = session_a.turns[1].id.clone();
    let verify_turn_id = session_b.turns[0].id.clone();

    // 4. sync-cards on Session A's Planning turn creates C-1 (Wave 1) & C-2 (depends on C-1, with acceptance_criteria).
    let sync_req_1 = SyncTurnCardsRequest {
        author_name: "PM".to_owned(),
        cards: vec![
            StructuredCardDraft {
                code: Some("C-1".to_owned()),
                title: "Define backend contracts".to_owned(),
                brief: "Add typed DTOs in flow-contracts".to_owned(),
                acceptance_criteria: Some("cargo clippy passes".to_owned()),
                tags: vec!["backend".to_owned(), "wave-1".to_owned()],
                depends_on_codes: vec![],
                assigned_agent_name: Some("Backend Dev".to_owned()),
                group_name: Some("Wave 1".to_owned()),
                folder_id: None,
                group_id: None,
                size: Some(CardSize::S),
                later: None,
            },
            StructuredCardDraft {
                code: Some("C-2".to_owned()),
                title: "Wire board UI".to_owned(),
                brief: "Connect Kanban board to sync-cards".to_owned(),
                acceptance_criteria: Some("Board shows wave dependency badge".to_owned()),
                tags: vec!["frontend".to_owned(), "wave-2".to_owned()],
                depends_on_codes: vec!["C-1".to_owned()],
                assigned_agent_name: Some("Frontend Dev".to_owned()),
                group_name: Some("Wave 2".to_owned()),
                folder_id: None,
                group_id: None,
                size: Some(CardSize::M),
                later: None,
            },
        ],
    };
    let (sync1_status, session_a_synced): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/sessions/{}/turns/{}/sync-cards",
            session_a.id, planning_turn_id
        ),
        Some(serde_json::to_value(sync_req_1)?),
    )
    .await?;
    assert_eq!(sync1_status, StatusCode::OK);
    assert_eq!(session_a_synced.cards.len(), 2);

    let c1_id = session_a_synced
        .cards
        .iter()
        .find(|c| c.code == "C-1")
        .ok_or("missing C-1")?
        .id
        .clone();
    let c2_card = session_a_synced
        .cards
        .iter()
        .find(|c| c.code == "C-2")
        .ok_or("missing C-2")?;
    let c2_id = c2_card.id.clone();
    assert_eq!(c2_card.depends_on_codes, vec!["C-1".to_owned()]);
    assert_eq!(
        c2_card.acceptance_criteria.as_deref(),
        Some("Board shows wave dependency badge")
    );
    assert!(
        session_a_synced.turns[1]
            .outputs
            .iter()
            .any(|o| o.kind == OutputKind::Cards)
    );

    // Reload Session A from SQLite and verify flow_id & acceptance_criteria persisted cleanly.
    let (reload_status, reloaded_a): (_, Session) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{}", session_a.id),
        None,
    )
    .await?;
    assert_eq!(reload_status, StatusCode::OK);
    assert_eq!(
        reloaded_a.flow_id,
        Some(FlowId::from("tpl_software_factory"))
    );
    assert_eq!(
        reloaded_a.cards[1].acceptance_criteria.as_deref(),
        Some("Board shows wave dependency badge")
    );

    // 5. Re-calling sync-cards with code: Some("C-1") updates C-1 in place without duplicating C-1,
    // and blank author_name falls back to the neutral "Agent" default.
    let sync_req_2 = SyncTurnCardsRequest {
        author_name: "   ".to_owned(),
        cards: vec![
            StructuredCardDraft {
                code: Some("C-1".to_owned()),
                title: "Define backend contracts v2".to_owned(),
                brief: "Refined DTOs and validation".to_owned(),
                acceptance_criteria: Some("cargo clippy & cargo test pass".to_owned()),
                tags: vec!["backend".to_owned(), "wave-1".to_owned()],
                depends_on_codes: vec![],
                assigned_agent_name: Some("Backend Dev".to_owned()),
                group_name: Some("Wave 1".to_owned()),
                folder_id: None,
                group_id: None,
                size: Some(CardSize::S),
                later: None,
            },
            StructuredCardDraft {
                code: None,
                title: "Neutral default author check".to_owned(),
                brief: "Verifies blank author defaults to Agent".to_owned(),
                acceptance_criteria: None,
                tags: vec![],
                depends_on_codes: vec![],
                assigned_agent_name: None,
                group_name: None,
                folder_id: None,
                group_id: None,
                size: Some(CardSize::S),
                later: None,
            },
        ],
    };
    let (sync2_status, session_a_updated): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/sessions/{}/turns/{}/sync-cards",
            session_a.id, planning_turn_id
        ),
        Some(serde_json::to_value(sync_req_2)?),
    )
    .await?;
    assert_eq!(sync2_status, StatusCode::OK);
    assert_eq!(session_a_updated.cards.len(), 3);
    assert_eq!(
        session_a_updated
            .cards
            .iter()
            .find(|c| c.title == "Neutral default author check")
            .map(|c| c.author_name.as_str()),
        Some("Agent")
    );
    let c1_updated = session_a_updated
        .cards
        .iter()
        .find(|c| c.code == "C-1")
        .ok_or("missing updated C-1")?;
    assert_eq!(c1_updated.id, c1_id);
    assert_eq!(c1_updated.title, "Define backend contracts v2");
    assert_eq!(
        c1_updated.acceptance_criteria.as_deref(),
        Some("cargo clippy & cargo test pass")
    );
    assert_eq!(
        session_a_updated.turns[1]
            .outputs
            .iter()
            .filter(|o| o.kind == OutputKind::Cards)
            .count(),
        1
    );

    // 6. Attempting to move C-2 to InProgress while C-1 is Backlog returns 409 Conflict naming C-1.
    let (conflict_status, conflict_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{}", session_a.id, c2_id),
        Some(serde_json::to_value(UpdateSessionCardRequest {
            keep_unfinished_branch: None,
            later: None,
            preselected: None,
            title: None,
            brief: None,
            acceptance_criteria: None,
            column: Some(BoardColumn::InProgress),
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: None,
            depends_on_codes: None,
            assigned_agent_name: None,
            size: None,
        })?),
    )
    .await?;
    assert_eq!(conflict_status, StatusCode::CONFLICT);
    assert!(conflict_err.detail.contains("C-1"));

    // 7. Move C-1 -> HumanReview -> InProgress (increments sent_back_count == 1) -> Done,
    // then C-2 -> InProgress succeeds with 200 OK.
    let (review_status, _): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{}", session_a.id, c1_id),
        Some(serde_json::to_value(UpdateSessionCardRequest {
            keep_unfinished_branch: None,
            later: None,
            preselected: None,
            title: None,
            brief: None,
            acceptance_criteria: None,
            column: Some(BoardColumn::HumanReview),
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: None,
            depends_on_codes: None,
            assigned_agent_name: None,
            size: None,
        })?),
    )
    .await?;
    assert_eq!(review_status, StatusCode::OK);

    let (send_back_status, session_after_send_back): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{}", session_a.id, c1_id),
        Some(serde_json::to_value(UpdateSessionCardRequest {
            keep_unfinished_branch: None,
            later: None,
            preselected: None,
            title: None,
            brief: None,
            acceptance_criteria: None,
            column: Some(BoardColumn::InProgress),
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: None,
            depends_on_codes: None,
            assigned_agent_name: None,
            size: None,
        })?),
    )
    .await?;
    assert_eq!(send_back_status, StatusCode::OK);
    let c1_after_send_back = session_after_send_back
        .cards
        .iter()
        .find(|c| c.id == c1_id)
        .ok_or("missing C-1 after send-back")?;
    assert_eq!(c1_after_send_back.sent_back_count, 1);

    let (done_status, _): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{}", session_a.id, c1_id),
        Some(serde_json::to_value(UpdateSessionCardRequest {
            keep_unfinished_branch: None,
            later: None,
            preselected: None,
            title: None,
            brief: None,
            acceptance_criteria: None,
            column: Some(BoardColumn::Done),
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: None,
            depends_on_codes: None,
            assigned_agent_name: None,
            size: None,
        })?),
    )
    .await?;
    assert_eq!(done_status, StatusCode::OK);

    let (c2_start_status, session_after_c2): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{}", session_a.id, c2_id),
        Some(serde_json::to_value(UpdateSessionCardRequest {
            keep_unfinished_branch: None,
            later: None,
            preselected: None,
            title: None,
            brief: None,
            acceptance_criteria: None,
            column: Some(BoardColumn::InProgress),
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: None,
            depends_on_codes: None,
            assigned_agent_name: None,
            size: None,
        })?),
    )
    .await?;
    assert_eq!(c2_start_status, StatusCode::OK);
    let c2_started = session_after_c2
        .cards
        .iter()
        .find(|c| c.id == c2_id)
        .ok_or("missing started C-2")?;
    assert_eq!(c2_started.column, BoardColumn::InProgress);

    // 8. Strict session isolation & non-Cards turn rejection on Session B.
    let (get_b_status, fetched_b): (_, Session) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{}", session_b.id),
        None,
    )
    .await?;
    assert_eq!(get_b_status, StatusCode::OK);
    assert!(fetched_b.cards.is_empty());

    let (bad_sync_status, bad_sync_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/sessions/{}/turns/{}/sync-cards",
            session_b.id, verify_turn_id
        ),
        Some(serde_json::to_value(SyncTurnCardsRequest {
            author_name: "QA".to_owned(),
            cards: vec![StructuredCardDraft {
                code: None,
                title: "Should reject".to_owned(),
                brief: "Non-cards turn".to_owned(),
                acceptance_criteria: None,
                tags: vec![],
                depends_on_codes: vec![],
                assigned_agent_name: None,
                group_name: None,
                folder_id: None,
                group_id: None,
                size: Some(CardSize::S),
                later: None,
            }],
        })?),
    )
    .await?;
    assert_eq!(bad_sync_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_sync_err
            .fields
            .iter()
            .any(|f| f.code == "missing_cards_contract")
    );

    daemon.shutdown().await;
    Ok(())
}
