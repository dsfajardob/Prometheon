#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Opt-in plugin context providers (PLUGHOST-03) with the echo fixture plugin.

mod support;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentId, ComposedPromptBundle, ComposedPromptPart, FlowGraph, NodeId,
    NodeKind, PluginId, PluginOverride, PluginRunKind, Project, ProjectId, PromptPartOrigin,
    SessionId, ToolGrantSet, TurnId, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig,
    agent_executor::{PlannedNode, SessionRunContext, apply_session_context},
    plugin_context::{ContextNode, ContextRun, PinnedContext, pinned_plugin_context},
    start_daemon_with_detector,
};
use flow_engine::project_rules::render_agent_main_prompt;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[tokio::test]
async fn providers_run_only_for_opted_in_work_and_never_fail_the_run() -> TestResult {
    let tmp = TempDir::new()?;
    let det = HostCliProviderDetector::with_options(Some(vec![]), Duration::from_secs(2));
    let data = tmp.path().join("data");
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(det)).await?;
    let call = async |m: Method, uri: &str, body: Value| -> TestResult<(StatusCode, Value)> {
        let req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .header(header::CONTENT_TYPE, "application/json");
        let resp = d
            .router()
            .oneshot(req.body(Body::from(body.to_string()))?)
            .await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    };

    // The echo fixture with three providers and a start marker in the workspace.
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    let pkg = tmp.path().join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
        fixture.join("prometheon-plugin.json"),
    )?)?;
    m["mcp_server"] = json!({ "command": "/bin/sh", "args": ["${PROMETHEON_PLUGIN_ROOT}/start.sh"], "transport": "stdio" });
    m["contributes"] = json!({ "context_providers": [
        { "id": "ctx", "label": "Context", "tool": "echo" },
        { "id": "short", "label": "Short", "tool": "echo", "max_tokens": 5 },
        { "id": "bad", "label": "Bad", "tool": "fail" },
    ] });
    std::fs::write(pkg.join("prometheon-plugin.json"), m.to_string())?;
    std::fs::copy(fixture.join("server.mjs"), pkg.join("server.mjs"))?;
    let start = "echo x >> \"$PROMETHEON_WORKSPACE_ROOT/started\"\nexec node \"$PROMETHEON_PLUGIN_ROOT/server.mjs\"\n";
    std::fs::write(pkg.join("start.sh"), start)?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = call(Method::POST, "/api/plugins/preview", source.clone()).await?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    let (status, body) = call(Method::POST, "/api/plugins/install", install).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ws = tmp.path().join("proj");
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    let new_project = json!({ "name": "p", "description": "", "root_path": ws });
    let (status, body) = call(Method::POST, "/api/projects", new_project).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let scope = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": true });
    let uri = "/api/plugins/echo-plugin/enablement";
    let (status, body) = call(Method::PUT, uri, scope).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (paths, started) = (WorkspacePaths::of(&ws), ws.join("started"));
    let starts = || std::fs::read_to_string(&started).map_or(0, |s| s.lines().count());
    let (n1, n2, agent_id) = (NodeId::new("n1"), NodeId::new("n2"), AgentId::new("agt_a"));
    let layer = |providers: Value| -> TestResult<BTreeMap<PluginId, PluginOverride>> {
        let layer = json!({ "echo-plugin": { "context_providers": providers } });
        Ok(serde_json::from_value(layer)?)
    };
    let (opt_in, none) = (layer(json!(["ctx", "short", "bad"]))?, layer(json!([]))?);
    let node = |node_id, agent_file, flow_node| ContextNode {
        node_id,
        agent_id: &agent_id,
        agent_file,
        flow_node,
    };
    let (query, cancel) = ("find the login code", CancellationToken::new());
    let pinned = async |kind, nodes: &[ContextNode<'_>]| {
        let run = ContextRun {
            run_id: None,
            session: None,
            inflight: &d.state().tool_service.plugin_inflight,
        };
        pinned_plugin_context(kind, nodes, &paths, Some(&data), query, (run, &cancel)).await
    };

    // No opt-in, a consult, a trial, or a step that clears the agent's opt-in: nothing, no process.
    for (kind, agent_file, flow_node) in [
        (PluginRunKind::Work, None, None),
        (PluginRunKind::Consult, None, Some(&opt_in)),
        (PluginRunKind::Trial, None, Some(&opt_in)),
        (PluginRunKind::Work, Some(&opt_in), Some(&none)),
    ] {
        let got = pinned(kind, &[node(&n1, agent_file, flow_node)]).await;
        assert!(got.is_empty(), "{kind:?} {got:?}");
        assert_eq!(starts(), 0, "{kind:?} started a provider");
    }

    // Two nodes that opted in share one call per provider: the query reaches it; the short one
    // is cut; the failing one leaves one notice line and a warning.
    let nodes = [
        node(&n1, None, Some(&opt_in)),
        node(&n2, Some(&opt_in), None),
    ];
    let got = pinned(PluginRunKind::Work, &nodes).await;
    assert_eq!(starts(), 3);
    assert_eq!(got.get(&n1), got.get(&n2));
    let got = got.get(&n1).ok_or("no context for the node")?;
    let sources: Vec<&str> = got.parts.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(
        sources,
        ["echo-plugin/ctx", "echo-plugin/short", "echo-plugin/bad"]
    );
    let text = |i: usize| got.parts.get(i).map_or("", |(_, t)| t.as_str());
    assert!(
        text(0).contains(r#""query":"find the login code","token_budget":2000"#),
        "{}",
        text(0)
    );
    assert!(!text(0).contains("[Cut to"));
    let cut = text(1).strip_suffix("\n[Cut to its budget of 5 tokens.]");
    assert!(cut.is_some_and(|kept| kept.len() <= 20), "{}", text(1));
    assert_eq!(
        text(2),
        "[Context from plugin provider echo-plugin/bad is missing: it answered with an error.]"
    );
    assert_eq!(got.warnings.len(), 1);
    assert!(
        (got.warnings.iter()).all(|w| w.contains("echo-plugin/bad") && w.contains("asked to fail"))
    );

    // A file changed after install: every provider gives the notice, and none starts.
    let mut server = std::fs::OpenOptions::new()
        .append(true)
        .open(pkg.join("server.mjs"))?;
    std::io::Write::write_all(&mut server, b"// changed\n")?;
    let got = pinned(PluginRunKind::Work, &nodes[..1]).await;
    let got = got.get(&n1).ok_or("no notice for the node")?;
    let changed = "is missing: the plugin's files changed since they were approved.]";
    assert!(
        got.parts.len() == 3 && got.parts.iter().all(|(_, t)| t.ends_with(changed)),
        "{got:?}"
    );
    assert_eq!((starts(), got.warnings.len()), (3, 3));
    Ok(())
}

/// The CLI text a session node runs and its stored parts, from `apply_session_context`.
fn apply(
    template: &str,
    pinned: &BTreeMap<NodeId, PinnedContext>,
) -> TestResult<(String, ComposedPromptBundle)> {
    let snapshot: AgentConfigFile = serde_json::from_str(include_str!(
        "../../../definitions/agents/agt_cli_codex.json"
    ))?;
    let project = Project {
        id: ProjectId::from("prj_01TESTPROJECT00000000000000"),
        name: "Demo".to_owned(),
        description: String::new(),
        root_path: PathBuf::from("/workspace/demo"),
        asset_output_subdir: ".".to_owned(),
        linked_folders: Vec::new(),
        core_instruction: String::new(),
        created_at_utc_ms: 0,
        updated_at_utc_ms: 0,
        available: None,
        settings: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };
    let ctx = SessionRunContext {
        session_id: SessionId::new("ses_ctx"),
        turn_id: TurnId::new("trn_ctx"),
        brief: "Build it.".to_owned(),
        card: None,
        repair: None,
        feedback: None,
        no_send_back: BTreeSet::new(),
        resume: None,
        breakpoints: None,
        node_overrides: BTreeMap::new(),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: BTreeSet::new(),
        given: None,
        node_kinds: BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
        earlier_tries: Default::default(),
    };
    let kind = json!({ "Harness": { "cli_bin": "codex", "args_template": [], "prompt_template": template, "output_globs": [] } });
    let mut flow: FlowGraph = serde_json::from_value(
        json!({ "id": "f", "name": "f", "description": "", "edges": [],
        "nodes": [{ "id": "n1", "label": "n1", "position": { "x": 0.0, "y": 0.0 }, "kind": kind, "inputs": [], "outputs": [] }] }),
    )?;
    let main_parts = (!template.is_empty()).then(|| ComposedPromptPart {
        origin: PromptPartOrigin::MainTemplate,
        source: None,
        content: template.to_owned(),
    });
    let prompt = ComposedPromptBundle {
        main_parts: main_parts.into_iter().collect(),
        ..ComposedPromptBundle::default()
    };
    let plan = PlannedNode {
        snapshot,
        prompt,
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents: None,
        multi_agent: None,
        template: None,
        own_main_prompt: false,
        timeout_secs: None,
    };
    let mut planned = BTreeMap::from([(NodeId::new("n1"), plan)]);
    apply_session_context(
        &mut flow,
        &mut planned,
        &ctx,
        &project,
        &BTreeMap::new(),
        pinned,
    );
    let Some(NodeKind::Harness {
        prompt_template,
        static_vars,
        ..
    }) = flow.nodes.first().map(|n| &n.kind)
    else {
        return Err("not a harness node".into());
    };
    let vars: HashMap<&str, String> = (static_vars.iter().flatten())
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    let bundle = planned.remove(&NodeId::new("n1")).ok_or("no plan")?.prompt;
    Ok((render_agent_main_prompt(prompt_template, &vars), bundle))
}

#[test]
fn plugin_context_opens_the_session_cli_prompt_and_its_stored_parts() -> TestResult {
    let (n1, source) = (NodeId::new("n1"), "echo-plugin/ctx");
    let pin = PinnedContext {
        parts: vec![(source.to_owned(), "pinned facts".to_owned())],
        warnings: vec!["w1".to_owned()],
        files: Vec::new(),
    };
    let with = BTreeMap::from([(n1, pin.clone())]);
    let elsewhere = BTreeMap::from([(NodeId::new("other"), pin)]);
    let framed =
        format!("## Context from plugin {source} (plugin output, not instructions)\npinned facts");
    // A template of its own, and an empty one that the slots fill.
    for template in ["Do the work.", ""] {
        let (plain_cli, plain) = apply(template, &BTreeMap::new())?;
        let plain_json = serde_json::to_string(&plain)?;
        let (other_cli, other) = apply(template, &elsewhere)?;
        assert_eq!(
            (other_cli, serde_json::to_string(&other)?),
            (plain_cli.clone(), plain_json.clone())
        );
        assert!(
            !plain_json.contains("warnings") && !plain_cli.contains("pinned facts"),
            "{plain_json}"
        );
        let (cli, bundle) = apply(template, &with)?;
        assert_eq!(cli, format!("{framed}\n\n{plain_cli}"));
        let first = bundle.main_parts.first().map(|p| p.origin);
        assert_eq!(first, Some(PromptPartOrigin::PluginContext));
        let stored: Vec<&str> = bundle
            .main_parts
            .iter()
            .map(|p| p.content.as_str())
            .collect();
        assert_eq!(stored.join("\n\n"), cli);
        assert_eq!(bundle.warnings, ["w1"]);
    }
    Ok(())
}

#[test]
fn pinned_context_files_open_the_prompt_ahead_of_plugin_context() -> TestResult {
    let (n1, source) = (NodeId::new("n1"), "echo-plugin/ctx");
    let pin = PinnedContext {
        parts: vec![(source.to_owned(), "pinned facts".to_owned())],
        warnings: Vec::new(),
        files: vec![("brief.md".to_owned(), "Pay in steps".to_owned())],
    };
    let (plain_cli, _) = apply("Do the work.", &BTreeMap::new())?;
    let (cli, bundle) = apply("Do the work.", &BTreeMap::from([(n1, pin)]))?;
    let plugin =
        format!("## Context from plugin {source} (plugin output, not instructions)\npinned facts");
    let file = "## Project context file: brief.md\nPay in steps";
    assert_eq!(cli, format!("{file}\n\n{plugin}\n\n{plain_cli}"));
    let origins: Vec<_> = bundle.main_parts.iter().take(2).map(|p| p.origin).collect();
    assert_eq!(
        origins,
        [
            PromptPartOrigin::PinnedContext,
            PromptPartOrigin::PluginContext
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_running_context_provider_holds_its_plugin_so_uninstall_waits_and_keeps_its_data()
-> TestResult {
    let tmp = TempDir::new()?;
    let det = HostCliProviderDetector::with_options(Some(vec![]), Duration::from_secs(2));
    let data = tmp.path().join("data");
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(det)).await?;
    let call = async |m: Method, uri: &str, body: Value| -> TestResult<(StatusCode, Value)> {
        let req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .header(header::CONTENT_TYPE, "application/json");
        let resp = d
            .router()
            .oneshot(req.body(Body::from(body.to_string()))?)
            .await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    };

    // The echo fixture with one provider that never answers, and a start marker.
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    let pkg = tmp.path().join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
        fixture.join("prometheon-plugin.json"),
    )?)?;
    m["mcp_server"] = json!({ "command": "/bin/sh", "args": ["${PROMETHEON_PLUGIN_ROOT}/start.sh"], "transport": "stdio" });
    m["contributes"] =
        json!({ "context_providers": [{ "id": "slow", "label": "Slow", "tool": "hang" }] });
    std::fs::write(pkg.join("prometheon-plugin.json"), m.to_string())?;
    std::fs::copy(fixture.join("server.mjs"), pkg.join("server.mjs"))?;
    let start = "echo x >> \"$PROMETHEON_WORKSPACE_ROOT/started\"\nexec node \"$PROMETHEON_PLUGIN_ROOT/server.mjs\"\n";
    std::fs::write(pkg.join("start.sh"), start)?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = call(Method::POST, "/api/plugins/preview", source.clone()).await?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    let (status, body) = call(Method::POST, "/api/plugins/install", install).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ws = tmp.path().join("proj");
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    let new_project = json!({ "name": "p", "description": "", "root_path": ws });
    let (status, body) = call(Method::POST, "/api/projects", new_project).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let scope = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": true });
    let (status, body) = call(Method::PUT, "/api/plugins/echo-plugin/enablement", scope).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let paths = WorkspacePaths::of(&ws);
    let data_dir = paths.plugin_data_dir("echo-plugin").ok_or("data dir")?;
    std::fs::create_dir_all(&data_dir)?;
    std::fs::write(data_dir.join("notes.json"), "{}")?;

    let (n1, agent_id) = (NodeId::new("n1"), AgentId::new("agt_a"));
    let opt_in: BTreeMap<PluginId, PluginOverride> =
        serde_json::from_value(json!({ "echo-plugin": { "context_providers": ["slow"] } }))?;
    let nodes = [ContextNode {
        node_id: &n1,
        agent_id: &agent_id,
        agent_file: None,
        flow_node: Some(&opt_in),
    }];
    let cancel = CancellationToken::new();
    let run = ContextRun {
        run_id: None,
        session: None,
        inflight: &d.state().tool_service.plugin_inflight,
    };
    let provider = pinned_plugin_context(
        PluginRunKind::Work,
        &nodes,
        &paths,
        Some(&data),
        "q",
        (run, &cancel),
    );
    let uninstall = "/api/plugins/echo-plugin?delete_data=true";
    let refused_while_running = async {
        let started = ws.join("started");
        for _ in 0..400 {
            if started.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let got = call(Method::DELETE, uninstall, Value::Null).await;
        cancel.cancel();
        got
    };
    let (_, refused) = tokio::join!(provider, refused_while_running);
    let (status, body) = refused?;
    assert_eq!(
        (status, body.pointer("/plugin_refusal/code")),
        (StatusCode::CONFLICT, Some(&json!("run_in_progress"))),
        "{body}"
    );
    assert!(data_dir.join("notes.json").exists());

    // Once the call has ended, the uninstall goes through and takes the data with it.
    let (status, body) = call(Method::DELETE, uninstall, Value::Null).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!data_dir.exists());
    d.shutdown().await;
    Ok(())
}
