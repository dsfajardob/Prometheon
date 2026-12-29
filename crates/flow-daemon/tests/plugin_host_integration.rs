#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Plugin actions, declared data files and traces (PLUGHOST-02) with the echo fixture plugin.

mod support;

use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::WorkspacePaths;
use flow_daemon::{DaemonConfig, start_daemon_with_detector};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const SECRET: &str = "sk-test0123456789abcdefXYZ";

#[tokio::test]
async fn actions_data_and_traces_answer_only_for_an_effective_plugin() -> TestResult {
    let tmp = TempDir::new()?;
    let det = HostCliProviderDetector::with_options(Some(vec![]), Duration::from_secs(2));
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(det)).await?;
    let call =
        async |m: Method, uri: &str, body: Option<Value>| -> TestResult<(StatusCode, Value)> {
            let req = Request::builder()
                .method(m)
                .uri(uri)
                .header(header::HOST, d.addr().to_string())
                .header(header::ORIGIN, d.origin())
                .header(header::CONTENT_TYPE, "application/json");
            let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
            let resp = d.router().oneshot(req.body(body)?).await?;
            let status = resp.status();
            let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
            Ok((
                status,
                serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            ))
        };
    let code = |body: &Value| {
        body["plugin_refusal"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };

    // The echo fixture with one action, a data glob, a trace glob and a start marker.
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    let pkg = tmp.path().join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
        fixture.join("prometheon-plugin.json"),
    )?)?;
    m["capabilities"] = json!(["mcp_tools", "inspector_trace"]);
    m["mcp_server"] = json!({ "command": "/bin/sh", "args": ["${PROMETHEON_PLUGIN_ROOT}/start.sh"], "transport": "stdio" });
    m["inspector_trace"] = json!({ "label": "Trace", "relative_glob": "traces/*.json" });
    m["contributes"] = json!({ "data_globs": ["views/*.json"], "actions": [{ "id": "say", "label": "Say", "tool": "echo",
        "arguments": [{ "key": "text", "label": "Text", "field_type": "string", "scopes": ["app"] }] }] });
    std::fs::write(pkg.join("prometheon-plugin.json"), m.to_string())?;
    std::fs::copy(fixture.join("server.mjs"), pkg.join("server.mjs"))?;
    let start = "touch \"$PROMETHEON_WORKSPACE_ROOT/started\"\nexec node \"$PROMETHEON_PLUGIN_ROOT/server.mjs\"\n";
    std::fs::write(pkg.join("start.sh"), start)?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = call(Method::POST, "/api/plugins/preview", Some(source.clone())).await?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    let (status, body) = call(Method::POST, "/api/plugins/install", Some(install)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let ws = tmp.path().join("proj");
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    let new_project = json!({ "name": "p", "description": "", "root_path": ws });
    let (status, project) = call(Method::POST, "/api/projects", Some(new_project)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap_or_default().to_owned();
    let data_dir = WorkspacePaths::of(&ws)
        .plugin_data_dir("echo-plugin")
        .ok_or("data dir")?;
    let (outside, started) = (tmp.path().join("outside"), ws.join("started"));
    std::fs::create_dir_all(&outside)?;
    let action = "/api/plugins/echo-plugin/actions/say";
    let say = |args: Value| Some(json!({ "project_id": pid, "arguments": args }));
    let data = |path: &str| format!("/api/plugins/echo-plugin/data/{path}?project_id={pid}");
    let traces = |query: &str| format!("/api/plugins/echo-plugin/traces?project_id={pid}{query}");

    // Off: every route is 404 PluginNotEnabled; a GET never runs an action.
    let off = |status: StatusCode, body: &Value| {
        (status, code(body)) == (StatusCode::NOT_FOUND, "plugin_not_enabled".to_owned())
    };
    let (s, b) = call(Method::POST, action, say(json!({ "text": "hi" }))).await?;
    assert!(off(s, &b), "{s} {b}");
    for uri in [data("views/a.json"), traces("")] {
        let (s, b) = call(Method::GET, &uri, None).await?;
        assert!(off(s, &b), "{uri} {s} {b}");
    }
    assert_eq!(
        call(Method::GET, action, None).await?.0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let scope = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": true });
    let (status, body) = call(
        Method::PUT,
        "/api/plugins/echo-plugin/enablement",
        Some(scope),
    )
    .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // GETs create nothing, not even the data folder.
    assert_eq!(
        call(Method::GET, &data("views/a.json"), None).await?.0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = call(Method::GET, &traces(""), None).await?;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({ "traces": [], "truncated": false }))
    );
    assert!(!data_dir.exists());

    // An unsafe log location refuses before the plugin starts, and the outside folder gets nothing.
    let plugins_dir = ws.join(".prometheon/plugins");
    std::fs::create_dir_all(ws.join(".prometheon"))?;
    let linked_log = tmp.path().join("linked.log");
    std::fs::write(&linked_log, "")?;
    for case in ["plugins", "id", "hard_link"] {
        match case {
            "plugins" => std::os::unix::fs::symlink(&outside, &plugins_dir)?,
            "id" => {
                std::fs::create_dir_all(&plugins_dir)?;
                std::os::unix::fs::symlink(&outside, &data_dir)?;
            }
            _ => {
                std::fs::create_dir_all(&data_dir)?;
                std::fs::hard_link(&linked_log, data_dir.join("actions.log.jsonl"))?;
            }
        }
        let (status, body) = call(Method::POST, action, say(json!({ "text": "hi" }))).await?;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{case} {body}");
        let detail = body["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("action did not start"), "{case} {body}");
        assert!(
            !started.exists() && std::fs::read_dir(&outside)?.next().is_none(),
            "{case}"
        );
        assert_eq!(std::fs::metadata(&linked_log)?.len(), 0, "{case}");
        let _ = std::fs::remove_file(&plugins_dir);
        let _ = std::fs::remove_file(&data_dir);
        let _ = std::fs::remove_file(data_dir.join("actions.log.jsonl"));
    }

    let (status, body) = call(Method::POST, action, say(json!({ "nope": 1 }))).await?;
    assert_eq!(
        (status, code(&body)),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_arguments".to_owned()
        )
    );
    let (status, body) = call(
        Method::POST,
        "/api/plugins/echo-plugin/actions/nope",
        say(json!({})),
    )
    .await?;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::NOT_FOUND, "unknown_action".to_owned())
    );
    // The argument declares only the app scope: arguments have no scope, so it is accepted.
    let (status, result) = call(Method::POST, action, say(json!({ "text": SECRET }))).await?;
    assert_eq!(
        (status, result["outcome"].as_str()),
        (StatusCode::OK, Some("ok")),
        "{result}"
    );
    assert!(
        result["content"].to_string().contains(SECRET) && started.exists(),
        "{result}"
    );
    let log_path = data_dir.join("actions.log.jsonl");
    let log = std::fs::read_to_string(&log_path)?;
    let entry: Value = serde_json::from_str(log.trim())?;
    assert_eq!(
        (
            entry["action_id"].as_str(),
            entry["arguments"]["text"].as_str()
        ),
        (Some("say"), Some("[redacted]"))
    );
    let logged = &entry["result"];
    assert_eq!(
        (
            logged["outcome"].as_str(),
            logged["content"]["output_bytes"].is_u64()
        ),
        (Some("ok"), true)
    );
    assert!(
        entry["at_utc_ms"].is_i64()
            && logged["content"]["output_blake3"].is_string()
            && !log.contains(SECRET)
    );
    assert_eq!(
        std::fs::metadata(&log_path)?.permissions().mode() & 0o777,
        0o600
    );

    // Data: declared, undeclared, symlinked out of the folder, dot-dot, over 2 MiB.
    std::fs::create_dir_all(data_dir.join("views"))?;
    std::fs::create_dir_all(data_dir.join("traces"))?;
    std::fs::write(data_dir.join("views/a.json"), r#"{"x":1}"#)?;
    std::fs::write(
        data_dir.join("views/big.json"),
        format!("\"{}\"", "x".repeat(2 << 20)),
    )?;
    std::fs::write(data_dir.join("hidden.json"), r#"{"x":2}"#)?;
    std::fs::write(outside.join("o.json"), r#"{"x":3}"#)?;
    std::os::unix::fs::symlink(outside.join("o.json"), data_dir.join("views/link.json"))?;
    for (path, expected, refusal) in [
        ("views/a.json", StatusCode::OK, ""),
        ("hidden.json", StatusCode::NOT_FOUND, "data_path_refused"),
        (
            "views/link.json",
            StatusCode::NOT_FOUND,
            "data_path_refused",
        ),
        (
            "views/../hidden.json",
            StatusCode::UNPROCESSABLE_ENTITY,
            "data_path_refused",
        ),
        (
            "views/big.json",
            StatusCode::PAYLOAD_TOO_LARGE,
            "data_file_too_large",
        ),
    ] {
        let (status, body) = call(Method::GET, &data(path), None).await?;
        assert_eq!(
            (status, code(&body)),
            (expected, refusal.to_owned()),
            "{path} {body}"
        );
        if status == StatusCode::OK {
            assert_eq!(body, json!({ "x": 1 }));
        }
    }

    // Traces: by top-level JSON keys only, path order, capped.
    let t = |name: &str, body: &str| std::fs::write(data_dir.join("traces").join(name), body);
    t("a.json", r#"{"run_id":"run_a","node_id":"n1"}"#)?;
    t("b.json", r#"{"run_id":"run_b","node_id":"n2"}"#)?;
    t("run_a.json", r#"{"node_id":"n9"}"#)?;
    let listed = async |query: &str| -> TestResult<(Vec<String>, bool)> {
        let (status, body) = call(Method::GET, &traces(query), None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let paths = body["traces"].as_array().ok_or("traces")?.iter();
        let paths = paths
            .filter_map(|t| t["path"].as_str().map(str::to_owned))
            .collect();
        Ok((paths, body["truncated"] == json!(true)))
    };
    let all = ["traces/a.json", "traces/b.json", "traces/run_a.json"].map(str::to_owned);
    assert_eq!(listed("").await?, (all.to_vec(), false));
    assert_eq!(
        listed("&run_id=run_a").await?,
        (vec![all[0].clone()], false)
    );
    assert_eq!(
        listed("&run_id=run_b&node_id=n2").await?,
        (vec![all[1].clone()], false)
    );
    for i in 0..50 {
        t(&format!("t{i:02}.json"), "{}")?;
    }
    let (paths, truncated) = listed("").await?;
    assert_eq!(
        (paths.len(), truncated, paths.last().map(String::as_str)),
        (50, true, Some("traces/t46.json"))
    );
    t("big.json", &format!("\"{}\"", "x".repeat(2 << 20)))?;
    assert_eq!(listed("&run_id=run_b").await?, (vec![all[1].clone()], true));

    // Changed files since approval: every route is 404 PluginNotEnabled again.
    std::fs::write(pkg.join("extra.txt"), "x")?;
    let (s, b) = call(Method::POST, action, say(json!({ "text": "hi" }))).await?;
    assert!(off(s, &b), "{s} {b}");
    for uri in [data("views/a.json"), traces("")] {
        let (s, b) = call(Method::GET, &uri, None).await?;
        assert!(off(s, &b), "{uri} {s} {b}");
    }
    Ok(())
}
