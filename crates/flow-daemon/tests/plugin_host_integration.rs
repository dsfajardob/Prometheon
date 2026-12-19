#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Plugin actions, declared data files and traces (PLUGHOST-02) with the echo fixture plugin.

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
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(det)).await?;
    let call =
        async |m: Method, uri: &str, body: Option<Value>| -> TestResult<(StatusCode, Value)> {
            let req = Request::builder()
                .method(m)
                .uri(uri)
                .header(header::HOST, d.addr().to_string())
                .header(header::ORIGIN, d.origin())
                .header(header::CONTENT_TYPE, "application/json");
            let resp = (d.router())
                .oneshot(req.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?)
                .await?;
            let status = resp.status();
            let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
            Ok((
                status,
                serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            ))
        };

    // The echo fixture with one action, a data glob and a trace glob.
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    let pkg = tmp.path().join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
        fixture.join("prometheon-plugin.json"),
    )?)?;
    m["capabilities"] = json!(["mcp_tools", "inspector_trace"]);
    m["inspector_trace"] = json!({ "label": "Trace", "relative_glob": "traces/*.json" });
    m["contributes"] = json!({ "data_globs": ["views/*.json"], "actions": [{ "id": "say", "label": "Say", "tool": "echo",
        "arguments": [{ "key": "text", "label": "Text", "field_type": "string" }] }] });
    std::fs::write(pkg.join("prometheon-plugin.json"), m.to_string())?;
    std::fs::copy(fixture.join("server.mjs"), pkg.join("server.mjs"))?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = call(Method::POST, "/api/plugins/preview", Some(source.clone())).await?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"] });
    let (status, body) = call(Method::POST, "/api/plugins/install", Some(install)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let ws = std::fs::canonicalize({
        let p = tmp.path().join("proj");
        std::fs::create_dir_all(&p)?;
        p
    })?;
    let (status, project) = call(
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "p", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap_or_default().to_owned();
    let data_dir = WorkspacePaths::of(&ws)
        .plugin_data_dir("echo-plugin")
        .ok_or("data dir")?;
    let action = "/api/plugins/echo-plugin/actions/say";
    let say = |args: Value| Some(json!({ "project_id": pid, "arguments": args }));

    // Off: refused without starting anything; a GET never runs an action.
    let (status, _) = call(Method::POST, action, say(json!({ "text": "hi" }))).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(Method::GET, action, None).await?;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let scope = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": true });
    let (status, body) = call(
        Method::PUT,
        "/api/plugins/echo-plugin/enablement",
        Some(scope),
    )
    .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // A GET creates nothing, not even the data folder.
    let (status, _) = call(
        Method::GET,
        &format!("/api/plugins/echo-plugin/data/views/a.json?project_id={pid}"),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!data_dir.exists());

    let (status, _) = call(Method::POST, action, say(json!({ "nope": 1 }))).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, result) = call(Method::POST, action, say(json!({ "text": SECRET }))).await?;
    assert_eq!(
        (status, result["outcome"].as_str()),
        (StatusCode::OK, Some("ok")),
        "{result}"
    );
    assert!(result["content"].to_string().contains(SECRET), "{result}");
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
    assert!(
        entry["at_utc_ms"].is_i64()
            && entry["result"]["duration_ms"].is_u64()
            && !log.contains(SECRET)
    );
    assert_eq!(
        std::fs::metadata(&log_path)?.permissions().mode() & 0o777,
        0o600
    );

    // Data: declared, undeclared, symlinked out of the folder, dot-dot.
    std::fs::create_dir_all(data_dir.join("views"))?;
    std::fs::create_dir_all(data_dir.join("traces"))?;
    std::fs::write(data_dir.join("views/a.json"), r#"{"x":1}"#)?;
    std::fs::write(data_dir.join("hidden.json"), r#"{"x":2}"#)?;
    std::fs::write(tmp.path().join("outside.json"), r#"{"x":3}"#)?;
    std::os::unix::fs::symlink(
        tmp.path().join("outside.json"),
        data_dir.join("views/link.json"),
    )?;
    for (path, expected, value) in [
        ("views/a.json", StatusCode::OK, json!({ "x": 1 })),
        ("hidden.json", StatusCode::NOT_FOUND, Value::Null),
        ("views/link.json", StatusCode::NOT_FOUND, Value::Null),
        (
            "views/../hidden.json",
            StatusCode::UNPROCESSABLE_ENTITY,
            Value::Null,
        ),
    ] {
        let (status, body) = call(
            Method::GET,
            &format!("/api/plugins/echo-plugin/data/{path}?project_id={pid}"),
            None,
        )
        .await?;
        assert_eq!(status, expected, "{path}");
        if status == StatusCode::OK {
            assert_eq!(body, value, "{path}");
        }
    }

    // Traces, by run and by node.
    std::fs::write(data_dir.join("traces/run_a.json"), r#"{"node_id":"n1"}"#)?;
    std::fs::write(
        data_dir.join("traces/other.json"),
        r#"{"run_id":"run_b","node_id":"n2"}"#,
    )?;
    for (query, paths) in [
        ("", vec!["traces/other.json", "traces/run_a.json"]),
        ("&run_id=run_a", vec!["traces/run_a.json"]),
        ("&run_id=run_b&node_id=n2", vec!["traces/other.json"]),
        ("&node_id=n3", vec![]),
    ] {
        let (status, body) = call(
            Method::GET,
            &format!("/api/plugins/echo-plugin/traces?project_id={pid}{query}"),
            None,
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let got: Vec<&str> = body
            .as_array()
            .ok_or("list")?
            .iter()
            .filter_map(|t| t["path"].as_str())
            .collect();
        assert_eq!(got, paths, "{query}");
    }
    Ok(())
}
