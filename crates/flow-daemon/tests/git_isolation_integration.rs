#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A project's read-only folders reach every node: Claude's command line as a deny rule, never
//! Codex's (its CLI has no write-deny form), and a folder Claude's rules cannot hold fails the
//! Claude node by name. Fake CLIs only.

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
    AgentProfile, AgentRuntimeConfig, CreateAgentProfileRequest, EdgeKind, FlowEdge, FlowGraph,
    FlowId, FlowNode, HarnessId, InvocationBudgets, NodeId, NodeKind, NodePosition, OutputContract,
    PortId, Project, RunDetailsResponse, RunStatus, ToolPermissions, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A CLI shim that writes its arguments to `<rec>/<node id>.rec`, then runs the fake CLI.
fn install_shim(bin: &Path, rec: &Path, binary: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fake = std::fs::canonicalize(manifest.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let (fake, rec) = (fake.display(), rec.display());
    let script = format!(
        "#!/usr/bin/env sh\nfor a in \"$@\"; do echo \"ARG $a\"; done > '{rec}'/\"$FLOW_NODE_ID\".rec\n\
         exec node '{fake}' --provider '{binary}' \"$@\"\n"
    );
    std::fs::write(bin.join(binary), script)?;
    std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let response = daemon.router().oneshot(builder.body(body)?).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    Ok((status, serde_json::from_slice(&bytes)?))
}

async fn agent(daemon: &RunningDaemon, provider: &str, model: &str) -> TestResult<FlowNode> {
    let tools = ToolPermissions {
        read: true,
        edit: true,
        shell: false,
        web: false,
        library_item_ids: Vec::new(),
    };
    let request = CreateAgentProfileRequest {
        project_id: None,
        name: format!("{provider} worker"),
        role: "Worker".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::from(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: "Do the task.".to_owned(),
            tools,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(29),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (status, body) = send(
        daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(request)?),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile: AgentProfile = serde_json::from_value(body)?;
    let kind = NodeKind::Agent {
        agent_id: Some(profile.id),
        overrides: None,
        output_globs: Vec::new(),
        required_output: None,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let id = NodeId::from(format!("{}_node", provider.to_lowercase()));
    Ok(FlowNode {
        label: id.to_string(),
        id,
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: None,
    })
}

/// `start` feeding each agent node, side by side.
fn flow_of(agents: &[FlowNode]) -> FlowGraph {
    let anchor = |id: &str, kind| {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    };
    let edges = (agents.iter()).map(|a| FlowEdge {
        id: format!("e_{}", a.id),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: a.id.clone(),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    });
    let mut nodes = vec![anchor("start", NodeKind::Start {})];
    nodes.extend(agents.iter().cloned());
    nodes.push(anchor("end", NodeKind::End {}));
    FlowGraph {
        id: FlowId::from("flw_read_only"),
        name: "Read only".to_owned(),
        description: String::new(),
        nodes,
        edges: edges.collect(),
        ui_meta: None,
    }
}

async fn run_to_end(
    daemon: &RunningDaemon,
    ws: &Path,
    flow: FlowGraph,
) -> TestResult<RunDetailsResponse> {
    let launch = RunLaunch::Graph {
        flow,
        workspace_root: Some(ws.to_path_buf()),
        session: None,
    };
    let started = daemon
        .state()
        .run_manager
        .start_run(launch)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let (uri, deadline) = (
        format!("/api/runs/{}", started.run_id),
        Instant::now() + Duration::from_secs(30),
    );
    loop {
        let details: RunDetailsResponse =
            serde_json::from_value(send(daemon, Method::GET, &uri, None).await?.1)?;
        if !matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        ) || Instant::now() > deadline
        {
            return Ok(details);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn read_only_folders_reach_claude_as_deny_rules_and_never_codex() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, rec, ws, docs, bad) = (
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
        root.join("docs"),
        root.join("old,docs"),
    );
    for dir in [&bin, &rec, &ws, &docs, &bad] {
        std::fs::create_dir_all(dir)?;
    }
    install_shim(&bin, &rec, "claude")?;
    install_shim(&bin, &rec, "codex")?;
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin.clone()]),
        Duration::from_millis(1_500),
    ));
    let config = DaemonConfig {
        data_dir: root.join("data"),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
    };
    let daemon = start_daemon_with_detector(config, detector).await?;
    let project = json!({ "name": "Ro", "description": "", "root_path": ws });
    let project: Project = serde_json::from_value(
        send(&daemon, Method::POST, "/api/projects", Some(project))
            .await?
            .1,
    )?;
    let folders = format!("/api/projects/{}/folders", project.id);
    let (claude, codex) = (
        agent(&daemon, "ClaudeCode", "claude-sonnet-4-6").await?,
        agent(&daemon, "Codex", "gpt-5.4").await?,
    );

    // (folder linked read-only, nodes run, expected outcome)
    let cases = [
        (&docs, vec![claude.clone(), codex], RunStatus::Succeeded),
        (&bad, vec![claude], RunStatus::Failed),
    ];
    for (folder, nodes, want) in cases {
        let body = json!({ "path": folder, "label": folder.file_name().map(|n| n.to_string_lossy()), "is_primary_output": false, "access": "ReadOnly", "description": "" });
        let (status, linked) = send(&daemon, Method::POST, &folders, Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED, "{linked}");
        let details = run_to_end(&daemon, &ws, flow_of(&nodes)).await?;
        assert_eq!(details.summary.status, want, "{details:?}");
        let claude_node = details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == "claudecode_node");
        if want == RunStatus::Failed {
            let error = claude_node
                .and_then(|n| n.error.clone())
                .unwrap_or_default();
            assert!(error.contains(&bad.display().to_string()), "{error}");
            continue;
        }
        let claude_rec = std::fs::read_to_string(rec.join("claudecode_node.rec"))?;
        let deny = format!("ARG --disallowedTools=Edit(/{}/**)", docs.display());
        assert!(claude_rec.contains(&deny), "{claude_rec}");
        // Codex gets no option naming the folder: only its prompt (after `--`) lists it.
        let codex_rec = std::fs::read_to_string(rec.join("codex_node.rec"))?;
        let options = codex_rec.split("ARG --\n").next().unwrap_or_default();
        assert!(
            !options.contains(&docs.display().to_string()),
            "{codex_rec}"
        );
    }
    daemon.shutdown().await;
    Ok(())
}
