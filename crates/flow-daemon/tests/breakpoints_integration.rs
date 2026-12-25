#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Breakpoints over a fake CLI: a launch carries the last session's breakpoints over and a
//! trigger's session starts with none; a held node shows in "Needs you", refuses an invalid
//! manual output (422, still held), runs with an edited brief under an override mark, and a
//! Step holds the next node; a pause completes while a node is held and keeps the hold; a
//! restart keeps the hold's id; a stop, or removing the breakpoint, releases a hold a pause
//! kept, in the log too; a run cancelled under a hold closes it in the log once.

mod support;

use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, EventFilter, EventPayload, EventStore, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, SessionEvent, SessionId,
    session_runtime::{BreakpointId, BreakpointRelease},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    // Trigger runs answer only callers on this machine; the test is one.
    let loopback = std::net::SocketAddr::from(([127, 0, 0, 1], 50_000));
    let resp = d
        .router()
        .layer(MockConnectInfo(loopback))
        .oneshot(req)
        .await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Polls `uri` until `done` holds for its body.
async fn until(d: &RunningDaemon, uri: &str, done: impl Fn(&Value) -> bool) -> TestResult<Value> {
    for _ in 0..300 {
        let (_, body) = call(d, Method::GET, uri, Value::Null).await?;
        if done(&body) {
            return Ok(body);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("timed out waiting on {uri}").into())
}

/// A daemon on `data` whose fake CLI logs its arguments.
async fn start(data: &TempDir, bin: &TempDir) -> TestResult<RunningDaemon> {
    let cli = bin.path().join("hermes");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}/calls'\necho done\n",
        bin.path().display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?)
}

/// [`start`], with a flow of one Text step `a` then `b`.
async fn boot(data: &TempDir, bin: &TempDir) -> TestResult<RunningDaemon> {
    let d = start(data, bin).await?;
    let (mut agents, mut links, mut from) = (vec![], vec![], ("start", "out"));
    for (i, node) in ["a", "b"].into_iter().enumerate() {
        let agent = serde_json::from_value(json!({
            "id": format!("agt_{node}"), "project_id": null, "name": format!("agt_{node}"), "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(
            &d.state().db,
            data.path(),
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        agents.push(json!({"node_id": node, "label": node, "agent_id": format!("agt_{node}"), "turn_id": "one", "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e_{node}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_bp", "name": "bp", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Text"}],
        "inputs": [], "loops": [], "agents": agents, "connections": links,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    call(&d, Method::POST, "/api/flows", graph).await?;
    Ok(d)
}

fn ended(s: &Value) -> bool {
    s["status"] == "Completed"
}

/// The breakpoint holds and releases of session `sid` in the log of the workspace `ws`, as
/// (breakpoint id, released); a release carries no action, a decision always does.
async fn breakpoint_log(
    d: &RunningDaemon,
    ws: &TempDir,
    sid: &str,
) -> TestResult<Vec<(BreakpointId, Option<Option<BreakpointRelease>>)>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws.path()).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(SessionId::new(sid)),
        run_id: None,
    };
    let log = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    Ok(log
        .into_iter()
        .filter_map(|e| match e.payload {
            EventPayload::Session(SessionEvent::BreakpointReached { breakpoint_id, .. }) => {
                Some((breakpoint_id, None))
            }
            EventPayload::Session(SessionEvent::BreakpointResolved {
                breakpoint_id,
                released,
                action,
                ..
            }) => {
                assert_eq!(action.is_none(), released.is_some(), "{breakpoint_id}");
                Some((breakpoint_id, Some(released)))
            }
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        })
        .collect())
}

#[tokio::test]
async fn carry_over_needs_you_invalid_skip_edit_and_step() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&data, &bin).await?;
    let project = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?
    .1;
    let launch = json!({"project_id": project["id"], "flow_id": "flw_bp", "title": "bp", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let first = call(&d, Method::POST, "/api/sessions", launch.clone())
        .await?
        .1;
    let first_uri = format!("/api/sessions/{}", first["id"].as_str().unwrap_or_default());
    until(&d, &first_uri, ended).await?;
    // (targets, status): an unknown node is refused; a node of the flow is kept.
    for (node, want) in [
        ("zz", StatusCode::UNPROCESSABLE_ENTITY),
        ("a", StatusCode::OK),
    ] {
        let body = json!({"breakpoints": [{"target": "node", "node_id": node}]});
        let (status, _) = call(&d, Method::PUT, &format!("{first_uri}/breakpoints"), body).await?;
        assert_eq!(status, want, "{node}");
    }

    // A trigger's session never carries breakpoints over.
    let trigger = json!({"name": "T", "enabled": true, "kind": {"kind": "local_call"}, "daily_ceiling": 5, "overlap": "queue",
        "launch": {"project_id": null, "project_name": null, "flow_id": "flw_bp", "title": "t", "brief": "Goal",
            "yolo_enabled": false, "turns": [], "max_rounds": 1}});
    let pid = project["id"].as_str().unwrap_or_default();
    let t = call(
        &d,
        Method::POST,
        &format!("/api/projects/{pid}/triggers"),
        trigger,
    )
    .await?
    .1;
    let fired = call(
        &d,
        Method::POST,
        &format!("/api/triggers/{}/run", t["id"].as_str().unwrap_or_default()),
        json!({}),
    )
    .await?
    .1;
    let by_trigger = format!(
        "/api/sessions/{}",
        fired["session_id"].as_str().unwrap_or_default()
    );
    let by_trigger = until(&d, &by_trigger, ended).await?;
    assert!(by_trigger["breakpoints"].is_null(), "{by_trigger}");

    // A person's launch carries them over and holds before `a`, in "Needs you".
    let session = call(&d, Method::POST, "/api/sessions", launch).await?.1;
    let sid = session["id"].as_str().unwrap_or_default().to_owned();
    assert_eq!(
        session["breakpoints"],
        json!([{"target": "node", "node_id": "a"}])
    );
    let held_uri = format!("/api/sessions/{sid}/breakpoints/held");
    let held_at = |node: &'static str| move |h: &Value| h[0]["held"]["node_id"] == node;
    let held = until(&d, &held_uri, held_at("a")).await?;
    let attention = call(&d, Method::GET, "/api/attention", Value::Null)
        .await?
        .1;
    let reached = attention["items"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|i| i["kind"] == "BreakpointReached" && i["session_id"] == sid.as_str());
    assert!(reached, "{attention}");

    // A blank manual text fails the Text contract and `a` stays held; a Step with an edited
    // brief runs `a` and holds `b`; a Run with an edited input lets `b` go on with it.
    let resolve = |h: &Value| {
        format!(
            "/api/sessions/{sid}/breakpoints/{}/resolve",
            h[0]["breakpoint_id"].as_str().unwrap_or_default()
        )
    };
    let skip = json!({"action": "skip_with_manual_output", "output": {"Text": "  "}});
    let (status, _) = call(&d, Method::POST, &resolve(&held), skip).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let held = until(&d, &held_uri, held_at("a")).await?;
    let step = json!({"action": "step", "brief": "Edited plan"});
    assert_eq!(
        call(&d, Method::POST, &resolve(&held), step).await?.0,
        StatusCode::NO_CONTENT
    );
    let held = until(&d, &held_uri, held_at("b")).await?;
    let run = json!({"action": "run", "named_values": {"prompt": "Edited input"}});
    assert_eq!(
        call(&d, Method::POST, &resolve(&held), run).await?.0,
        StatusCode::NO_CONTENT
    );
    let done = until(&d, &format!("/api/sessions/{sid}"), ended).await?;
    let marks: Vec<&Value> = done["timeline"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("override_audit"))
        .collect();
    let marks: Vec<&Value> = marks.iter().map(|m| &m["overrides"]).collect();
    assert_eq!(marks, [&json!(["edited_brief"]), &json!(["edited_inputs"])]);
    let calls = std::fs::read_to_string(bin.path().join("calls"))?;
    assert!(
        calls.contains("Edited input") && calls.contains("Edited plan"),
        "{calls}"
    );
    let held_now = call(&d, Method::GET, &held_uri, Value::Null).await?.1;
    assert_eq!(held_now, json!([]));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_pause_completes_while_held_and_the_hold_waits_through_resume() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&data, &bin).await?;
    let body = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = call(&d, Method::POST, "/api/projects", body).await?.1;
    let launch = json!({"project_id": project["id"], "flow_id": "flw_bp", "title": "bp", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let first = call(&d, Method::POST, "/api/sessions", launch.clone())
        .await?
        .1;
    let first_uri = format!("/api/sessions/{}", first["id"].as_str().unwrap_or_default());
    until(&d, &first_uri, ended).await?;
    let body = json!({"breakpoints": [{"target": "node", "node_id": "a"}]});
    call(&d, Method::PUT, &format!("{first_uri}/breakpoints"), body).await?;
    let sid = call(&d, Method::POST, "/api/sessions", launch).await?.1["id"].clone();
    let uri = format!("/api/sessions/{}", sid.as_str().unwrap_or_default());
    let held_uri = format!("{uri}/breakpoints/held");
    let held_a = |h: &Value| h[0]["held"]["node_id"] == "a";
    let held = until(&d, &held_uri, held_a).await?;
    let id = held[0]["breakpoint_id"].clone();
    let resolve = format!(
        "{uri}/breakpoints/{}/resolve",
        id.as_str().unwrap_or_default()
    );

    // Paused with `a` still held and in "Needs you"; a decision waits for the resume.
    call(&d, Method::POST, &format!("{uri}/pause"), json!({})).await?;
    until(&d, &uri, |s| s["status"] == "Paused").await?;
    assert_eq!(
        call(&d, Method::GET, &held_uri, Value::Null).await?.1[0]["breakpoint_id"],
        id
    );
    let attention = call(&d, Method::GET, "/api/attention", Value::Null)
        .await?
        .1;
    let items = attention["items"].as_array().into_iter().flatten();
    assert!(
        items
            .into_iter()
            .any(|i| i["kind"] == "BreakpointReached" && i["session_id"] == sid)
    );
    let run = json!({"action": "run"});
    assert_eq!(
        call(&d, Method::POST, &resolve, run.clone()).await?.0,
        StatusCode::CONFLICT
    );
    // The refused decision leaves the hold where it was.
    assert_eq!(
        call(&d, Method::GET, &held_uri, Value::Null).await?.1[0]["breakpoint_id"],
        id
    );

    // Resumed, the same hold waits for the person; deciding runs `a` and the session ends.
    call(&d, Method::POST, &format!("{uri}/resume"), json!({})).await?;
    until(&d, &uri, |s| s["status"] != "Paused").await?;
    for _ in 0..100 {
        if call(&d, Method::POST, &resolve, run.clone()).await?.0 == StatusCode::NO_CONTENT {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    until(&d, &uri, ended).await?;
    let calls = std::fs::read_to_string(bin.path().join("calls"))?;
    assert_eq!(calls.matches("--model").count(), 4, "{calls}");
    d.shutdown().await;
    Ok(())
}

/// A session launched with a breakpoint at `a` carried over, once `a` holds: its id and
/// the id of the hold.
async fn held_at_a(d: &RunningDaemon, ws: &TempDir) -> TestResult<(String, Value)> {
    let body = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = call(d, Method::POST, "/api/projects", body).await?.1;
    let launch = json!({"project_id": project["id"], "flow_id": "flw_bp", "title": "bp", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let first = call(d, Method::POST, "/api/sessions", launch.clone())
        .await?
        .1;
    let first_uri = format!("/api/sessions/{}", first["id"].as_str().unwrap_or_default());
    until(d, &first_uri, ended).await?;
    let body = json!({"breakpoints": [{"target": "node", "node_id": "a"}]});
    call(d, Method::PUT, &format!("{first_uri}/breakpoints"), body).await?;
    let sid = call(d, Method::POST, "/api/sessions", launch).await?.1["id"].clone();
    let sid = sid.as_str().unwrap_or_default().to_owned();
    let held_uri = format!("/api/sessions/{sid}/breakpoints/held");
    let held = until(d, &held_uri, |h| h[0]["held"]["node_id"] == "a").await?;
    Ok((sid, held[0]["breakpoint_id"].clone()))
}

/// A node held at a breakpoint waits for the person: the session tree counts it on the
/// session's row and in the tree's total, and stops once the hold is decided and the session
/// ends.
#[tokio::test]
async fn a_held_breakpoint_counts_as_waiting_in_the_session_tree() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&data, &bin).await?;
    let (sid, id) = held_at_a(&d, &ws).await?;
    let uri = format!("/api/sessions/{sid}");
    let waiting = |tree: &Value| {
        let row = (tree["rows"].as_array().into_iter().flatten()).find(|r| r["session_id"] == sid);
        (
            row.map(|r| r["waiting_count"].clone()),
            tree["waiting_count"].clone(),
        )
    };
    let (status, tree) = call(&d, Method::GET, &format!("{uri}/tree"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{tree}");
    assert_eq!(waiting(&tree), (Some(json!(1)), json!(1)), "{tree}");
    let resolve = format!(
        "{uri}/breakpoints/{}/resolve",
        id.as_str().unwrap_or_default()
    );
    let (status, _) = call(&d, Method::POST, &resolve, json!({"action": "run"})).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    until(&d, &uri, ended).await?;
    let (_, tree) = call(&d, Method::GET, &format!("{uri}/tree"), Value::Null).await?;
    assert_eq!(waiting(&tree), (Some(json!(0)), json!(0)), "{tree}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn removing_the_breakpoint_of_a_paused_hold_closes_it() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&data, &bin).await?;
    let (sid, id) = held_at_a(&d, &ws).await?;
    let uri = format!("/api/sessions/{sid}");
    call(&d, Method::POST, &format!("{uri}/pause"), json!({})).await?;
    until(&d, &uri, |s| s["status"] == "Paused").await?;
    let body = json!({"breakpoints": []});
    let (status, _) = call(&d, Method::PUT, &format!("{uri}/breakpoints"), body).await?;
    assert_eq!(status, StatusCode::OK);
    let held_uri = format!("{uri}/breakpoints/held");
    assert_eq!(
        call(&d, Method::GET, &held_uri, Value::Null).await?.1,
        json!([])
    );
    let id = BreakpointId::new(id.as_str().unwrap_or_default());
    let closed = [
        (id.clone(), None),
        (id, Some(Some(BreakpointRelease::Removed))),
    ];
    assert_eq!(breakpoint_log(&d, &ws, &sid).await?, closed);
    // Resumed, `a` runs without holding and the session ends; the log has no new hold.
    call(&d, Method::POST, &format!("{uri}/resume"), json!({})).await?;
    until(&d, &uri, ended).await?;
    assert_eq!(breakpoint_log(&d, &ws, &sid).await?, closed);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_restart_keeps_the_hold_id_and_a_stop_releases_a_paused_hold() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&data, &bin).await?;
    let (sid, id) = held_at_a(&d, &ws).await?;
    let uri = format!("/api/sessions/{sid}");
    let held_uri = format!("{uri}/breakpoints/held");
    let held_a = |h: &Value| h[0]["held"]["node_id"] == "a";

    // Restarted, the paused session holds `a` again under the same id once resumed.
    d.shutdown().await;
    let d = start(&data, &bin).await?;
    until(&d, &uri, |s| s["status"] == "Paused").await?;
    call(&d, Method::POST, &format!("{uri}/resume"), json!({})).await?;
    let held = until(&d, &held_uri, held_a).await?;
    assert_eq!(held[0]["breakpoint_id"], id);
    let log = breakpoint_log(&d, &ws, &sid).await?;
    assert_eq!(log.len(), 1, "{log:?}");

    // Paused with `a` held, then stopped: nothing is held, "Needs you" has no item for it
    // and the log records the hold as released by the stop.
    call(&d, Method::POST, &format!("{uri}/pause"), json!({})).await?;
    until(&d, &uri, |s| s["status"] == "Paused").await?;
    let (status, _) = call(&d, Method::POST, &format!("{uri}/stop-now"), json!({})).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(
        call(&d, Method::GET, &held_uri, Value::Null).await?.1,
        json!([])
    );
    let attention = call(&d, Method::GET, "/api/attention", Value::Null)
        .await?
        .1;
    let items = attention["items"].as_array().into_iter().flatten();
    assert!(
        !items
            .into_iter()
            .any(|i| i["kind"] == "BreakpointReached" && i["session_id"] == sid.as_str()),
        "{attention}"
    );
    let id = BreakpointId::new(id.as_str().unwrap_or_default());
    let log = breakpoint_log(&d, &ws, &sid).await?;
    assert_eq!(
        log,
        [
            (id.clone(), None),
            (id, Some(Some(BreakpointRelease::Stopped)))
        ]
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_run_cancelled_while_held_releases_its_hold_once() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&data, &bin).await?;
    let (sid, id) = held_at_a(&d, &ws).await?;
    let uri = format!("/api/sessions/{sid}");
    let held = call(
        &d,
        Method::GET,
        &format!("{uri}/breakpoints/held"),
        Value::Null,
    )
    .await?
    .1;
    let run_id = held[0]["run_id"].as_str().unwrap_or_default().to_owned();
    // Cancelled through the API (not by the session): the turn fails, nothing holds, and
    // the log closes the hold as ended with its run, once.
    let (status, _) = call(
        &d,
        Method::POST,
        &format!("/api/runs/{run_id}/cancel"),
        json!({}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let id = BreakpointId::new(id.as_str().unwrap_or_default());
    let closed = [
        (id.clone(), None),
        (id, Some(Some(BreakpointRelease::RunEnded))),
    ];
    for _ in 0..100 {
        if breakpoint_log(&d, &ws, &sid).await? == closed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(breakpoint_log(&d, &ws, &sid).await?, closed);
    let held_uri = format!("{uri}/breakpoints/held");
    assert_eq!(
        call(&d, Method::GET, &held_uri, Value::Null).await?.1,
        json!([])
    );
    // Ending the session afterwards (if it has not ended already) logs nothing more.
    call(&d, Method::POST, &format!("{uri}/cancel"), json!({})).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(breakpoint_log(&d, &ws, &sid).await?, closed);
    d.shutdown().await;
    Ok(())
}
