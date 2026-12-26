#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! ASSET-04C: a run that asks for a picture ends, its step waits while others go on, and it runs
//! again with the picture in place. One session of a per-card step (one card at a time) in a
//! folder that is no Git repository, with every YOLO switch on: card C1's asset worker asks for
//! a picture through the fake `codex` CLI and exits; C2 runs, C3 asks too; the daemon restarts;
//! the session is paused, takes C1's file and starts nothing; after Resume C1's node runs again
//! and finds the picture; C3's picture handed in to the running session runs C3 at once. The
//! tool's own refusals are called directly. Fake CLIs only.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, AgentPerformanceCardPayload, BoardColumn, FlowConfigFile, FlowEngineBackend as _,
    NodeId, OutputContract, PictureRequest, PictureRequestState, RunId, Session,
    SessionPictureRequestsResponse, SessionStatus, ToolGrantSet, TurnId, TurnStatus,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    asset_tools::{AssetWorkerTools, ask_for_picture},
    start_daemon_with_detector,
    tool_service::ToolContext,
};
use flow_engine::TurnRoundFlowEngine;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Stands in for the `prometheon-tool` helper (not built for the daemon's tests): the same call
/// on `/mcp` with the run's ticket. Prints the answer, or the error code of a refusal.
const HELPER: &str = r#"#!/usr/bin/env node
const [command, args = '{}'] = process.argv.slice(2);
const params = { name: command.replaceAll('-', '_'), arguments: JSON.parse(args) };
const body = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params });
const headers = { authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET}`, 'content-type': 'application/json' };
(async () => {
  const res = await fetch(process.env.PROMETHEON_TOOL_URL, { method: 'POST', headers, body });
  const reply = await res.json();
  console.log(JSON.stringify(res.status !== 200 ? reply.code : reply.error ?? reply.result.structuredContent));
})();
"#;

/// A 1x1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0, 0, 0,
    1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0d, 0x49, 0x44, 0x41, 0x54,
    0x78, 0xda, 0x63, 0x64, 0xf8, 0xcf, 0x50, 0x0f, 0, 0x03, 0x86, 0x01, 0x80, 0x5a, 0x34, 0x7d,
    0x6b, 0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn write_exe(path: &Path, text: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

async fn boot(data: &Path, bin: &Path) -> TestResult<RunningDaemon> {
    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin.to_owned()]),
        Duration::from_millis(1_500),
    );
    let config = DaemonConfig {
        data_dir: data.to_owned(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?)
}

async fn send(d: &RunningDaemon, method: Method, uri: &str, body: Body) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {value}").into());
    }
    Ok(value)
}

async fn post(d: &RunningDaemon, uri: &str, body: Value) -> TestResult<Value> {
    send(d, Method::POST, uri, Body::from(body.to_string())).await
}

async fn session(d: &RunningDaemon, sid: &str) -> TestResult<Session> {
    let uri = format!("/api/sessions/{sid}");
    Ok(serde_json::from_value(
        send(d, Method::GET, &uri, Body::empty()).await?,
    )?)
}

async fn requests(d: &RunningDaemon, sid: &str) -> TestResult<Vec<PictureRequest>> {
    let uri = format!("/api/sessions/{sid}/picture-requests");
    let got: SessionPictureRequestsResponse =
        serde_json::from_value(send(d, Method::GET, &uri, Body::empty()).await?)?;
    Ok(got.requests)
}

async fn wait_for(
    d: &RunningDaemon,
    sid: &str,
    what: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..600 {
        let s = session(d, sid).await?;
        if what(&s) {
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!(
        "session {sid} never got there: {:?}",
        session(d, sid).await?
    )
    .into())
}

fn column(s: &Session, code: &str) -> Option<BoardColumn> {
    s.cards.iter().find(|c| c.code == code).map(|c| c.column)
}

/// The runs of an asking card's node: one block per CLI start, as the shim wrote it before the
/// CLI ran.
fn runs_of(rec: &Path, code: &str) -> Vec<String> {
    let log = std::fs::read_to_string(rec.join(format!("{code}.log"))).unwrap_or_default();
    log.split("----\n")
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
        .collect()
}

/// (1) to (8): one session lives through the asking, a restart, a pause and the hand-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_asks_for_a_picture_waits_and_runs_again_with_the_picture_in_place() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, ws, data] = ["bin", "helper", "rec", "ws", "data"].map(|d| root.join(d));
    for dir in [&bin, &helper, &rec, &ws, &data] {
        std::fs::create_dir_all(dir)?;
    }
    write_exe(&helper.join("prometheon-tool"), HELPER)?;
    let fake =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let (r, h, f) = (
        rec.display(),
        helper.display(),
        std::fs::canonicalize(fake)?.display().to_string(),
    );
    // An asking card's node writes down, before its CLI starts, whether its picture is there
    // and its prompt, then asks for the picture.
    let shim = format!(
        "#!/bin/sh\nt=; case \"$*\" in *PICTURE_C1*) t=C1 p=hero;; *PICTURE_C3*) t=C3 p=logo;; esac\nif [ -n \"$FLOW_NODE_ID\" ] && [ -n \"$t\" ]; then\n  {{ echo ----; [ -f art/$p.png ] && echo had-picture; printf '%s\\n' \"$@\"; }} >> '{r}'/$t.log\n  export FAKE_CLI_HELPER_CALLS_FILE='{r}'/$t.calls\nfi\nPATH='{h}':\"$PATH\" exec node '{f}' --provider codex \"$@\"\n"
    );
    write_exe(&bin.join("codex"), &shim)?;
    for (code, name) in [("C1", "hero"), ("C3", "logo")] {
        let ask = json!([["ask-for-picture", { "name": name, "prompt": "A hero in red" }]]);
        std::fs::write(rec.join(format!("{code}.calls")), ask.to_string())?;
    }

    let mut d = boot(&data, &bin).await?;
    let project = post(
        &d,
        "/api/projects",
        json!({ "name": "Art", "description": "", "root_path": ws }),
    )
    .await?;
    let worker_config = json!({ "ways": ["by_hand"], "output_path": "art" });
    let runtime = json!({ "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
        "system_prompt": "", "main_prompt": "Make it.", "asset_worker": worker_config,
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] } });
    let made = post(&d, "/api/agents", json!({ "name": "Painter", "role": "Maker", "runtime": runtime,
        "output_contract": { "kind": "asset", "accepted_mimes": [] }, "budgets": { "timeout_secs": 60 } })).await?;
    let agent = AgentId::from(made["id"].as_str().ok_or_else(|| made.to_string())?);
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_pictures", "name": "Pictures", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "turns": [{ "id": "stp_art", "order_index": 1, "title": "Art", "description": "",
            "step_mode": "per_card_loop", "max_parallel_cards": 1 }],
        "inputs": [], "loops": [],
        "agents": [{ "node_id": "painter", "label": "Painter", "agent_id": agent, "turn_id": "stp_art",
            "position": { "x": 200.0, "y": 0.0 } }],
        "connections": [{ "id": "e1", "from_node": "start", "from_port": "out", "to_node": "painter",
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" }]
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
    post(&d, "/api/flows", serde_json::to_value(graph)?).await?;
    // (2) Every YOLO switch on, answers by the orchestrator too.
    let gates = [
        "approve_output",
        "select_items",
        "approve_card",
        "approve_fix",
        "confirm_delivery",
        "limit_decision",
        "pre_turn_wait_for_me",
        "node_human_review",
    ];
    let created = post(&d, "/api/sessions", json!({ "project_id": project["id"], "flow_id": "flw_pictures",
        "title": "Pictures", "brief": "Make the art.", "yolo_enabled": true, "turns": [], "cards_by": "user",
        "yolo": { "auto_resolve_gates": gates, "auto_answer_questions": true } })).await?;
    let sid = created["id"]
        .as_str()
        .ok_or_else(|| created.to_string())?
        .to_owned();
    let cards = [
        ("C1", "Paint the hero PICTURE_C1"),
        ("C2", "Write the notes"),
        ("C3", "PICTURE_C3"),
    ];
    for (code, brief) in cards {
        post(
            &d,
            &format!("/api/sessions/{sid}/cards"),
            json!({ "code": code, "title": code, "brief": brief,
            "column": "Backlog", "tags": [], "depends_on_codes": [] }),
        )
        .await?;
    }

    // (1, 3) C1 asks and frees its place: C2 runs and is done, C3 asks; only then the turn waits.
    let note = "On hold: waiting for your picture on C1, C3";
    let waiting = wait_for(&d, &sid, |s| {
        s.turns
            .first()
            .is_some_and(|t| t.activity.iter().any(|a| a.text == note))
    })
    .await?;
    let turn = waiting.turns.first().ok_or("turn")?;
    assert_eq!(
        (turn.status, column(&waiting, "C2")),
        (TurnStatus::WaitingForYou, Some(BoardColumn::Done))
    );
    let said: Vec<&str> = turn.activity.iter().map(|a| a.text.as_str()).collect();
    assert!(said.contains(&"C1 asked for a picture: hero"), "{said:?}");
    let c1 = waiting.cards.iter().find(|c| c.code == "C1").ok_or("C1")?;
    assert_eq!(c1.column, BoardColumn::InProgress);
    assert_eq!(
        (
            c1.stopped_by.as_ref(),
            c1.sent_back_count,
            turn.stopped_by.as_ref()
        ),
        (None, 0, None)
    );
    assert_ne!(waiting.status, SessionStatus::Failed);
    assert_eq!(runs_of(&rec, "C1").len(), 1, "asked once, never repaired");
    let answered = std::fs::read_to_string(rec.join("C1.calls.out"))?;
    assert!(
        answered.contains("Stop now. You will be run again"),
        "{answered}"
    );
    // (8) The asking invocation is neither a run nor a failure of its agent: only C2's counts.
    let card: AgentPerformanceCardPayload = serde_json::from_value(
        send(
            &d,
            Method::GET,
            &format!("/api/agents/{agent}/card"),
            Body::empty(),
        )
        .await?,
    )?;
    assert_eq!(card.record.total_real_runs, 1, "{card:?}");
    let asked = requests(&d, &sid).await?;
    let [request, logo] = asked.as_slice() else {
        return Err(format!("two requests: {asked:?}").into());
    };
    assert_eq!(request.state, PictureRequestState::Pending);
    assert_eq!(
        (request.name.as_str(), request.target_stem.as_str()),
        ("hero", "art/hero")
    );

    // (7) Outside a session the tool is refused, and so is the ninth picture one run waits for.
    let store = d.state().workspaces.open(&ws).await?;
    let mut ctx = ToolContext {
        invocation_id: "inv_many".into(),
        run_id: RunId::from("run_many"),
        node_id: NodeId::from("painter"),
        kind: InvocationKind::Work,
        session_id: None,
        turn_id: Some(TurnId::new("trn_direct")),
        card_id: None,
        workspace_root: ws.clone(),
        working_dir: ws.clone(),
        asset_worker: Some(AssetWorkerTools {
            agent_id: agent.clone(),
            config: serde_json::from_value(worker_config)?,
            makes_pictures: false,
            supports_vision: None,
        }),
        grants: ToolGrantSet::default(),
        output_contract: OutputContract::Any,
    };
    let call = |n: usize| json!({ "name": format!("p{n}"), "prompt": "A tree" });
    let outside = ask_for_picture(&store, &ctx, call(0)).await;
    assert!(
        outside.is_error
            && outside
                .payload
                .to_string()
                .contains("only in a run of a session")
    );
    ctx.session_id = Some(waiting.id.clone());
    for n in 1..=9 {
        let reply = ask_for_picture(&store, &ctx, call(n)).await;
        assert_eq!(reply.is_error, n == 9, "{n}: {:?}", reply.payload);
        let text = reply.payload.to_string();
        assert!(
            n < 9 || text.contains("already waits for 8 pictures"),
            "{text}"
        );
    }
    drop(store);

    // (5) A restart changes nothing: still pending, C1 not run again.
    d.shutdown().await;
    d = boot(&data, &bin).await?;
    let after = session(&d, &sid).await?;
    assert_eq!(
        after.turns.first().map(|t| t.status),
        Some(TurnStatus::WaitingForYou)
    );
    assert_eq!(
        requests(&d, &sid).await?.first().map(|r| &r.state),
        Some(&PictureRequestState::Pending)
    );

    // (6) A paused session takes the file and starts nothing.
    post(&d, &format!("/api/sessions/{sid}/pause"), json!({})).await?;
    let paused = wait_for(&d, &sid, |s| s.status == SessionStatus::Paused).await?;
    for _ in 0..200 {
        if !d.state().session_drivers.driving(&paused.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let uri = format!(
        "/api/sessions/{sid}/picture-requests/{}/file?name=hero.png",
        request.id
    );
    send(&d, Method::POST, &uri, Body::from(PNG)).await?;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(
        runs_of(&rec, "C1").len(),
        1,
        "a paused session starts nothing"
    );
    assert!(!ws.join("art/hero.png").exists());

    // (4) After Resume C1's node runs again and finds the picture in place before its CLI starts.
    post(&d, &format!("/api/sessions/{sid}/resume"), json!({})).await?;
    wait_for(&d, &sid, |s| column(s, "C1") == Some(BoardColumn::Done)).await?;
    let runs = runs_of(&rec, "C1");
    let again = runs.get(1).ok_or("C1 ran again")?;
    assert!(again.starts_with("had-picture\n"), "{again}");
    assert!(
        again.contains("## Pictures the person made for you") && again.contains("art/hero.png"),
        "{again}"
    );
    assert_eq!(std::fs::read(ws.join("art/hero.png"))?, PNG);
    let store = d.state().workspaces.open(&ws).await?;
    let made = store
        .db()
        .get_asset_try(&request.try_id)
        .await?
        .ok_or("try")?;
    assert_eq!(
        made.taken.map(|t| t.relative_path),
        Some("art/hero.png".to_owned())
    );
    let saved: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind LIKE '%asset_saved'")
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(saved, 1);
    // Asked again for the same name, the stored picture is the answer and nothing is stored.
    let answers = std::fs::read_to_string(rec.join("C1.calls.out"))?;
    let second = answers.lines().nth(1).ok_or("second answer")?;
    assert!(
        second.contains("asset_saved") && second.contains("art/hero.png"),
        "{second}"
    );
    let hero: Vec<_> = requests(&d, &sid)
        .await?
        .into_iter()
        .filter(|r| r.name == "hero")
        .collect();
    assert_eq!(hero.len(), 1);
    // C3's picture, handed in to the session that runs, runs C3 at once.
    let uri = format!("/api/sessions/{sid}/picture-requests/{}/file", logo.id);
    send(&d, Method::POST, &uri, Body::from(PNG)).await?;
    wait_for(&d, &sid, |s| column(s, "C3") == Some(BoardColumn::Done)).await?;
    let c3 = runs_of(&rec, "C3");
    assert!(
        c3.len() == 2 && c3.get(1).is_some_and(|r| r.starts_with("had-picture\n")),
        "{c3:?}"
    );
    d.shutdown().await;
    Ok(())
}
