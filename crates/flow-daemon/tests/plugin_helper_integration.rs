#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The helper's plugin form (PLUGHOST-05): a CLI without MCP and a Code node call a tool of the
//! echo fixture plugin through the daemon where the plugin is on for them, and nowhere else.
//! Fake CLIs only.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentToolName, CodeLanguage, EdgeKind, EffectivePlugin, FlowEdge, FlowGraph, FlowId, FlowNode,
    LibrarySourceId, NodeId, NodeKind, NodePosition, OutputContract, OutputKind, PluginId,
    PluginRunKind, PortId, RunId, ToolGrantSet, WorkspacePaths, default_ports_for_kind, ports,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, ToolContext, plugin_context::SavedPluginLayers, run_manager::RunLaunch,
    start_daemon_with_detector,
};
use flow_engine::library_inject::RunPlugin;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Node script: calls `<tool>` of the echo plugin on `/mcp` with the env ticket, writes the answer
/// to the file named by its first argument and prints it.
fn caller(tool: &str, args: &str) -> String {
    format!(
        r#"fetch(process.env.PROMETHEON_TOOL_URL,{{method:"POST",headers:{{authorization:"Bearer "+process.env.PROMETHEON_RUN_TICKET,"content-type":"application/json"}},body:JSON.stringify({{jsonrpc:"2.0",id:1,method:"tools/call",params:{{name:"plugin_tool",arguments:{{plugin_id:"echo-plugin",tool:"{tool}",arguments:{args}}}}}}})}}).then(r=>r.text()).then(t=>{{require("fs").writeFileSync(process.argv[1],t);console.log(t)}})"#
    )
}

fn node(id: &str, kind: NodeKind) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let (label, position, ui_meta) = (id.to_owned(), NodePosition::default(), None);
    let id = NodeId::from(id);
    FlowNode {
        id,
        label,
        position,
        kind,
        inputs,
        outputs,
        ui_meta,
    }
}

fn edge(to: &str) -> FlowEdge {
    FlowEdge {
        id: format!("e_{to}"),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: NodeId::from(to),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

#[tokio::test]
async fn plugin_tools_reach_a_cli_without_mcp_and_a_code_node_only_where_the_plugin_is_on()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, out, ws) = (root.join("bin"), root.join("out"), root.join("ws"));
    for d in [&bin, &out, &ws] {
        std::fs::create_dir_all(d)?;
    }
    let fixtures =
        std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"))?;
    // `codex` (no MCP): records its arguments and, with a ticket, calls the echo and where tools.
    let shim = format!(
        "#!/bin/sh\nif [ -n \"$FLOW_NODE_ID\" ]; then\n  for a in \"$@\"; do echo \"ARG $a\"; done > '{o}/args'\n  [ -n \"$PROMETHEON_RUN_TICKET\" ] && node -e '{js}' '{o}/agent.json' >/dev/null && node -e '{wh}' '{o}/where.json' >/dev/null\nfi\nexec node '{f}/fake-cli-provider.mjs' --provider codex \"$@\"\n",
        o = out.display(),
        js = caller("echo", r"{x:1}"),
        wh = caller("where", "{}"),
        f = fixtures.display()
    );
    std::fs::write(bin.join("codex"), shim)?;
    std::fs::set_permissions(bin.join("codex"), std::fs::Permissions::from_mode(0o755))?;
    let detector =
        HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_millis(1_500));
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    let call = async |m: Method, uri: &str, body: Value, auth: Option<&str>| -> TestResult<Value> {
        let mut req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = auth {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let resp = d
            .router()
            .oneshot(req.body(Body::from(body.to_string()))?)
            .await?;
        Ok(
            serde_json::from_slice(&to_bytes(resp.into_body(), 4 << 20).await?)
                .unwrap_or(Value::Null),
        )
    };

    // The echo fixture, installed, approved and on for the project.
    let source = json!({ "kind": "local_folder", "path": fixtures.join("plugins/echo-plugin") });
    let shown = call(Method::POST, "/api/plugins/preview", source.clone(), None).await?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    let installed = call(Method::POST, "/api/plugins/install", install, None).await?;
    let source_id = installed["record"]["source_id"]
        .as_str()
        .ok_or("not installed")?
        .to_owned();
    // Two projects with the plugin on: a plain folder and a Git repository.
    let git_ws = root.join("git_ws");
    std::fs::create_dir_all(&git_ws)?;
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "i",
        ],
    ] {
        let mut git = std::process::Command::new("git");
        git.args(args)
            .current_dir(&git_ws)
            .stdin(std::process::Stdio::null());
        assert!(git.status()?.success());
    }
    for (name, root_path) in [("p", &ws), ("g", &git_ws)] {
        let project = json!({ "name": name, "description": "", "root_path": root_path });
        call(Method::POST, "/api/projects", project, None).await?;
        let enable =
            json!({ "scope": { "kind": "project", "workspace": root_path }, "enabled": true });
        let uri = "/api/plugins/echo-plugin/enablement";
        call(Method::PUT, uri, enable, None).await?;
    }
    let finish = async |flow: FlowGraph, root: &Path| -> TestResult<RunId> {
        let workspace_root = Some(root.to_path_buf());
        let launch = RunLaunch::Graph {
            flow: Box::new(flow),
            workspace_root,
            session: None,
        };
        let started = d.state().run_manager.start_run(launch).await;
        let run = started.map_err(|e| format!("{e:?}"))?.run_id;
        let mut status = Value::Null;
        for _ in 0..300 {
            let uri = format!("/api/runs/{run}");
            status = call(Method::GET, &uri, Value::Null, None).await?["summary"]["status"].clone();
            if !matches!(status.as_str(), Some("Queued" | "Running")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(status, json!("Succeeded"));
        Ok(run)
    };
    // The folders the plugin server got for the agent's `where` call.
    let where_seen = || -> TestResult<Value> {
        let body: Value = serde_json::from_str(&std::fs::read_to_string(out.join("where.json"))?)?;
        let text = body["result"]["structuredContent"][0]["text"].as_str();
        Ok(serde_json::from_str(text.ok_or("no where answer")?)?)
    };

    // A codex agent and a Code node, side by side: each calls the echo tool with its own ticket.
    let agent = json!({ "project_id": null, "name": "w", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4", "effort": null, "system_prompt": "",
            "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null} });
    let agent = call(Method::POST, "/api/agents", agent, None).await?;
    let script = format!(
        "echo \"$PATH\" | cut -d: -f1 > '{o}/code.path'\nnode -e '{js}' '{o}/code.json'\n",
        o = out.display(),
        js = caller("echo", r"{y:2}")
    );
    let code = NodeKind::Code {
        language: CodeLanguage::Shell,
        script,
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs: 30,
        env_names: Vec::new(),
        reviewed: true,
        data_fields: None,
        program: None,
    };
    let work = NodeKind::Agent {
        agent_id: serde_json::from_value(agent["id"].clone())?,
        overrides: None,
        output_globs: Vec::new(),
        required_output: None,
    };
    let flow = FlowGraph {
        id: FlowId::from("flw_p"),
        name: "p".to_owned(),
        description: String::new(),
        nodes: vec![
            node("start", NodeKind::Start {}),
            node("agent_node", work.clone()),
            node("code_node", code),
            node("end", NodeKind::End {}),
        ],
        edges: vec![edge("agent_node"), edge("code_node")],
        ui_meta: None,
    };
    let run = finish(flow, &ws).await?;
    let read = |name: &str| std::fs::read_to_string(out.join(name)).unwrap_or_default();
    // The CLI without MCP was told the helper form and called the tool; so did the Code node,
    // with the helper's folder first on its PATH.
    assert!(
        read("args").contains("`prometheon-tool plugin echo-plugin <tool> '<json>'`"),
        "{}",
        read("args")
    );
    assert!(
        read("agent.json").contains(r#"\"x\":1"#),
        "{}",
        read("agent.json")
    );
    assert!(
        read("code.json").contains(r#"\"y\":2"#),
        "{}",
        read("code.json")
    );
    let helper_dir = std::env::current_exe()?
        .parent()
        .map(|p| p.display().to_string());
    assert_eq!(Some(read("code.path").trim().to_owned()), helper_dir);
    let invocations = call(
        Method::GET,
        &format!("/api/runs/{run}/invocations"),
        Value::Null,
        None,
    )
    .await?;
    let inv = invocations[0]["id"].as_str().unwrap_or_default();
    let logged = call(
        Method::GET,
        &format!("/api/invocations/{inv}/tool-calls"),
        Value::Null,
        None,
    )
    .await?;
    assert_eq!(
        (logged[0]["tool"].clone(), logged[0]["plugin_tool"].clone()),
        (json!("plugin_tool"), json!("echo-plugin/echo")),
        "{logged}"
    );
    let data_of = |root: &Path| WorkspacePaths::of(root).plugin_data_dir("echo-plugin");
    let seen = where_seen()?;
    assert_eq!(seen["workspace_root"], json!(ws), "{seen}");
    assert_eq!(seen["data_dir"], json!(data_of(&ws)), "{seen}");

    // In a Git workspace the plugin works on the node's worktree, as its MCP-wired server would,
    // while its data folder stays the project's.
    let only_agent = FlowGraph {
        id: FlowId::from("flw_g"),
        name: "g".to_owned(),
        description: String::new(),
        nodes: vec![
            node("start", NodeKind::Start {}),
            node("agent_node", work),
            node("end", NodeKind::End {}),
        ],
        edges: vec![edge("agent_node")],
        ui_meta: None,
    };
    let git_run = finish(only_agent, &git_ws).await?;
    let tree = WorkspacePaths::of(&git_ws).run_worktree(&git_run, &NodeId::from("agent_node"));
    let seen = where_seen()?;
    assert_eq!(
        seen["workspace_root"],
        json!(tree.ok_or("no worktree")?),
        "{seen}"
    );
    assert_eq!(seen["data_dir"], json!(data_of(&git_ws)), "{seen}");

    // A row whose tool this daemon does not know (a newer one wrote it) does not fail the list.
    let store = d.state().workspaces.open(&ws).await?;
    for (seq, tool) in [
        (1, "plugin_tool:echo-plugin/echo"),
        (2, "from_a_newer_daemon"),
        (3, "host_module_tool:m/t"),
    ] {
        sqlx::query("INSERT INTO tool_calls (id, invocation_id, seq, tool, args_json, result_preview, is_error, started_at_utc_ms, duration_ms) VALUES (?1, 'inv_mix', ?2, ?3, '{}', '', 0, 1, 1)")
            .bind(format!("tc_mix_{seq}")).bind(seq).bind(tool).execute(store.db().pool()).await?;
    }
    let mixed = call(
        Method::GET,
        "/api/invocations/inv_mix/tool-calls",
        Value::Null,
        None,
    )
    .await?;
    let names: Vec<(Value, Value, Value)> = (mixed.as_array().into_iter().flatten())
        .map(|r| {
            (
                r["tool"].clone(),
                r["plugin_tool"].clone(),
                r["module_tool"].clone(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            (json!("plugin_tool"), json!("echo-plugin/echo"), Value::Null),
            (json!("host_module_tool"), Value::Null, json!("m/t")),
        ],
        "{mixed}"
    );

    // Refused in words before any plugin process starts: a consult of a node the plugin is on
    // for at work only, a node it is not on for, an unsafe tool name. (`hang` writes its pid.)
    let tools = &d.state().tool_service;
    let on = RunPlugin {
        plugin: EffectivePlugin {
            plugin_id: PluginId::new("echo-plugin"),
            enabled: true,
            deciding_layer: None,
            settings: Default::default(),
            defaulted_keys: Vec::new(),
            forced_safe_keys: Vec::new(),
            switches: Default::default(),
            forced_safe_switches: Vec::new(),
        },
        source_id: LibrarySourceId::new(source_id),
    };
    let run = RunId::from("run_direct");
    tools.plugin_offers.offer(
        (&run, &NodeId::from("a"), PluginRunKind::Work),
        &[on],
        SavedPluginLayers::default(),
    );
    let ticket = |node: &str, kind| {
        tools.issue(
            ToolContext {
                invocation_id: format!("inv_{node}_{kind:?}"),
                run_id: run.clone(),
                node_id: NodeId::from(node),
                kind,
                session_id: None,
                turn_id: None,
                card_id: None,
                workspace_root: ws.clone(),
                working_dir: ws.clone(),
                asset_worker: None,
                grants: ToolGrantSet::default(),
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        )
    };
    let pid = out.join("hang.pid");
    let rpc = |tool: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": AgentToolName::PluginTool,
        "arguments": { "plugin_id": "echo-plugin", "tool": tool, "arguments": { "pid_file": pid } } } })
    };
    for (node, kind, tool) in [
        ("a", InvocationKind::Consult, "hang"),
        ("b", InvocationKind::Work, "hang"),
        ("a", InvocationKind::Work, "../hang"),
    ] {
        let t = ticket(node, kind);
        let b = call(Method::POST, "/mcp", rpc(tool), Some(t.expose())).await?;
        let reason = b["result"]["structuredContent"]["reason"]
            .as_str()
            .unwrap_or_default();
        assert!(
            b["result"]["isError"] == json!(true) && !reason.is_empty(),
            "{node} {tool}: {b}"
        );
    }
    assert!(!pid.exists());
    let b = call(
        Method::POST,
        "/mcp",
        rpc("echo"),
        Some(ticket("a", InvocationKind::Work).expose()),
    )
    .await?;
    assert_eq!(b["result"]["isError"], json!(false), "{b}");
    d.shutdown().await;
    Ok(())
}
