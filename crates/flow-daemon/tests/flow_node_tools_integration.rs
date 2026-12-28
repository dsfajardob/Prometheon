#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A node on a talk line reaches the agent tool service like any invocation, in a session step
//! and in a plain flow run alike: the tool MCP server in its CLI's MCP config when the CLI takes
//! MCP, the helper on `PATH` otherwise, and neither without a line, when its budget allows no
//! consult, or in a trial run. Fake CLIs only.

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
    AgentId, AgentProfile, AgentRuntimeConfig, CreateAgentProfileRequest, EdgeKind, FlowEdge,
    FlowGraph, FlowGraphUiMeta, FlowId, FlowNode, FlowTalkLineDef, FlowValue, HarnessId,
    InvocationBudgets, InvocationPromptPartsResponse, InvocationRecord, NodeId, NodeKind,
    NodePosition, OutputContract, OutputKind, PortId, PromptPartOrigin,
    PromptPartSourceCategory as C, PromptSourceBreakdownResponse, RunDetailsResponse, RunId,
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
if [ -n "$FLOW_NODE_ID" ]; then
  cat > "$rec.stdin"
  exec node '{fixture}' --provider '{binary}' "$@" < "$rec.stdin"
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
    library_item_ids: Vec<String>,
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
                library_item_ids,
            },
            asset_worker: None,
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

/// A daemon whose `claude` and `codex` are recording shims, with a project on `workspace`.
struct Fixture {
    _tmp: TempDir,
    daemon: RunningDaemon,
    rec_dir: PathBuf,
    workspace: PathBuf,
    library: PathBuf,
}

async fn fixture() -> TestResult<Fixture> {
    let tmp = TempDir::new()?;
    let (data_dir, bin_dir, rec_dir, workspace, library) = (
        tmp.path().join("data"),
        tmp.path().join("bin"),
        tmp.path().join("rec"),
        tmp.path().join("ws"),
        tmp.path().join("lib"),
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
        support::accepted(DaemonConfig {
            data_dir,
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        detector,
    )
    .await?;
    let project = serde_json::json!({ "name": "Tools", "description": "", "root_path": workspace });
    let (status, _): (StatusCode, serde_json::Value) =
        send_json(&daemon, Method::POST, "/api/projects", Some(project)).await?;
    assert_eq!(status, StatusCode::CREATED);
    Ok(Fixture {
        _tmp: tmp,
        daemon,
        rec_dir,
        workspace,
        library,
    })
}

/// Installs one library skill whose body is `body` and returns its item id.
async fn install_skill(fx: &Fixture, body: &str) -> TestResult<String> {
    let dir = fx.library.join("skills/pure");
    std::fs::create_dir_all(&dir)?;
    let skill = format!("---\nname: pure\ndescription: Pure code\n---\n{body}\n");
    std::fs::write(dir.join("SKILL.md"), skill)?;
    let location = fx.library.to_string_lossy().into_owned();
    let body = serde_json::json!({ "location": location });
    let (status, preview): (StatusCode, serde_json::Value) =
        send_json(&fx.daemon, Method::POST, "/api/library/sources", Some(body)).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let item = (preview["items"].as_array().into_iter().flatten())
        .find(|i| i["kind"] == "skill" || i["kind"] == "Skill")
        .ok_or_else(|| format!("no skill scanned: {preview}"))?;
    let (id, source) = (item["id"].as_str(), item["source_id"].as_str());
    let (id, source) = (id.ok_or("no id")?, source.ok_or("no source id")?);
    let install = serde_json::json!({ "location": location, "selected_item_ids": [id] });
    let uri = format!("/api/library/sources/{source}/install");
    let (status, _): (StatusCode, serde_json::Value) =
        send_json(&fx.daemon, Method::POST, &uri, Some(install)).await?;
    assert_eq!(status, StatusCode::OK);
    Ok(id.to_owned())
}

async fn wait_for_success(daemon: &RunningDaemon, run_id: &RunId) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let uri = format!("/api/runs/{run_id}");
        let (_, details): (StatusCode, RunDetailsResponse) =
            send_json(daemon, Method::GET, &uri, None).await?;
        let status = details.summary.status;
        if matches!(status, RunStatus::Queued | RunStatus::Running) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        assert_eq!(status, RunStatus::Succeeded, "{details:?}");
        return Ok(());
    }
}

type Parts = Vec<flow_contracts::ComposedPromptPart>;

/// The system and main prompt parts recorded with the run's invocation of `node`.
async fn prompt_parts(
    daemon: &RunningDaemon,
    run_id: &RunId,
    node: &str,
) -> TestResult<(Parts, Parts)> {
    let uri = format!("/api/runs/{run_id}/invocations");
    let (_, records): (StatusCode, Vec<InvocationRecord>) =
        send_json(daemon, Method::GET, &uri, None).await?;
    let record = (records.into_iter())
        .find(|r| r.node_id.as_str() == node)
        .ok_or_else(|| format!("no invocation of {node}"))?;
    let prompt = record.prompt.unwrap_or_default();
    Ok((prompt.system_parts, prompt.main_parts))
}

/// The main prompt parts recorded with the run's invocation of `node`.
async fn main_parts(daemon: &RunningDaemon, run_id: &RunId, node: &str) -> TestResult<Parts> {
    Ok(prompt_parts(daemon, run_id, node).await?.1)
}

/// Every agent node in one step, so the flow's talk lines are the only source of the grants.
fn in_one_step(flow: &mut FlowGraph, lines: Vec<FlowTalkLineDef>) -> TestResult {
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
        talk_lines: Some(lines),
        ..FlowGraphUiMeta::default()
    });
    Ok(())
}

fn assert_no_tools(id: &str, rec: &str, helper_dir: &Path) {
    assert!(rec.contains("TICKET unset"), "{id}: {rec}");
    assert!(!rec.contains("--mcp-config"), "{id}: {rec}");
    let helper_first = format!("PATH {}", helper_dir.display());
    assert!(!rec.contains(&helper_first), "{id}: {rec}");
}

/// The tool server's command in the MCP config the node's CLI was pointed at.
fn tool_server_command(rec: &str) -> TestResult<String> {
    assert!(rec.contains("ARG --mcp-config"), "{rec}");
    assert!(rec.contains("TICKET set"), "{rec}");
    assert!(
        !rec.contains("LEAK"),
        "the ticket reached the MCP config file"
    );
    let config = rec
        .split("MCP-BEGIN")
        .nth(1)
        .and_then(|rest| rest.split("MCP-END").next())
        .ok_or("no MCP config recorded")?;
    let config: serde_json::Value = serde_json::from_str(config.trim())?;
    let server = &config["mcpServers"]["prometheon"];
    assert_eq!(server["args"], serde_json::json!(["mcp"]));
    assert_eq!(
        server["env"]["PROMETHEON_RUN_TICKET"],
        "${PROMETHEON_RUN_TICKET}"
    );
    let command = server["command"].as_str().unwrap_or_default().to_owned();
    assert!(command.ends_with("prometheon-tool"), "{config}");
    Ok(command)
}

#[tokio::test]
async fn talk_line_nodes_get_the_tool_server_or_the_path_helper_and_others_neither() -> TestResult {
    let fx = fixture().await?;
    let daemon = &fx.daemon;
    let skill = install_skill(&fx, "Prefer pure functions.").await?;
    let claude = create_agent(daemon, "ClaudeCode", "claude-sonnet-4-6", None, Vec::new()).await?;
    let codex = create_agent(daemon, "Codex", "gpt-5.4", None, vec![skill]).await?;
    let muted = create_agent(
        daemon,
        "ClaudeCode",
        "claude-sonnet-4-6",
        Some(0),
        Vec::new(),
    )
    .await?;
    let lone = create_agent(
        daemon,
        "ClaudeCode",
        "claude-sonnet-4-6",
        Some(3),
        Vec::new(),
    )
    .await?;
    let mut flow = flow_of(&[
        ("mcp_node", &claude),
        ("path_node", &codex),
        ("muted_node", &muted),
        ("plain_node", &lone),
    ]);
    in_one_step(
        &mut flow,
        vec![
            talk_line("mcp_node", "path_node", TalkDirection::TwoWay),
            talk_line("muted_node", "mcp_node", TalkDirection::OneWay),
        ],
    )?;
    let session = SessionRunContext {
        session_id: SessionId::new("ses_tools"),
        turn_id: TurnId::new("trn_tools"),
        brief: "Build the thing.".to_owned(),
        card: None,
        repair: None,
        feedback: None,
        no_send_back: std::collections::BTreeSet::new(),
        resume: None,
        breakpoints: None,
        node_overrides: std::collections::BTreeMap::new(),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: std::collections::BTreeSet::new(),
        given: None,
        node_kinds: std::collections::BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
    };
    let started = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root: Some(fx.workspace.clone()),
            session: Some(session),
        })
        .await
        .map_err(|err| format!("start_run: {err:?}"))?;
    wait_for_success(daemon, &started.run_id).await?;
    let rec_dir = &fx.rec_dir;

    let record = |id: &str| std::fs::read_to_string(rec_dir.join(format!("{id}.rec")));
    let (mcp, path) = (record("mcp_node")?, record("path_node")?);

    // The CLI that takes MCP: the tool server in its MCP config, the ticket in its env only.
    let command = tool_server_command(&mcp)?;

    // The CLI without MCP: the helper's folder first on PATH, the ticket in its env.
    let helper_dir = Path::new(&command).parent().ok_or("helper has no folder")?;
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
        assert_no_tools(id, &record(id)?, helper_dir);
    }

    // The CLI without a system prompt got the skill text in front of its task; the recorded
    // prompt holds it once, as its skill part, never inside the main template (SEEN review 1).
    // A node that may not consult is told of no peer.
    let stdin = std::fs::read_to_string(rec_dir.join("path_node.rec.stdin"))?;
    let sent = path.matches("Prefer pure functions.").count()
        + stdin.matches("Prefer pure functions.").count();
    assert_eq!(sent, 1, "{path}\n{stdin}");
    let (system, codex_parts) = prompt_parts(daemon, &started.run_id, "path_node").await?;
    let template = codex_parts
        .iter()
        .find(|p| p.origin == PromptPartOrigin::MainTemplate)
        .ok_or("no main template part")?;
    assert!(
        !template.content.contains("Prefer pure functions."),
        "{codex_parts:?}"
    );
    let skill =
        |p: &&flow_contracts::ComposedPromptPart| p.content.contains("Prefer pure functions.");
    assert_eq!(system.iter().filter(skill).count(), 1, "{system:?}");
    let muted_parts = main_parts(daemon, &started.run_id, "muted_node").await?;
    assert!(
        !muted_parts.iter().any(|p| p.content.contains("ask_agent")),
        "{muted_parts:?}"
    );

    fx.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_plain_flow_run_grants_talk_lines_and_a_trial_run_does_not() -> TestResult {
    let fx = fixture().await?;
    let daemon = &fx.daemon;
    let claude = create_agent(daemon, "ClaudeCode", "claude-sonnet-4-6", None, Vec::new()).await?;
    let codex = create_agent(daemon, "Codex", "gpt-5.4", None, Vec::new()).await?;
    let mut flow = flow_of(&[("mcp_node", &claude), ("path_node", &codex)]);
    let line = talk_line("mcp_node", "path_node", TalkDirection::OneWay);
    in_one_step(&mut flow, vec![line])?;
    let started = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root: Some(fx.workspace.clone()),
            session: None,
        })
        .await
        .map_err(|err| format!("start_run: {err:?}"))?;
    wait_for_success(daemon, &started.run_id).await?;

    // No session: the asker still gets the tool server and its prompt names the peer.
    let record = |id: &str| std::fs::read_to_string(fx.rec_dir.join(format!("{id}.rec")));
    let command = tool_server_command(&record("mcp_node")?)?;
    let parts = main_parts(daemon, &started.run_id, "mcp_node").await?;
    let peers = parts
        .iter()
        .find(|p| p.source.as_deref() == Some("peers"))
        .ok_or_else(|| format!("no peers part: {parts:?}"))?;
    assert_eq!(peers.origin, PromptPartOrigin::RuntimeFooter);
    assert!(peers.content.contains(codex.as_str()), "{peers:?}");
    let stdin = std::fs::read_to_string(fx.rec_dir.join("mcp_node.rec.stdin"))?;
    assert!(stdin.contains("ask_agent"), "{stdin}");
    assert!(stdin.contains(codex.as_str()), "{stdin}");
    // A one-way line: its peer asks no one.
    let helper_dir = Path::new(&command).parent().ok_or("helper has no folder")?;
    assert_no_tools("path_node", &record("path_node")?, helper_dir);

    // A trial run of the same agent: no grant, no tool server, no ticket.
    for entry in std::fs::read_dir(&fx.rec_dir)? {
        std::fs::remove_file(entry?.path())?;
    }
    let trial = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Trial {
            agent_id: claude,
            workspace_root: fx.workspace.clone(),
            brief: "Try it.".to_owned(),
            agent: None,
            lab: None,
            review: None,
        })
        .await
        .map_err(|err| format!("trial: {err:?}"))?;
    wait_for_success(daemon, &trial.run_id).await?;
    let recs: Vec<PathBuf> = (std::fs::read_dir(&fx.rec_dir)?)
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rec"))
        .collect();
    assert_eq!(recs.len(), 1, "{recs:?}");
    for rec in &recs {
        assert_no_tools("trial", &std::fs::read_to_string(rec)?, helper_dir);
    }

    fx.daemon.shutdown().await;
    Ok(())
}

/// FTR-FILES: the project's pinned files open a session worker's prompt by default; an agent
/// whose file turns knowledge off, a node the session turns off, and a trial get none.
#[tokio::test]
async fn pinned_context_files_reach_default_agents_only() -> TestResult {
    let fx = fixture().await?;
    let daemon = &fx.daemon;
    let on = create_agent(
        daemon,
        "ClaudeCode",
        "claude-sonnet-4-6",
        Some(3),
        Vec::new(),
    )
    .await?;
    let off = {
        let request = CreateAgentProfileRequest {
            project_id: None,
            name: "No knowledge".to_owned(),
            role: "Worker".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::from("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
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
                asset_worker: None,
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(29),
                max_turns: None,
                max_consults: Some(3),
            },
            ui_meta: Some(flow_contracts::AgentUiMetadata {
                knowledge_enabled: Some(false),
                ..flow_contracts::AgentUiMetadata::default()
            }),
            loop_guard: None,
        };
        let body = Some(serde_json::to_value(request)?);
        let (status, agent): (StatusCode, AgentProfile) =
            send_json(daemon, Method::POST, "/api/agents", body).await?;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            agent.ui_meta.as_ref().and_then(|m| m.knowledge_enabled),
            Some(false)
        );
        agent.id
    };
    let store = daemon.state().workspaces.open(&fx.workspace).await?;
    sqlx::query(
        "INSERT INTO context_files (id, filename, file_type, source_json, blake3, size_bytes,
             text_size, pinned, created_at_utc_ms, updated_at_utc_ms, text_body)
         VALUES ('ctx_1', 'rules.md', 'markdown', '{\"kind\":\"upload\"}', 'h', 24, 24, 1, 1, 1,
             'Indent with four spaces.')",
    )
    .execute(store.db().pool())
    .await?;
    let flow = flow_of(&[("on_node", &on), ("off_node", &off), ("muted_node", &on)]);
    let muted = flow_contracts::AgentOverride {
        knowledge_enabled: Some(false),
        ..flow_contracts::AgentOverride::default()
    };
    let session = SessionRunContext {
        session_id: SessionId::new("ses_files"),
        turn_id: TurnId::new("trn_files"),
        brief: "Build the thing.".to_owned(),
        card: None,
        repair: None,
        feedback: None,
        no_send_back: std::collections::BTreeSet::new(),
        resume: None,
        breakpoints: None,
        node_overrides: std::collections::BTreeMap::from([(NodeId::new("muted_node"), muted)]),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: std::collections::BTreeSet::new(),
        given: None,
        node_kinds: std::collections::BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        session_flow: None,
        round_report: None,
        folder_bases: Default::default(),
        art_direction: None,
    };
    let started = (daemon.state().run_manager)
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root: Some(fx.workspace.clone()),
            session: Some(session),
        })
        .await
        .map_err(|err| format!("start_run: {err:?}"))?;
    wait_for_success(daemon, &started.run_id).await?;
    let pinned = "## Project context file: rules.md\nIndent with four spaces.";
    // What the CLI was given: its arguments, and its stdin when the prompt goes there.
    let record = |id: &str| -> std::io::Result<String> {
        let args = std::fs::read_to_string(fx.rec_dir.join(format!("{id}.rec")))?;
        let stdin = std::fs::read_to_string(fx.rec_dir.join(format!("{id}.rec.stdin")));
        Ok(format!("{args}{}", stdin.unwrap_or_default()))
    };
    for (node, gets) in [
        ("on_node", true),
        ("off_node", false),
        ("muted_node", false),
    ] {
        let parts = main_parts(daemon, &started.run_id, node).await?;
        let first = parts
            .first()
            .filter(|p| p.origin == PromptPartOrigin::PinnedContext);
        assert_eq!(
            first.map(|p| p.content.as_str()),
            gets.then_some(pinned),
            "{node}: {parts:?}"
        );
        let cli = record(node)?;
        assert_eq!(
            cli.contains("Indent with four spaces."),
            gets,
            "{node}: {cli}"
        );
    }

    // A trial of the default agent: no pinned file.
    for entry in std::fs::read_dir(&fx.rec_dir)? {
        std::fs::remove_file(entry?.path())?;
    }
    let trial = (daemon.state().run_manager)
        .start_run(RunLaunch::Trial {
            agent_id: on,
            workspace_root: fx.workspace.clone(),
            brief: "Try it.".to_owned(),
            agent: None,
            lab: None,
            review: None,
        })
        .await
        .map_err(|err| format!("trial: {err:?}"))?;
    wait_for_success(daemon, &trial.run_id).await?;
    for entry in std::fs::read_dir(&fx.rec_dir)? {
        let text = std::fs::read_to_string(entry?.path())?;
        assert!(!text.contains("Indent with four spaces."), "{text}");
    }
    fx.daemon.shutdown().await;
    Ok(())
}

/// Installs a skill-only plugin (no server, so no tool paragraph for a CLI without MCP) and
/// turns it on for the fixture's project.
async fn install_skill_plugin(fx: &Fixture, id: &str, skill: &str) -> TestResult {
    let dir = fx.library.join(format!("plugins/{id}"));
    std::fs::create_dir_all(&dir)?;
    let manifest = serde_json::json!({
        "schema_version": 2, "plugin_id": id, "name": "Notes kit", "version": "1.0.0",
        "description": "A skill.", "capabilities": ["skill"], "env_names": [],
        "settings_schema": [], "skill_file": "SKILL.md", "host_api": { "min": 1, "max": 1 }
    });
    std::fs::write(dir.join("prometheon-plugin.json"), manifest.to_string())?;
    std::fs::write(dir.join("SKILL.md"), format!("{skill}\n"))?;
    let source = serde_json::json!({ "kind": "local_folder", "path": dir });
    let (status, shown): (StatusCode, serde_json::Value) = send_json(
        &fx.daemon,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{shown}");
    let install = serde_json::json!({
        "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"],
    });
    let (status, body): (StatusCode, serde_json::Value) = send_json(
        &fx.daemon,
        Method::POST,
        "/api/plugins/install",
        Some(install),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let on = serde_json::json!({ "scope": { "kind": "project", "workspace": fx.workspace }, "enabled": true });
    let uri = format!("/api/plugins/{id}/enablement");
    let response = daemon_send(&fx.daemon, Method::PUT, &uri, on).await?;
    assert_eq!(response, StatusCode::NO_CONTENT);
    Ok(())
}

/// A request whose answer has no body to read.
async fn daemon_send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: serde_json::Value,
) -> TestResult<StatusCode> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    Ok(daemon.router().oneshot(request).await?.status())
}

/// SEEN review 1 and 8: the same agent with the same library skill and plugin skill counts the
/// same prompt run by a CLI with a system prompt (Claude) and by one without (Codex), whose
/// skills go in front of its task: each skill's text is recorded once, the flow step is the
/// template's own words, the text handed into its `{{brief}}` slot is a part of its own, and
/// the summary sums each piece once.
#[tokio::test]
async fn a_cli_without_a_system_prompt_counts_each_text_once() -> TestResult {
    let fx = fixture().await?;
    let daemon = &fx.daemon;
    let skill = install_skill(&fx, "Prefer pure functions.").await?;
    install_skill_plugin(&fx, "notes-kit", "Write down what you decide.").await?;
    let agent = async |provider: &str, model: &str| -> TestResult<AgentId> {
        let body = serde_json::json!({
            "name": format!("Porter {provider}"), "role": "Worker",
            "runtime": {
                "runtime_kind": "cli_harness", "provider": provider, "model": model,
                "system_prompt": "You port code.", "main_prompt": "Execute {{brief}}",
                "tools": { "read": true, "edit": true, "shell": false, "web": false,
                    "library_item_ids": [skill.clone()] }
            },
            "output_contract": { "kind": "any" },
            "budgets": { "timeout_secs": 30 }
        });
        let (status, made): (StatusCode, AgentProfile) =
            send_json(daemon, Method::POST, "/api/agents", Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED);
        Ok(made.id)
    };
    let (claude, codex) = (
        agent("ClaudeCode", "claude-sonnet-4-6").await?,
        agent("Codex", "gpt-5.4").await?,
    );
    let brief = "Port the date parser to Rust and keep its tests";
    let mut flow = flow_of(&[("claude_node", &claude), ("codex_node", &codex)]);
    flow.nodes.push(node(
        "input",
        NodeKind::Input {
            value: FlowValue::Text(brief.to_owned()),
        },
    ));
    for edge in &mut flow.edges {
        edge.source_node = NodeId::from("input");
        edge.source_port = PortId::from(ports::INPUT_OUT);
    }
    let started = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root: Some(fx.workspace.clone()),
            session: None,
        })
        .await
        .map_err(|err| format!("start_run: {err:?}"))?;
    wait_for_success(daemon, &started.run_id).await?;
    let run = &started.run_id;

    let counted = async |node: &str| -> TestResult<InvocationPromptPartsResponse> {
        let uri = format!("/api/runs/{run}/prompt-parts?node_id={node}");
        let (status, mut all): (StatusCode, Vec<InvocationPromptPartsResponse>) =
            send_json(daemon, Method::GET, &uri, None).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(all.len(), 1, "{all:?}");
        all.pop().ok_or_else(|| "no counted invocation".into())
    };
    let (by_claude, by_codex) = (counted("claude_node").await?, counted("codex_node").await?);
    let shape = |r: &InvocationPromptPartsResponse| {
        let mut parts: Vec<_> = (r.parts.iter()).map(|p| (p.category, p.tokens)).collect();
        parts.sort();
        parts
    };
    assert_eq!(
        shape(&by_claude),
        shape(&by_codex),
        "{by_claude:?}\n{by_codex:?}"
    );
    assert_eq!(by_claude.total_tokens, by_codex.total_tokens);
    for r in [&by_claude, &by_codex] {
        let of = |c: C| (r.parts.iter()).filter(|p| p.category == c).count();
        assert_eq!((of(C::LibrarySkill), of(C::PluginSkill)), (1, 1), "{r:?}");
        let plugin = (r.parts.iter()).find(|p| p.category == C::PluginSkill);
        assert_eq!(plugin.and_then(|p| p.item.as_deref()), Some("notes-kit"));
    }

    // Each text is in the Codex record once: the skills as their parts, the step's own words as
    // the flow part, the brief as the text handed into its slot.
    let (system, main) = prompt_parts(daemon, run, "codex_node").await?;
    let all: Vec<_> = system.iter().chain(&main).collect();
    for text in [
        "Prefer pure functions.",
        "Write down what you decide.",
        brief,
    ] {
        let holding = all.iter().filter(|p| p.content.contains(text)).count();
        assert_eq!(holding, 1, "{text}: {all:?}");
    }
    let sent: Vec<_> = (main.iter())
        .filter(|p| {
            matches!(
                p.origin,
                PromptPartOrigin::MainTemplate | PromptPartOrigin::HandedInput
            )
        })
        .map(|p| (p.origin, p.source.as_deref(), p.content.as_str()))
        .collect();
    assert_eq!(
        sent,
        [
            (PromptPartOrigin::MainTemplate, None, "Execute "),
            (PromptPartOrigin::HandedInput, Some("brief"), brief),
        ]
    );

    // The summary sums each piece once: twice the one run's parts.
    let uri = "/api/prompt-parts/summary?days=30";
    let (status, summary): (StatusCode, PromptSourceBreakdownResponse) =
        send_json(daemon, Method::GET, uri, None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary.invocations, 2);
    assert_eq!(summary.total_tokens, by_claude.total_tokens * 2);
    let sum_of = |c: C| {
        (summary.shares.iter())
            .filter(|s| s.category == c)
            .map(|s| s.tokens)
            .sum::<u64>()
    };
    let one = |c: C| {
        (by_claude.parts.iter())
            .filter(|p| p.category == c)
            .map(|p| p.tokens)
            .sum::<u64>()
    };
    for c in [C::LibrarySkill, C::PluginSkill, C::Flow, C::Handoff] {
        assert_eq!(sum_of(c), one(c) * 2, "{c:?}: {summary:?}");
    }
    fx.daemon.shutdown().await;
    Ok(())
}
