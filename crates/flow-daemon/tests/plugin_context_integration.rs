#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Opt-in plugin context providers (PLUGHOST-03) with the echo fixture plugin.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{AgentId, NodeId, PluginId, PluginOverride, PluginRunKind, WorkspacePaths};
use flow_daemon::{
    DaemonConfig,
    plugin_context::{ContextNode, pinned_plugin_context},
    start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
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
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(det)).await?;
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
    let start = "touch \"$PROMETHEON_WORKSPACE_ROOT/started\"\nexec node \"$PROMETHEON_PLUGIN_ROOT/server.mjs\"\n";
    std::fs::write(pkg.join("start.sh"), start)?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = call(Method::POST, "/api/plugins/preview", source.clone()).await?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"] });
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
    let (node_id, agent_id) = (NodeId::new("n1"), AgentId::new("agt_a"));
    let opt_in: BTreeMap<PluginId, PluginOverride> = serde_json::from_value(
        json!({ "echo-plugin": { "context_providers": ["ctx", "short", "bad"] } }),
    )?;
    let node = |flow_node| ContextNode {
        node_id: &node_id,
        agent_id: &agent_id,
        agent_file: None,
        flow_node,
    };
    let query = "find the login code";
    let pinned = async |kind, flow_node| {
        let nodes = [node(flow_node)];
        pinned_plugin_context(kind, &nodes, &paths, Some(&data), query).await
    };

    // No opt-in, or a consult: nothing, and no process starts.
    for (kind, flow_node) in [
        (PluginRunKind::Work, None),
        (PluginRunKind::Consult, Some(&opt_in)),
        (PluginRunKind::Trial, Some(&opt_in)),
    ] {
        assert!(pinned(kind, flow_node).await.is_empty(), "{kind:?}");
        assert!(!started.exists(), "{kind:?} started a provider");
    }

    // Work that opted in: the query reaches the provider; the short one is cut; the failing one
    // leaves one notice line and a warning.
    let got = pinned(PluginRunKind::Work, Some(&opt_in)).await;
    let got = got.get(&node_id).ok_or("no context for the node")?;
    assert!(started.exists());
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
        got.warnings
            .iter()
            .all(|w| w.contains("echo-plugin/bad") && w.contains("asked to fail"))
    );
    Ok(())
}
