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
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AgentRuntimeConfig, CreateAgentProfileRequest, CreateProjectRequest,
    CreateSessionRequest, CreateSessionTurnInput, EdgeKind, EventFilter, EventStore, FlowEdge,
    FlowGraph, FlowId, FlowNode, FlowValue, FolderAccessMode, HarnessId, InvocationBudgets,
    LibraryItemKind, LibraryScanPreview, LibrarySourceRecord, LinkedFolderInput, NodeId, NodeKind,
    NodePosition, OutputContract, OutputKind, PortId, Project, PromptPartOrigin,
    RunDetailsResponse, RunStatus, Session, SessionStatus, StartRunRequest, StartRunResponse,
    ToolPermissions, TurnOutputRequirement, TurnOutputSpec, UpdateProjectRequest,
    UpdateSessionRequest, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, db::WORKSPACE_SCHEMA_VERSION,
    start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::Row;
use tempfile::TempDir;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 16 * 1024 * 1024;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn nz(v: u32) -> NonZeroU32 {
    NonZeroU32::new(v).unwrap_or(NonZeroU32::MIN)
}

fn fake_cli_provider_script() -> TestResult<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    Ok(std::fs::canonicalize(
        manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?)
}

fn install_fake_cli_shim(bin_dir: &Path, binary_name: &str) -> TestResult {
    let fixture = fake_cli_provider_script()?;
    let fixture_str = fixture.to_string_lossy();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shim_path = bin_dir.join(binary_name);
        let script = format!(
            "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{binary_name}' \"$@\"\n"
        );
        std::fs::write(&shim_path, script)?;
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(windows)]
    {
        let shim_path = bin_dir.join(format!("{binary_name}.cmd"));
        let script = format!("@node \"{fixture_str}\" --provider {binary_name} %*\r\n");
        std::fs::write(&shim_path, script)?;
    }
    Ok(())
}

async fn start_test_daemon(data_dir: &Path, bin_dir: &Path) -> TestResult<RunningDaemon> {
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin_dir.to_path_buf()]),
        Duration::from_millis(1_500),
    ));
    Ok(start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        detector,
    )
    .await?)
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let request = match body {
        Some(payload) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&payload)?))?,
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "decode failed for {uri} ({status}): {err}; raw='{}'",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn poll_run_until_terminal(
    daemon: &RunningDaemon,
    run_id: &str,
    timeout: Duration,
) -> TestResult<RunDetailsResponse> {
    let deadline = Instant::now() + timeout;
    loop {
        let (status, details): (StatusCode, RunDetailsResponse) =
            send_json(daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
        assert_eq!(status, StatusCode::OK);
        if !matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        ) {
            return Ok(details);
        }
        if Instant::now() >= deadline {
            return Err(format!("run '{run_id}' did not finish within {timeout:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn build_single_agent_flow(flow_id: &str, agent_id: &flow_contracts::AgentId) -> FlowGraph {
    let start_kind = NodeKind::Start {};
    let (s_in, s_out) = default_ports_for_kind(&start_kind);
    let input_kind = NodeKind::Input {
        value: FlowValue::Text("Implement instruction test".to_owned()),
    };
    let (i_in, i_out) = default_ports_for_kind(&input_kind);
    let agent_kind = NodeKind::Agent {
        agent_id: Some(agent_id.clone()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(OutputKind::Text),
    };
    let (a_in, a_out) = default_ports_for_kind(&agent_kind);
    let end_kind = NodeKind::End {};
    let (e_in, e_out) = default_ports_for_kind(&end_kind);

    FlowGraph {
        id: FlowId::from(flow_id),
        name: "Instruction Flow".to_owned(),
        description: "Single agent flow for instruction injection test".to_owned(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 0.0, y: 0.0 },
                kind: start_kind,
                inputs: s_in,
                outputs: s_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("brief"),
                label: "Brief".to_owned(),
                position: NodePosition { x: 120.0, y: 0.0 },
                kind: input_kind,
                inputs: i_in,
                outputs: i_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("builder"),
                label: "Builder".to_owned(),
                position: NodePosition { x: 260.0, y: 0.0 },
                kind: agent_kind,
                inputs: a_in,
                outputs: a_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("end"),
                label: "End".to_owned(),
                position: NodePosition { x: 400.0, y: 0.0 },
                kind: end_kind,
                inputs: e_in,
                outputs: e_out,
                ui_meta: None,
            },
        ],
        edges: vec![
            FlowEdge {
                id: "e1".to_owned(),
                source_node: NodeId::from("start"),
                source_port: PortId::from(ports::START_OUT),
                target_node: NodeId::from("builder"),
                target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
            FlowEdge {
                id: "e2".to_owned(),
                source_node: NodeId::from("brief"),
                source_port: PortId::from(ports::INPUT_OUT),
                target_node: NodeId::from("builder"),
                target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
        ],
        ui_meta: None,
    }
}

#[tokio::test]
async fn live_core_instruction_edit_and_4_layer_composed_prompt_persisted_on_runs() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("project-ws");
    let linked_docs_dir = tmp.path().join("linked-docs");
    let lib_dir = tmp.path().join("local-library");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;
    tokio::fs::create_dir_all(&linked_docs_dir).await?;
    tokio::fs::create_dir_all(lib_dir.join("skills/rust-discipline")).await?;

    tokio::fs::write(
        lib_dir.join("skills/rust-discipline/SKILL.md"),
        "---\nname: rust-discipline\ndescription: Pure functional Rust\n---\nPrefer pure functions over side effects.\n",
    )
    .await?;
    tokio::fs::write(
        lib_dir.join("AGENTS.md"),
        "---\nname: no-secrets\n---\nNever commit secret values.\n",
    )
    .await?;

    install_fake_cli_shim(&bin_dir, "claude")?;
    let daemon = start_test_daemon(&data_dir, &bin_dir).await?;

    // 1. Create project + add a second linked folder + set initial core_instruction.
    let (st, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Prometheon Core".to_owned(),
            description: "Workspace for instruction composition".to_owned(),
            root_path: project_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _folder_resp): (StatusCode, serde_json::Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(serde_json::to_value(LinkedFolderInput {
            id: None,
            path: linked_docs_dir.clone(),
            label: "Design Docs".to_owned(),
            is_primary_output: false,
            access: FolderAccessMode::ReadOnly,
            description: "Architecture references".to_owned(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: None,
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: None,
            preview_first_start_warned_at_utc_ms: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: None,
            link_status: None,
            confirm_git_init: None,
            asset_rules: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    // 2. Scan and install the local library skills & rules.
    let lib_loc = lib_dir.to_string_lossy().into_owned();
    let (st, preview): (StatusCode, LibraryScanPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources",
        Some(json!({ "location": lib_loc })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let skill_item = preview
        .items
        .iter()
        .find(|i| i.kind == LibraryItemKind::Skill)
        .ok_or("missing scanned Skill item")?
        .clone();
    let rule_item = preview
        .items
        .iter()
        .find(|i| i.kind == LibraryItemKind::Rule)
        .ok_or("missing scanned Rule item")?
        .clone();
    let skill_id = skill_item.id.as_str().to_owned();
    let rule_id = rule_item.id.as_str().to_owned();

    let (st, _installed): (StatusCode, LibrarySourceRecord) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/library/sources/{}/install", skill_item.source_id),
        Some(json!({
            "location": lib_dir.to_string_lossy(),
            "selected_item_ids": [skill_id, rule_id]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // 3. Create agent with system_prompt + attached skill & rule library_item_ids.
    let (st, agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(CreateAgentProfileRequest {
            project_id: Some(project.id.clone()),
            name: "Lead Builder".to_owned(),
            role: "Rust Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::from("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: None,
                system_prompt: "You are a disciplined Rust architect.".to_owned(),
                main_prompt: "Execute {{brief}}".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: false,
                    web: false,
                    library_item_ids: vec![skill_id.clone(), rule_id.clone()],
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: nz(30),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: None,
            loop_guard: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _patched_v1): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: None,
            asset_output_subdir: None,
            linked_folders: None,
            core_instruction: Some("## Global rules\nINITIAL_INSTRUCTION_V1\n".to_owned()),
            settings: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // 4. Persist flow & launch Run 1 via StartRunRequest { project_id: Some(...), workspace_root: None }.
    let flow = build_single_agent_flow("flw_instr_test", &agent.id);
    let (st, _saved): (StatusCode, serde_json::Value) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_instr_test",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let (st, run1): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_instr_test/runs",
        Some(serde_json::to_value(StartRunRequest {
            workspace_root: None,
            project_id: Some(project.id.clone()),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);

    let details1 =
        poll_run_until_terminal(&daemon, run1.run_id.as_str(), Duration::from_secs(15)).await?;
    assert_eq!(details1.summary.status, RunStatus::Succeeded);

    let out1 = tokio::fs::read_to_string(project_dir.join("agent-output.md")).await?;
    assert!(
        out1.contains("You are a disciplined Rust architect."),
        "{out1}"
    );
    assert!(out1.contains("INITIAL_INSTRUCTION_V1"), "{out1}");
    assert!(out1.contains("## Project Folders"), "{out1}");
    assert!(out1.contains("Design Docs"), "{out1}");
    assert!(
        out1.contains("Prefer pure functions over side effects."),
        "{out1}"
    );
    assert!(out1.contains("Never commit secret values."), "{out1}");

    let builder1 = details1
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "builder")
        .ok_or("missing builder node snapshot")?;
    let composed1 = builder1
        .composed_prompt
        .as_ref()
        .ok_or("missing composed_prompt on Run 1 builder snapshot")?;
    assert_eq!(composed1.parts.len(), 5, "{composed1:?}");
    assert_eq!(composed1.parts[0].origin, PromptPartOrigin::AgentSystem);
    assert_eq!(composed1.parts[0].source.as_deref(), Some("Lead Builder"));
    assert_eq!(
        composed1.parts[1].origin,
        PromptPartOrigin::ProjectInstruction
    );
    assert_eq!(
        composed1.parts[1].source.as_deref(),
        Some("Prometheon Core")
    );
    assert!(
        composed1.parts[1]
            .content
            .contains("INITIAL_INSTRUCTION_V1")
    );
    assert_eq!(composed1.parts[2].origin, PromptPartOrigin::ProjectFolders);
    assert_eq!(
        composed1.parts[2].source.as_deref(),
        Some("2 linked folders")
    );
    assert!(composed1.parts[2].content.contains("Design Docs"));
    assert_eq!(composed1.parts[3].origin, PromptPartOrigin::SkillsAndRules);
    assert_eq!(composed1.parts[4].origin, PromptPartOrigin::SkillsAndRules);
    let skill_sources: Vec<&str> = composed1
        .parts
        .iter()
        .skip(3)
        .filter_map(|p| p.source.as_deref())
        .collect();
    assert!(
        skill_sources.contains(&"rust-discipline"),
        "{skill_sources:?}"
    );
    assert!(skill_sources.contains(&"no-secrets"), "{skill_sources:?}");

    // 5. Edit core_instruction live -> next run immediately picks up V2 without touching flow.
    let (st, _patched_v2): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: None,
            asset_output_subdir: None,
            linked_folders: None,
            core_instruction: Some("## Global rules\nLIVE_UPDATED_INSTRUCTION_V2\n".to_owned()),
            settings: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let (st, run2): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_instr_test/runs",
        Some(serde_json::to_value(StartRunRequest {
            workspace_root: Some(project_dir.clone()),
            project_id: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);

    let details2 =
        poll_run_until_terminal(&daemon, run2.run_id.as_str(), Duration::from_secs(15)).await?;
    assert_eq!(details2.summary.status, RunStatus::Succeeded);

    let out2 = tokio::fs::read_to_string(project_dir.join("agent-output.md")).await?;
    assert!(out2.contains("LIVE_UPDATED_INSTRUCTION_V2"), "{out2}");
    assert!(!out2.contains("INITIAL_INSTRUCTION_V1"), "{out2}");

    let builder2 = details2
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "builder")
        .ok_or("missing builder node snapshot on Run 2")?;
    let composed2 = builder2
        .composed_prompt
        .as_ref()
        .ok_or("missing composed_prompt on Run 2")?;
    assert!(
        composed2.parts[1]
            .content
            .contains("LIVE_UPDATED_INSTRUCTION_V2")
    );
    assert!(!composed2.rendered.contains("INITIAL_INSTRUCTION_V1"));

    daemon.shutdown().await;
    Ok(())
}

async fn create_session_with_status(
    daemon: &RunningDaemon,
    project_id: &flow_contracts::ProjectId,
    title: &str,
    status: SessionStatus,
) -> TestResult<Session> {
    let (st, created): (StatusCode, Session) = send_json(
        daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project_id.clone()),
            flow_id: None,
            project_name: None,
            title: title.to_owned(),
            brief: "Session brief".to_owned(),
            yolo_enabled: false,
            turns: vec![CreateSessionTurnInput {
                title: "Turn 1".to_owned(),
                round: 1,
                requires: String::new(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: Some(OutputKind::Text),
                    description: String::new(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: Vec::new(),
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
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, updated): (StatusCode, Session) = send_json(
        daemon,
        Method::PATCH,
        &format!("/api/sessions/{}", created.id),
        Some(serde_json::to_value(UpdateSessionRequest {
            title: None,
            flow_id: None,
            status: Some(status),
            yolo_enabled: None,
            delivered_round: None,
            current_round: None,
            delivery_policy: None,
            commit_author_mode: None,
            active_turn_id: None,
            after_restart: None,
            max_parallel_cards: None,
            reset_max_parallel_cards: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(updated.status, status);
    Ok(updated)
}

#[tokio::test]
async fn updating_core_instruction_appends_timeline_spans_to_active_sessions_and_emits_event()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("timeline-ws");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;

    let daemon = start_test_daemon(&data_dir, &bin_dir).await?;
    let (st, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Timeline Project".to_owned(),
            description: String::new(),
            root_path: project_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let running_ses =
        create_session_with_status(&daemon, &project.id, "Running Ses", SessionStatus::Running)
            .await?;
    let needs_you_ses = create_session_with_status(
        &daemon,
        &project.id,
        "NeedsYou Ses",
        SessionStatus::NeedsYou,
    )
    .await?;
    let paused_ses =
        create_session_with_status(&daemon, &project.id, "Paused Ses", SessionStatus::Paused)
            .await?;
    let completed_ses = create_session_with_status(
        &daemon,
        &project.id,
        "Completed Ses",
        SessionStatus::Completed,
    )
    .await?;

    let ws_paths = WorkspacePaths::of(&project_dir);
    let ws_db = WorkspaceDb::connect(&ws_paths.store_db).await?;
    let seq_before = ws_db.event_store().last_seq().await?;

    // Unchanged core_instruction must NOT record timeline spans or emit events.
    let (st, _): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: Some("Updated description only".to_owned()),
            asset_output_subdir: None,
            linked_folders: None,
            core_instruction: Some(project.core_instruction.clone()),
            settings: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let count_unchanged: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_timeline_spans")
        .fetch_one(ws_db.pool())
        .await?;
    assert_eq!(count_unchanged, 0);
    assert_eq!(ws_db.event_store().last_seq().await?, seq_before);

    // Changing core_instruction records InstructionUpdated spans for Running/NeedsYou/Paused only.
    let (st, _): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: None,
            asset_output_subdir: None,
            linked_folders: None,
            core_instruction: Some("## Global rules\nAlways check invariants.\n".to_owned()),
            settings: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let span_rows = sqlx::query(
        "SELECT session_id, kind, label, start_utc_ms, end_utc_ms
         FROM session_timeline_spans
         ORDER BY session_id ASC",
    )
    .fetch_all(ws_db.pool())
    .await?;
    assert_eq!(span_rows.len(), 3);

    let mut span_session_ids = Vec::new();
    for row in &span_rows {
        let sid: String = row.try_get("session_id")?;
        let kind: String = row.try_get("kind")?;
        let label: String = row.try_get("label")?;
        let start_ms: i64 = row.try_get("start_utc_ms")?;
        let end_ms: i64 = row.try_get("end_utc_ms")?;
        assert_eq!(kind, "InstructionUpdated");
        assert!(!label.trim().is_empty());
        assert!(start_ms > 0 && start_ms == end_ms);
        span_session_ids.push(sid);
    }
    assert!(span_session_ids.contains(&running_ses.id.as_str().to_owned()));
    assert!(span_session_ids.contains(&needs_you_ses.id.as_str().to_owned()));
    assert!(span_session_ids.contains(&paused_ses.id.as_str().to_owned()));
    assert!(!span_session_ids.contains(&completed_ses.id.as_str().to_owned()));

    let events = ws_db
        .event_store()
        .replay(&EventFilter::default(), seq_before, 50)
        .await?;
    assert_eq!(events.len(), 3);
    let event_sids: Vec<String> = events
        .iter()
        .filter_map(|e| e.session_id.as_ref().map(|id| id.as_str().to_owned()))
        .collect();
    assert!(event_sids.contains(&running_ses.id.as_str().to_owned()));
    assert!(event_sids.contains(&needs_you_ses.id.as_str().to_owned()));
    assert!(event_sids.contains(&paused_ses.id.as_str().to_owned()));

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn workspace_migration_epc003_node_composed_prompt_is_idempotent() -> TestResult {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());

    let db1 = WorkspaceDb::connect(&paths.store_db).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(db1.pool())
        .await?;
    assert_eq!(version, WORKSPACE_SCHEMA_VERSION);

    let has_col: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('node_runs') WHERE name = 'composed_prompt_json'",
    )
    .fetch_optional(db1.pool())
    .await?;
    assert_eq!(has_col, Some(1));

    // Reconnecting runs migrations again without error.
    let db2 = WorkspaceDb::connect(&paths.store_db).await?;
    let has_spans: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'session_timeline_spans'",
    )
    .fetch_optional(db2.pool())
    .await?;
    assert_eq!(has_spans.as_deref(), Some("session_timeline_spans"));
    Ok(())
}
