#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The session socket over fake CLIs: a session's turn events arrive live, a reconnect with
//! `since_seq` replays only later events, an unknown session answers 404 before the upgrade, and
//! a socket opened on a read-only store ends once a write open replaces that store.

mod support;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, EventPayload, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, Session, SessionEvent, StoredEvent,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes;

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let bin: PathBuf =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(bin),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {value}").into());
    }
    Ok(value)
}

/// Boots a daemon on `data` with the fake Hermes CLI.
async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes)).await?)
}

/// Boots a daemon with a two-step flow (a slow step, then a quick one) and launches it.
async fn boot_and_launch(data: &Path, ws: &Path) -> TestResult<(RunningDaemon, Session)> {
    let d = boot(data).await?;
    for (id, prompt) in [("agt_ok", "Go"), ("agt_slow", "#fake sleep_ms=1500\nGo")] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    let step = |id: &str, agent: &str, i: u32, from: (&str, &str)| {
        (
            json!({"id": id, "order_index": i, "title": id, "description": "", "output_kind": "Any"}),
            json!({"node_id": format!("n_{id}"), "label": id, "agent_id": agent, "turn_id": id, "position": {"x": i, "y": 0}}),
            json!({"id": format!("e_{id}"), "from_node": from.0, "from_port": from.1, "to_node": format!("n_{id}"), "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}),
        )
    };
    let (t1, a1, l1) = step("s1", "agt_slow", 1, ("start", "out"));
    let (t2, a2, l2) = step("s2", "agt_ok", 2, ("n_s1", "text"));
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_ws", "name": "ws", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [t1, t2], "inputs": [], "loops": [], "agents": [a1, a2], "connections": [l1, l2],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let project = send(&d, Method::POST, "/api/projects", body).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_ws", "title": "ws", "brief": "Goal", "yolo_enabled": false, "turns": []});
    let session = serde_json::from_value(send(&d, Method::POST, "/api/sessions", req).await?)?;
    Ok((d, session))
}

/// Opens a WebSocket on `path`; answers the HTTP status line when the upgrade is refused.
async fn ws_open(d: &RunningDaemon, path: &str) -> TestResult<Result<TcpStream, String>> {
    let host = d.addr().to_string();
    let mut stream = TcpStream::connect(d.addr()).await?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            return Err("EOF during handshake".into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head)?;
    if head.starts_with("HTTP/1.1 101") {
        return Ok(Ok(stream));
    }
    Ok(Err(head.lines().next().unwrap_or_default().to_owned()))
}

/// The next text frame as a stored event, or `None` on close or after `idle` without one.
async fn next_event(stream: &mut TcpStream, idle: Duration) -> TestResult<Option<StoredEvent>> {
    loop {
        let mut head = [0_u8; 2];
        match tokio::time::timeout(idle, stream.read_exact(&mut head)).await {
            Err(_) => return Ok(None),
            Ok(read) => read?,
        };
        let len = match head[1] & 0x7f {
            126 => usize::from(stream.read_u16().await?),
            127 => usize::try_from(stream.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut payload = vec![0_u8; len];
        stream.read_exact(&mut payload).await?;
        match head[0] & 0x0f {
            // An unsaved frame (`seq` 0, such as the end of the replay) is not a stored event.
            0x1 if serde_json::from_slice::<serde_json::Value>(&payload)?["seq"] == 0 => {}
            0x1 => return Ok(Some(serde_json::from_slice(&payload)?)),
            0x8 => return Ok(None),
            _ => {}
        }
    }
}

fn is_session_finished(e: &StoredEvent) -> bool {
    matches!(
        e.payload,
        EventPayload::Session(SessionEvent::SessionFinished { .. })
    )
}

#[tokio::test]
async fn session_socket_streams_live_and_replays_after_since_seq() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session) = boot_and_launch(data.path(), ws.path()).await?;
    let path = format!("/api/sessions/{}/ws", session.id);

    let mut live = ws_open(&d, &path).await??;
    let mut first = Vec::new();
    while let Some(event) = next_event(&mut live, Duration::from_secs(30)).await? {
        let done = is_session_finished(&event);
        first.push(event);
        if done {
            break;
        }
    }
    drop(live);
    assert!(first.last().is_some_and(is_session_finished), "{first:?}");
    assert!(first.windows(2).all(|w| w[0].seq < w[1].seq));
    assert!(
        first
            .iter()
            .all(|e| e.session_id.as_ref() == Some(&session.id))
    );
    let turn_events = |events: &[StoredEvent]| -> Vec<String> {
        let names = events.iter().filter_map(|e| match &e.payload {
            EventPayload::Session(SessionEvent::TurnStarted { step_id, .. }) => {
                Some(format!("start {step_id}"))
            }
            EventPayload::Session(SessionEvent::TurnFinished { status, .. }) => {
                Some(format!("{status:?}"))
            }
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        });
        names.collect()
    };
    assert_eq!(
        turn_events(&first),
        ["start s1", "Done", "start s2", "Done"]
    );
    assert!(
        first
            .iter()
            .any(|e| matches!(e.payload, EventPayload::Run(_))),
        "run events of the session's runs are on its socket"
    );

    // Reconnect after the first turn finished: only the later events come back.
    let cut = first
        .iter()
        .find(|e| {
            matches!(
                e.payload,
                EventPayload::Session(SessionEvent::TurnFinished { .. })
            )
        })
        .map(|e| e.seq)
        .ok_or("no TurnFinished")?;
    let mut again = ws_open(&d, &format!("{path}?since_seq={cut}")).await??;
    let mut replayed = Vec::new();
    while let Some(event) = next_event(&mut again, Duration::from_millis(800)).await? {
        replayed.push(event.seq);
    }
    let later: Vec<u64> = first.iter().map(|e| e.seq).filter(|s| *s > cut).collect();
    assert_eq!(replayed, later);

    let refused = ws_open(&d, "/api/sessions/ses_missing/ws").await?;
    assert!(
        refused.as_ref().is_err_and(|line| line.contains(" 404")),
        "{:?}",
        refused.err()
    );
    d.shutdown().await;
    Ok(())
}

/// Reads `stream` until the socket ends; answers the events it delivered first. Fails when it
/// stays open for `limit`.
async fn events_until_closed(
    stream: &mut TcpStream,
    limit: Duration,
) -> TestResult<Vec<StoredEvent>> {
    let deadline = tokio::time::Instant::now() + limit;
    let mut events = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(format!("the socket stayed open; it delivered {events:?}").into());
        }
        match next_event(stream, left).await? {
            Some(event) => events.push(event),
            None if tokio::time::Instant::now() < deadline => return Ok(events),
            None => {}
        }
    }
}

fn is_settings_changed(e: &StoredEvent) -> bool {
    matches!(
        e.payload,
        EventPayload::Session(SessionEvent::SettingsChanged { .. })
    )
}

/// After a restart the first read opens the workspace store read-only, and a session socket
/// follows that store. A write open then replaces it while the socket still holds it: the
/// socket ends (its client reconnects), and the reconnect delivers what was written, instead
/// of staying open on the replaced store with no further event.
#[tokio::test]
async fn session_socket_ends_when_a_write_replaces_its_read_only_store() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session) = boot_and_launch(data.path(), ws.path()).await?;
    let path = format!("/api/sessions/{}/ws", session.id);
    let mut live = ws_open(&d, &path).await??;
    let mut last = 0;
    while let Some(event) = next_event(&mut live, Duration::from_secs(30)).await? {
        last = event.seq;
        if is_session_finished(&event) {
            break;
        }
    }
    drop(live);
    d.shutdown().await;

    let d = boot(data.path()).await?;
    let mut socket = ws_open(&d, &format!("{path}?since_seq={last}")).await??;
    let yolo = json!({"yolo": {"auto_answer_questions": true}});
    let uri = format!("/api/sessions/{}/yolo", session.id);
    send(&d, Method::PATCH, &uri, yolo).await?;
    events_until_closed(&mut socket, Duration::from_secs(10)).await?;

    let mut again = ws_open(&d, &format!("{path}?since_seq={last}")).await??;
    let first = next_event(&mut again, Duration::from_secs(5)).await?;
    assert!(first.as_ref().is_some_and(is_settings_changed), "{first:?}");
    d.shutdown().await;
    Ok(())
}

/// The global stream carries each agent's start and end (WALL fix round): the watch wall
/// learns from them which tiles to add and to take away, without polling.
#[tokio::test]
async fn global_socket_carries_a_real_runs_invocation_starts_and_ends() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session) = boot_and_launch(data.path(), ws.path()).await?;
    let mut global = ws_open(&d, "/ws/global?since_seq=0").await??;
    let mut seen = Vec::new();
    while let Some(event) = next_event(&mut global, Duration::from_secs(30)).await? {
        let done = is_session_finished(&event);
        assert_eq!(event.session_id.as_ref(), Some(&session.id));
        match event.payload {
            EventPayload::Session(SessionEvent::InvocationStarted { node_id, .. }) => {
                seen.push(format!("start {node_id}"));
            }
            EventPayload::Session(SessionEvent::InvocationFinished { node_id, .. }) => {
                seen.push(format!("end {node_id}"));
            }
            EventPayload::Session(_) | EventPayload::Run(_) => {}
        }
        if done {
            break;
        }
    }
    assert_eq!(seen, ["start n_s1", "end n_s1", "start n_s2", "end n_s2"]);
    Ok(())
}
