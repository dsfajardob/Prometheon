#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A session step's node on a talk line reaches the agent tool service like any invocation: the
//! tool MCP server in its CLI's MCP config when the CLI takes MCP, the helper on `PATH`
//! otherwise, and neither without a line or when its budget allows no consult. Fake CLIs only.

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
    AgentId, AgentProfile, AgentRuntimeConfig, CreateAgentProfileRequest, EdgeKind, FlowEdge,
    FlowGraph, FlowGraphUiMeta, FlowId, FlowNode, FlowTalkLineDef, HarnessId, InvocationBudgets,
    NodeId, NodeKind, NodePosition, OutputContract, OutputKind, PortId, RunDetailsResponse,
    RunStatus, SessionId, TalkDirection, ToolPermissions, TurnId, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_executor::SessionRunContext, run_manager::RunLaunch,
    start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A CLI shim that records what its process got (arguments, whether a ticket is set, `PATH`,
/// the MCP config it was pointed at) in `<record_dir>/<node id>.rec`, then runs the fake CLI.
fn install_recording_shim(bin_dir: &Path, record_dir: &Path, binary: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let (fixture, record_dir) = (fixture.to_string_lossy(), record_dir.to_string_lossy());
    let script = format!(
        r#"#!/usr/bin/env sh
if [ -n "$FLOW_NODE_ID" ]; then
  rec='{record_dir}'/"$FLOW_NODE_ID".rec
  {{
    for a in "$@"; do echo "ARG $a"; done
    if [ -n "$PROMETHEON_RUN_TICKET" ]; then echo "TICKET set"; else echo "TICKET unset"; fi
    echo "PATH $PATH"
    prev=''
    for a in "$@"; do
      if [ "$prev" = "--mcp-config" ]; then
        echo "MCP-BEGIN"; cat "$a"; echo; echo "MCP-END"
        if [ -n "$PROMETHEON_RUN_TICKET" ] && grep -qF "$PROMETHEON_RUN_TICKET" "$a"; then echo "LEAK"; fi
      fi
      prev="$a"
    done
  }} > "$rec"
fi
exec node '{fixture}' --provider '{binary}' "$@"
"#
    );
    let shim = bin_dir.join(binary);
    std::fs::write(&shim, script)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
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
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    let parsed = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "{uri} ({status}): {err}: {}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn create_agent(
    daemon: &RunningDaemon,
    provider: &str,
    model: &str,
    max_consults: Option<u32>,
) -> TestResult<AgentId> {
    let request = CreateAgentProfileRequest {
        project_id: None,
        name: format!("{provider} worker {max_consults:?}"),
        role: "Worker".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::from(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: "You build things.".to_owned(),
            main_prompt: "Do the task.".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(29),
            max_turns: None,
            max_consults,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (status, agent): (StatusCode, AgentProfile) = send_json(
        daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(request)?),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    Ok(agent.id)
}

fn node(id: &str, kind: NodeKind) -> FlowNode {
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
}

/// `start` feeding each agent node, side by side.
fn flow_of(agents: &[(&str, &AgentId)]) -> FlowGraph {
    let mut nodes = vec![node("start", NodeKind::Start {})];
    let mut edges = Vec::new();
    for (id, agent_id) in agents {
        nodes.push(node(
            id,
            NodeKind::Agent {
                agent_id: Some((*agent_id).clone()),
                overrides: None,
                output_globs: Vec::new(),
                required_output: Some(OutputKind::Text),
            },
        ));
        edges.push(FlowEdge {
            id: format!("e_{id}"),
            source_node: NodeId::from("start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from(*id),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
    }
    nodes.push(node("end", NodeKind::End {}));
    FlowGraph {
        id: FlowId::from("flw_node_tools"),
        name: "Node tools".to_owned(),
        description: String::new(),
        nodes,
        edges,
        ui_meta: None,
    }
}

fn talk_line(from: &str, to: &str, direction: TalkDirection) -> FlowTalkLineDef {
    FlowTalkLineDef {
        id: format!("tl_{from}_{to}"),
        from_node: NodeId::from(from),
        to_node: NodeId::from(to),
        direction: Some(direction),
        turn_id: None,
        enabled: None,
        max_messages: None,
        purpose: None,
        step_overrides: None,
    }
}

#[tokio::test]
async fn talk_line_nodes_get_the_tool_server_or_the_path_helper_and_others_neither() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, bin_dir, rec_dir, workspace) = (
        tmp.path().join("data"),
        tmp.path().join("bin"),
        tmp.path().join("rec"),
        tmp.path().join("ws"),
    );
    for dir in [&bin_dir, &rec_dir, &workspace] {
        std::fs::create_dir_all(dir)?;
    }
    install_recording_shim(&bin_dir, &rec_dir, "claude")?;
    install_recording_shim(&bin_dir, &rec_dir, "codex")?;
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin_dir.clone()]),
        Duration::from_millis(1_500),
    ));
    let daemon = start_daemon_with_detector(
        DaemonConfig {
            data_dir,
            host: "127.0.0.1".to_owned(),
            port: 0,
            max_concurrency: 2,
            static_dir: None,
            allowed_origins: Vec::new(),
        },
        detector,
    )
    .await?;
    let project = serde_json::json!({ "name": "Tools", "description": "", "root_path": workspace });
    let (status, _): (StatusCode, serde_json::Value) =
        send_json(&daemon, Method::POST, "/api/projects", Some(project)).await?;
    assert_eq!(status, StatusCode::CREATED);
    let claude = create_agent(&daemon, "ClaudeCode", "claude-sonnet-4-6", None).await?;
    let codex = create_agent(&daemon, "Codex", "gpt-5.4", None).await?;
    let muted = create_agent(&daemon, "ClaudeCode", "claude-sonnet-4-6", Some(0)).await?;
    let lone = create_agent(&daemon, "ClaudeCode", "claude-sonnet-4-6", Some(3)).await?;
    let mut flow = flow_of(&[
        ("mcp_node", &claude),
        ("path_node", &codex),
        ("muted_node", &muted),
        ("plain_node", &lone),
    ]);
    // One step holds every agent; the flow's talk lines are the only source of the grants.
    let step = serde_json::json!({ "id": "stp_build", "order_index": 0, "title": "Build", "description": "" });
    for n in flow
        .nodes
        .iter_mut()
        .filter(|n| n.id.as_str().ends_with("_node"))
    {
        n.ui_meta = Some(serde_json::from_value(
            serde_json::json!({ "turn_id": "stp_build" }),
        )?);
    }
    flow.ui_meta = Some(FlowGraphUiMeta {
        turns: vec![serde_json::from_value(step)?],
        talk_lines: Some(vec![
            talk_line("mcp_node", "path_node", TalkDirection::TwoWay),
            talk_line("muted_node", "mcp_node", TalkDirection::OneWay),
        ]),
        ..FlowGraphUiMeta::default()
    });
    let session = SessionRunContext {
        session_id: SessionId::new("ses_tools"),
        turn_id: TurnId::new("trn_tools"),
        brief: "Build the thing.".to_owned(),
        card: None,
        repair: None,
    };
    let started = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root: Some(workspace),
            session: Some(session),
        })
        .await
        .map_err(|err| format!("start_run: {err:?}"))?;

    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let uri = format!("/api/runs/{}", started.run_id);
        let (_, details): (StatusCode, RunDetailsResponse) =
            send_json(&daemon, Method::GET, &uri, None).await?;
        let status = details.summary.status;
        if matches!(status, RunStatus::Queued | RunStatus::Running) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        assert_eq!(status, RunStatus::Succeeded, "{details:?}");
        break;
    }

    let record = |id: &str| std::fs::read_to_string(rec_dir.join(format!("{id}.rec")));
    let (mcp, path) = (record("mcp_node")?, record("path_node")?);

    // The CLI that takes MCP: the tool server in its MCP config, the ticket in its env only.
    assert!(mcp.contains("ARG --mcp-config"), "{mcp}");
    assert!(mcp.contains("TICKET set"), "{mcp}");
    let config = mcp
        .split("MCP-BEGIN")
        .nth(1)
        .and_then(|rest| rest.split("MCP-END").next())
        .ok_or("no MCP config recorded")?;
    let config: serde_json::Value = serde_json::from_str(config.trim())?;
    let server = &config["mcpServers"]["prometheon"];
    let command = server["command"].as_str().unwrap_or_default();
    assert!(command.ends_with("prometheon-tool"), "{config}");
    assert_eq!(server["args"], serde_json::json!(["mcp"]));
    assert_eq!(
        server["env"]["PROMETHEON_RUN_TICKET"],
        "${PROMETHEON_RUN_TICKET}"
    );
    assert!(
        !mcp.contains("LEAK"),
        "the ticket reached the MCP config file"
    );

    // The CLI without MCP: the helper's folder first on PATH, the ticket in its env.
    let helper_dir = Path::new(command).parent().ok_or("helper has no folder")?;
    let path_line = path
        .lines()
        .find(|l| l.starts_with("PATH "))
        .unwrap_or_default();
    let first = path_line.trim_start_matches("PATH ").split(':').next();
    assert_eq!(first, Some(helper_dir.to_string_lossy().as_ref()), "{path}");
    assert!(path.contains("TICKET set"), "{path}");
    assert!(!path.contains("--mcp-config"), "{path}");

    // No talk line, or a line whose asker may not consult (every tool removed): no ticket, no
    // tool server, no helper.
    for id in ["plain_node", "muted_node"] {
        let rec = record(id)?;
        assert!(rec.contains("TICKET unset"), "{id}: {rec}");
        assert!(!rec.contains("--mcp-config"), "{id}: {rec}");
        let helper_first = format!("PATH {}", helper_dir.display());
        assert!(!rec.contains(&helper_first), "{id}: {rec}");
    }

    daemon.shutdown().await;
    Ok(())
}
