#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A session runs a hand-made flow over a fake CLI (CUSTOM-02B): its steps one after another in
//! their order; a step that waits for the person asks in every round with every YOLO switch on,
//! Continue lets it run and Stop here ends the session, also across a restart; a failed step
//! holds until Retry turn, and a retry of an earlier round's failure waits behind the new
//! round's gate; a step takes only what it asks for, also of a node that is off; in a card line
//! the gate opens once the first card can enter; a plain run of such a flow is refused.
//! An after step is told what its delivered round finished, and no other step is (MIXED-03).

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentProfile, CardExecutionState, CliProviderDetector, DisabledNodeRef, EventFilter,
    EventPayload, EventStore, FlowConfigFile, FlowEngineBackend, FlowId, GateKind,
    HarnessDetection, HarnessId, LoginState, NodeId, ProjectSettingsFile, Session,
    SessionCheckpoint, SessionEvent, SessionId, SessionStatus, TurnStatus, WorkspacePaths,
    session_runtime::OpenGate,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, WorkspaceStore,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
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

async fn send(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    match send(d, m, uri, body).await? {
        (status, value) if status.is_success() => Ok(value),
        (status, value) => Err(format!("{uri}: {status} {value}").into()),
    }
}

/// Starts a daemon over `root/data` whose fake Hermes CLI answers each prompt by the first
/// marker of `answers` it holds: it logs the prompt to `root/<marker>.log` and runs the
/// marker's shell lines (the prompt is `$1`). `PATH` is the test's own.
async fn start(root: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(root.join("hermes")));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

/// Writes the fake CLI and one agent per marker (`agt_<marker>`), starts the daemon and makes
/// the project of `root/ws`; gives the daemon and the project's id.
async fn boot(root: &Path, answers: &[(&str, &str)]) -> TestResult<(RunningDaemon, Value)> {
    let dir = root.display();
    let mut cases = String::new();
    for (marker, lines) in answers {
        std::fs::write(
            root.join(format!("{marker}.sh")),
            lines.replace("D/", &format!("{dir}/")),
        )?;
        {
            use std::fmt::Write as _;
            let _ = writeln!(
                cases,
                "*{marker}*) printf '%s\\n' \"$p\" >> '{dir}/{marker}.log'; exec sh '{dir}/{marker}.sh' \"$p\" ;;"
            );
        }
    }
    let script = format!("#!/bin/sh\np=\"$*\"\ncase \"$p\" in\n{cases}*) echo done ;;\nesac\n");
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    std::fs::create_dir_all(root.join("ws"))?;
    let d = start(root).await?;
    for (marker, _) in answers {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": format!("agt_{}", marker.to_lowercase()), "project_id": null, "name": marker, "role": "worker",
            "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": marker, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        let data = root.join("data");
        persist_global_agent_profile_file_first(
            &d.state().db,
            &data,
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    let project = json!({"name": "P", "description": "", "root_path": root.join("ws")});
    let project = ok(&d, Method::POST, "/api/projects", project).await?;
    Ok((d, project["id"].clone()))
}

/// Saves the flow `id` of `steps`, its agents `(node, marker, step)` (a step's checker returns
/// a Verdict) and its hand-offs `(from, to, to_port)` (from a node's text, or `start`).
async fn save_flow(
    d: &RunningDaemon,
    id: &str,
    steps: Value,
    agents: &[(&str, &str, &str)],
    links: &[(&str, &str, &str)],
) -> TestResult {
    let checkers: Vec<&str> = (steps.as_array().into_iter().flatten())
        .filter_map(|s| s["check_by"].as_str())
        .collect();
    let agents: Vec<Value> = (agents.iter().enumerate())
        .map(|(x, (node, marker, step))| {
            let mut agent = json!({"node_id": node, "label": node, "turn_id": step,
            "agent_id": format!("agt_{}", marker.to_lowercase()), "position": {"x": x, "y": 0}});
            if checkers.contains(node) {
                agent["output_kind"] = json!("Verdict");
            }
            agent
        })
        .collect();
    let links: Vec<Value> = (links.iter())
        .map(|(from, to, port)| {
            let out = if *from == "start" { "out" } else { "text" };
            json!({"id": format!("{from}-{to}-{port}"), "from_node": from, "from_port": out, "to_node": to,
                "to_port": port, "kind": "Forward", "interaction": "OutputHandoff"})
        })
        .collect();
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 99, "y": 0}},
        "turns": steps, "agents": agents, "connections": links, "inputs": [], "loops": [],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(d, Method::POST, "/api/flows", graph).await.map(drop)
}

/// Every YOLO switch on.
fn yolo_all() -> Value {
    json!({"auto_resolve_gates": ["approve_output", "select_items", "approve_card", "approve_fix",
        "confirm_delivery", "limit_decision", "pre_turn_wait_for_me", "node_human_review"],
        "auto_answer_questions": true})
}

async fn launch(
    d: &RunningDaemon,
    project: &Value,
    flow: &str,
    rounds: u32,
    more: Value,
) -> TestResult<SessionId> {
    let mut req = json!({"project_id": project, "flow_id": flow, "title": flow, "brief": "Ship it BRIEF-MARKER",
        "yolo_enabled": true, "yolo": yolo_all(), "turns": [], "max_rounds": rounds, "delivery_policy": "Manual"});
    if let (Some(req), Some(more)) = (req.as_object_mut(), more.as_object()) {
        req.extend(more.clone());
    }
    let s = ok(d, Method::POST, "/api/sessions", req).await?;
    Ok(SessionId::new(s["id"].as_str().ok_or("no id")?))
}

async fn store_of(d: &RunningDaemon, root: &Path) -> TestResult<Arc<WorkspaceStore>> {
    match d.state().workspaces.lookup(&root.join("ws")).await? {
        WorkspaceLookup::Open(store) => Ok(store),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => Err("workspace not open".into()),
    }
}

/// What a wait looks at: the session as read, its checkpoints and its "Wait for me" gates
/// (oldest first, each with whether it is open).
struct Seen {
    s: Session,
    cps: Vec<SessionCheckpoint>,
    waits: Vec<(OpenGate, bool)>,
}

/// Reads the session until `done` holds (at most 90 s).
async fn wait_for(
    d: &RunningDaemon,
    root: &Path,
    sid: &SessionId,
    done: impl Fn(&Seen) -> bool,
) -> TestResult<Seen> {
    let mut last = String::new();
    for _ in 0..900 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        let db = store_of(d, root).await?;
        let (cps, gates) = (
            db.db().list_checkpoints(sid).await?,
            db.db().list_gates(Some(sid)).await?,
        );
        let waits = (gates.into_iter())
            .filter(|(g, _)| g.kind == GateKind::PreTurnWaitForMe)
            .collect();
        let seen = Seen { s, cps, waits };
        if done(&seen) {
            return Ok(seen);
        }
        let turns: Vec<_> = (seen.s.turns.iter())
            .map(|t| (&t.title, t.status, t.activity.last().map(|a| &a.text)))
            .collect();
        let cps: Vec<_> = (seen.cps.iter())
            .map(|cp| (&cp.turn_id, &cp.card_id, cp.state, cp.round))
            .collect();
        last = format!("{:?} {turns:?} {cps:?} {:?}", seen.s.status, seen.waits);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session never got there: {last}").into())
}

fn open_wait(seen: &Seen) -> Option<&OpenGate> {
    seen.waits.iter().find_map(|(g, open)| open.then_some(g))
}

async fn decide(d: &RunningDaemon, sid: &SessionId, gate: &OpenGate, decision: &str) -> TestResult {
    let uri = format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id);
    let body = json!({"expected_version": gate.version, "decision": {"decision": decision}});
    ok(d, Method::POST, &uri, body).await.map(drop)
}

fn turn_id(s: &Session, title: &str) -> TestResult<String> {
    let turn = s
        .turns
        .iter()
        .find(|t| t.title == title)
        .ok_or("no such turn")?;
    Ok(turn.id.to_string())
}

fn turn_status(seen: &Seen, title: &str) -> Option<TurnStatus> {
    seen.s
        .turns
        .iter()
        .find(|t| t.title == title)
        .map(|t| t.status)
}

fn log(root: &Path, marker: &str) -> String {
    std::fs::read_to_string(root.join(format!("{marker}.log"))).unwrap_or_default()
}

/// The checkpoints at the turn `title` of the card `code` (`None`: of the whole step).
fn cps_of<'a>(seen: &'a Seen, title: &str, code: Option<&str>) -> Vec<&'a SessionCheckpoint> {
    let turn = seen
        .s
        .turns
        .iter()
        .find(|t| t.title == title)
        .map(|t| &t.id);
    let card = |id: &flow_contracts::CardId| {
        (seen.s.cards.iter()).any(|c| &c.id == id && Some(c.code.as_str()) == code)
    };
    (seen.cps.iter())
        .filter(|cp| Some(&cp.turn_id) == turn && cp.card_id.as_ref().map_or(code.is_none(), card))
        .collect()
}

fn card_cps<'a>(seen: &'a Seen, title: &str, code: &str) -> Vec<&'a SessionCheckpoint> {
    cps_of(seen, title, Some(code))
}

#[tokio::test]
async fn a_hand_made_flow_runs_its_steps_in_order_and_each_takes_only_what_it_asks_for()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let answers = [
        ("ONE_STEP", "[ -f D/one-ok ] || exit 1\necho HANDED-BY-ONE"),
        // Over three lines: a line that is a JSON object is not an answer's text for Hermes.
        (
            "TWO_STEP",
            "printf '{\\n\"price\":3,\"note\":\"LEFT-OUT-OF-THREE\"\\n}\\n'",
        ),
        ("THREE_STEP", "echo done"),
        ("A_STEP", "echo HANDED-BY-A"),
        ("B_STEP", "echo done"),
        ("C_STEP", "echo done"),
    ];
    let (d, project) = boot(&root, &answers).await?;
    let outcome = narrowed(&d, &root, &project).await;
    d.shutdown().await;
    outcome
}

async fn narrowed(d: &RunningDaemon, root: &Path, project: &Value) -> TestResult {
    // Listed out of order: they run by `order_index`. Two waits for the person and takes
    // nothing; Three takes the price of Two's answer and a field the request does not have.
    let some = |source: &str, field: &str| json!({"mode": "selected_fields", "source": source, "fields": [field]});
    let steps = json!([
        {"id": "s_three", "order_index": 3, "title": "Three", "description": "",
            "inputs": [some("n_two", "price"), some("input", "goal")]},
        {"id": "s_two", "order_index": 2, "title": "Two", "description": "", "wait_for_me": true,
            "inputs": [{"mode": "none", "source": "n_one"}, {"mode": "none", "source": "input"}]},
        {"id": "s_one", "order_index": 1, "title": "One", "description": ""},
    ]);
    let agents = [
        ("n_one", "ONE_STEP", "s_one"),
        ("n_two", "TWO_STEP", "s_two"),
        ("n_three", "THREE_STEP", "s_three"),
    ];
    let links = [
        ("start", "n_one", "prompt"),
        ("n_one", "n_two", "prompt"),
        ("n_two", "n_three", "prompt"),
    ];
    save_flow(d, "flw_custom", steps, &agents, &links).await?;
    let sid = launch(d, project, "flw_custom", 1, json!({})).await?;
    // One fails and holds the session; Retry turn runs it again.
    let failed = |s: &Seen| {
        cps_of(s, "One", None)
            .iter()
            .any(|cp| cp.state == CardExecutionState::Failed)
    };
    let seen = wait_for(d, root, &sid, failed).await?;
    assert!(
        log(root, "TWO_STEP").is_empty(),
        "nothing after a failed step runs"
    );
    std::fs::write(root.join("one-ok"), "")?;
    let one = turn_id(&seen.s, "One")?;
    ok(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/turns/{one}/retry"),
        json!({}),
    )
    .await?;
    // Two waits for the person, every YOLO switch on, in the default words.
    let seen = wait_for(d, root, &sid, |s| open_wait(s).is_some()).await?;
    let gate = open_wait(&seen).ok_or("no gate")?;
    assert!(
        gate.prompt
            .contains("Continue lets this step run for this round"),
        "{}",
        gate.prompt
    );
    assert!(
        log(root, "TWO_STEP").is_empty(),
        "Two started before Continue"
    );
    assert_eq!(turn_status(&seen, "One"), Some(TurnStatus::Done));
    decide(d, &sid, gate, "approve").await?;
    let seen = wait_for(d, root, &sid, |s| s.s.status == SessionStatus::Completed).await?;
    // In order: each step's first start.
    let db = store_of(d, root).await?;
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let mut order: Vec<String> = Vec::new();
    for e in db.db().event_store().replay(&filter, 0, u32::MAX).await? {
        if let EventPayload::Session(SessionEvent::TurnStarted { turn_id, .. }) = e.payload {
            let title = (seen.s.turns.iter())
                .find(|t| t.id == turn_id)
                .map(|t| t.title.clone());
            if let Some(title) = title.filter(|t| !order.contains(t)) {
                order.push(title);
            }
        }
    }
    assert_eq!(order, ["One", "Two", "Three"]);
    // What each step took: One the whole request; Two nothing of One nor of the request;
    // Three the price only, and none of the request (it is no JSON object), told so.
    let (one, two, three) = (
        log(root, "ONE_STEP"),
        log(root, "TWO_STEP"),
        log(root, "THREE_STEP"),
    );
    assert!(one.contains("BRIEF-MARKER"), "{one}");
    assert!(
        !two.contains("HANDED-BY-ONE") && !two.contains("BRIEF-MARKER") && two.contains("TWO_STEP"),
        "{two}"
    );
    assert!(
        three.contains("price")
            && !three.contains("LEFT-OUT-OF-THREE")
            && !three.contains("BRIEF-MARKER"),
        "{three}"
    );
    let told = (seen.s.turns.iter())
        .find(|t| t.title == "Three")
        .into_iter()
        .flat_map(|t| &t.activity);
    let told: Vec<&str> = told
        .map(|a| a.text.as_str())
        .filter(|t| t.starts_with("Not found"))
        .collect();
    assert_eq!(
        told,
        ["Not found in what you asked for: goal. The step goes on without them"]
    );
    // Stop here ends the session as stopped; Two never runs.
    std::fs::remove_file(root.join("TWO_STEP.log"))?;
    let sid = launch(d, project, "flw_custom", 1, json!({})).await?;
    let seen = wait_for(d, root, &sid, |s| open_wait(s).is_some()).await?;
    decide(d, &sid, open_wait(&seen).ok_or("no gate")?, "stop").await?;
    wait_for(d, root, &sid, |s| s.s.status == SessionStatus::Stopped).await?;
    assert!(log(root, "TWO_STEP").is_empty(), "Two ran after Stop here");
    // A plain run asks no one and narrows nothing: refused.
    let run = json!({"project_id": project});
    let (status, body) = send(d, Method::POST, "/api/flows/flw_custom/runs", run.clone()).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("This flow has a step that waits for you. Start it as a session."),
        "{body}"
    );
    // C takes nothing of B, which is off, and some fields of A, which stands in for B: it
    // takes nothing of A (the stricter), and the session starts and runs.
    let steps = json!([
        {"id": "s_a", "order_index": 1, "title": "A", "description": ""},
        {"id": "s_b", "order_index": 2, "title": "B", "description": ""},
        {"id": "s_c", "order_index": 3, "title": "C", "description": "",
            "inputs": [{"mode": "none", "source": "n_b"}, some("n_a", "price")]},
    ]);
    let agents = [
        ("n_a", "A_STEP", "s_a"),
        ("n_b", "B_STEP", "s_b"),
        ("n_b2", "B_STEP", "s_b"),
        ("n_c", "C_STEP", "s_c"),
    ];
    let links = [
        ("start", "n_a", "prompt"),
        ("n_a", "n_b", "prompt"),
        ("n_a", "n_b2", "prompt"),
        ("n_b", "n_c", "prompt"),
        ("n_a", "n_c", "feedback"),
    ];
    save_flow(d, "flw_off", steps, &agents, &links).await?;
    let sid = launch(
        d,
        project,
        "flw_off",
        1,
        json!({"disabled_node_ids": ["n_b"]}),
    )
    .await?;
    let seen = wait_for(d, root, &sid, |s| {
        matches!(
            s.s.status,
            SessionStatus::Completed | SessionStatus::Failed | SessionStatus::NeedsYou
        )
    })
    .await?;
    assert_eq!(
        seen.s.status,
        SessionStatus::Completed,
        "{:?}",
        seen.s.turns
    );
    let (b, c) = (log(root, "B_STEP"), log(root, "C_STEP"));
    assert!(b.contains("HANDED-BY-A"), "B2 takes A whole: {b}");
    assert!(c.contains("C_STEP") && !c.contains("HANDED-BY-A"), "{c}");
    let (status, body) = send(d, Method::POST, "/api/flows/flw_off/runs", run.clone()).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("Step 'C' takes only part of what it is handed. Start it as a session."),
        "{body}"
    );
    // An enabled HumanReview node refuses a plain run, runs in a session, and allows a plain
    // run once disabled (without executing the disabled node).
    let hr_flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_hr", "name": "flw_hr", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "s_hr", "order_index": 1, "title": "HR", "description": ""}],
        "agents": [
            {"node_id": "n_work", "label": "n_work", "turn_id": "s_hr", "agent_id": "agt_b_step", "position": {"x": 1, "y": 0}},
            {"node_id": "n_rev", "label": "n_rev", "turn_id": "s_hr", "agent_id": "agt_c_step", "gate_role": "HumanReview", "position": {"x": 2, "y": 0}},
        ],
        "connections": [
            {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_work", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e2", "from_node": "n_work", "from_port": "text", "to_node": "n_rev", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
        ],
        "inputs": [], "loops": [],
    }))?;
    let hr_graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&hr_flow)?)?;
    ok(d, Method::POST, "/api/flows", hr_graph).await?;
    let (status, body) = send(d, Method::POST, "/api/flows/flw_hr/runs", run.clone()).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string().contains("Start it as a session."),
        "{body}"
    );
    let pid = project.as_str().ok_or("no project id")?;
    ok(
        d,
        Method::PUT,
        &format!("/api/projects/{pid}/flows/flw_hr"),
        json!({"slot_assignments": {"n_work": "agt_b_step"}}),
    )
    .await?;
    let (status, body) = send(
        d,
        Method::POST,
        &format!("/api/projects/{pid}/flows/flw_hr/runs"),
        json!({"brief": "Ship it"}),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string().contains("Start it as a session."),
        "{body}"
    );
    let sid = launch(d, project, "flw_hr", 1, json!({})).await?;
    wait_for(d, root, &sid, |s| s.s.status == SessionStatus::NeedsYou).await?;
    let hr_gate = store_of(d, root)
        .await?
        .db()
        .list_gates(Some(&sid))
        .await?
        .into_iter()
        .find_map(|(g, open)| (open && g.kind == GateKind::NodeHumanReview).then_some(g))
        .ok_or("no human review gate")?;
    decide(d, &sid, &hr_gate, "approve").await?;
    wait_for(d, root, &sid, |s| s.s.status == SessionStatus::Completed).await?;
    let sf = WorkspacePaths::of(&root.join("ws")).settings_file;
    let mut ps: ProjectSettingsFile = std::fs::read_to_string(&sf)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    ps.disabled_nodes = Some(vec![DisabledNodeRef {
        flow_id: FlowId::new("flw_hr"),
        node_id: NodeId::new("n_rev"),
    }]);
    std::fs::write(&sf, serde_json::to_vec(&ps)?)?;
    let _ = std::fs::remove_file(root.join("C_STEP.log"));
    for (uri, payload) in [
        ("/api/flows/flw_hr/runs".to_owned(), run),
        (
            format!("/api/projects/{pid}/flows/flw_hr/runs"),
            json!({"brief": "Ship it"}),
        ),
    ] {
        let started = ok(d, Method::POST, &uri, payload).await?;
        let rid = started["run_id"].as_str().ok_or("no run_id")?;
        let mut plain_ok = false;
        for _ in 0..200 {
            let got = ok(d, Method::GET, &format!("/api/runs/{rid}"), Value::Null).await?;
            if got["summary"]["status"] == "Succeeded" {
                plain_ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(plain_ok, "{uri} with disabled HumanReview did not finish");
        assert!(
            log(root, "C_STEP").is_empty(),
            "disabled n_rev ran on {uri}"
        );
    }
    // AC #5: 'Fetch & sum' warns (`step_name_invalid`) without blocking session launch/run,
    // while two steps sharing one name refuse session launch with 422 and `step_name_taken`.
    save_flow(
        d,
        "flw_warn",
        json!([{"id": "s_warn", "order_index": 1, "title": "Fetch & sum", "description": ""}]),
        &[("n_warn", "B_STEP", "s_warn")],
        &[("start", "n_warn", "prompt")],
    )
    .await?;
    let val = ok(d, Method::POST, "/api/flows/flw_warn/validate", json!({})).await?;
    assert!(
        val["warnings"]
            .as_array()
            .is_some_and(|w| w.iter().any(|d| d["code"] == "step_name_invalid")),
        "{val}"
    );
    let sid = launch(d, project, "flw_warn", 1, json!({})).await?;
    let seen = wait_for(d, root, &sid, |s| s.s.status == SessionStatus::Completed).await?;
    assert_eq!(turn_status(&seen, "Fetch & sum"), Some(TurnStatus::Done));
    save_flow(
        d,
        "flw_dup_step",
        json!([
            {"id": "s_d1", "order_index": 1, "title": "Same", "description": ""},
            {"id": "s_d2", "order_index": 2, "title": "Same", "description": ""},
        ]),
        &[("n_d1", "B_STEP", "s_d1"), ("n_d2", "C_STEP", "s_d2")],
        &[("start", "n_d1", "prompt"), ("n_d1", "n_d2", "prompt")],
    )
    .await?;
    let (status, body) = send(
        d,
        Method::POST,
        "/api/sessions",
        json!({"project_id": project, "flow_id": "flw_dup_step", "title": "dup", "brief": "Ship it",
            "yolo_enabled": true, "yolo": yolo_all(), "turns": [], "max_rounds": 1, "delivery_policy": "Manual"}),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("step_name_taken"), "{body}");
    // A step moved after the step that takes its output refuses launch, naming both steps.
    save_flow(
        d,
        "flw_moved",
        json!([
            {"id": "s_m1", "order_index": 2, "title": "Check risk", "description": ""},
            {"id": "s_m2", "order_index": 1, "title": "Place order", "description": ""},
        ]),
        &[("n_m1", "B_STEP", "s_m1"), ("n_m2", "C_STEP", "s_m2")],
        &[("start", "n_m1", "prompt"), ("n_m1", "n_m2", "prompt")],
    )
    .await?;
    let (status, body) = send(
        d,
        Method::POST,
        "/api/sessions",
        json!({"project_id": project, "flow_id": "flw_moved", "title": "moved", "brief": "Ship it",
            "yolo_enabled": true, "yolo": yolo_all(), "turns": [], "max_rounds": 1, "delivery_policy": "Manual"}),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let sentence = "Step 'Place order' takes the output of step 'Check risk', which runs after it";
    assert!(body.to_string().contains(sentence), "{body}");
    Ok(())
}

/// Plan makes K-1 and K-2; Build (per card) waits for the person and fails K-2; Review rejects.
const ROUND_ANSWERS: [(&str, &str); 3] = [
    (
        "PLAN_STEP",
        r#"echo '[{"code":"K-1","title":"One","brief":"x"},{"code":"K-2","title":"FAILME two","brief":"FAILME"}]'"#,
    ),
    ("REVIEW_STEP", "printf 'rejected\\nnot yet\\n'"),
    (
        "BUILD_STEP",
        "case \"$1\" in *FAILME*) exit 1 ;; esac\necho built",
    ),
];

#[tokio::test]
async fn wait_for_me_asks_in_every_round_also_after_a_restart_and_a_retry_waits_behind_it()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root, &ROUND_ANSWERS).await?;
    let steps = json!([
        {"id": "s_plan", "order_index": 1, "title": "Plan", "description": "", "output_kind": "Cards"},
        {"id": "s_build", "order_index": 2, "title": "Build", "description": "", "output_kind": "Any",
            "step_mode": "per_card_loop", "wait_for_me": true, "inputs": [{"mode": "none", "source": "n_plan"}]},
        {"id": "s_review", "order_index": 3, "title": "Review", "description": "", "output_kind": "Verdict"},
    ]);
    let agents = [
        ("n_plan", "PLAN_STEP", "s_plan"),
        ("n_build", "BUILD_STEP", "s_build"),
        ("n_review", "REVIEW_STEP", "s_review"),
    ];
    let links = [
        ("start", "n_plan", "prompt"),
        ("n_plan", "n_build", "prompt"),
        ("n_build", "n_review", "prompt"),
    ];
    let saved = save_flow(&d, "flw_rounds", steps, &agents, &links).await;
    let sid = match saved {
        Ok(()) => launch(&d, &project, "flw_rounds", 3, json!({})).await,
        Err(err) => Err(err),
    };
    let first = match sid {
        Ok(sid) => round_one(&d, &root, &sid).await.map(|()| sid),
        Err(err) => Err(err),
    };
    d.shutdown().await;
    let sid = first?;
    // Restarted while round 2's gate waits: round 1's Continue does not let round 2 in.
    let d = start(&root).await?;
    let outcome = round_two(&d, &root, &sid).await;
    d.shutdown().await;
    outcome
}

async fn round_one(d: &RunningDaemon, root: &Path, sid: &SessionId) -> TestResult {
    let seen = wait_for(d, root, sid, |s| {
        open_wait(s).is_some() && s.s.cards.len() == 2
    })
    .await?;
    assert!(
        log(root, "BUILD_STEP").is_empty(),
        "Build started before Continue"
    );
    decide(d, sid, open_wait(&seen).ok_or("no gate")?, "approve").await?;
    // K-2 fails, Review rejects: round 2 asks again, every YOLO switch on.
    let seen = wait_for(d, root, sid, |s| {
        s.waits.len() == 2 && open_wait(s).is_some()
    })
    .await?;
    let failed = card_cps(&seen, "Build", "K-2");
    let round_one =
        |cp: &&SessionCheckpoint| cp.state == CardExecutionState::Failed && cp.round == Some(1);
    assert!(
        !failed.is_empty() && failed.iter().all(round_one),
        "{failed:?}"
    );
    assert_eq!(
        card_cps(&seen, "Build", "K-1").len(),
        1,
        "K-1 ran again before round 2's Continue"
    );
    Ok(())
}

async fn round_two(d: &RunningDaemon, root: &Path, sid: &SessionId) -> TestResult {
    // A person's resume, if the restart paused it (a session waiting at a gate is not).
    let _ = send(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/resume"),
        Value::Null,
    )
    .await?;
    let seen = wait_for(d, root, sid, |s| {
        s.waits.len() == 2 && open_wait(s).is_some()
    })
    .await?;
    let round_two = open_wait(&seen).ok_or("no gate")?.clone();
    // Retry turn on K-2's failure of round 1: it waits behind round 2's gate.
    let build = turn_id(&seen.s, "Build")?;
    ok(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/turns/{build}/retry"),
        json!({}),
    )
    .await?;
    let held = |s: &Seen| {
        let turn = s.s.turns.iter().find(|t| t.title == "Build");
        let lines = turn.map(|t| {
            t.activity
                .iter()
                .map(|a| a.text.as_str())
                .collect::<Vec<_>>()
        });
        let lines = lines.unwrap_or_default();
        let retried = lines.iter().rposition(|l| *l == "Retry asked for");
        let on_hold = lines.iter().rposition(|l| l.starts_with("On hold"));
        turn_status(s, "Build") == Some(TurnStatus::WaitingForYou)
            && retried.is_some()
            && on_hold > retried
    };
    let seen = wait_for(d, root, sid, held).await?;
    let retry = card_cps(&seen, "Build", "K-2")
        .into_iter()
        .max_by_key(|cp| cp.attempt);
    let retry = retry.ok_or("no retry")?;
    assert_eq!(
        (retry.attempt.get(), retry.state, retry.run_id.is_none()),
        (2, CardExecutionState::Pending, true)
    );
    assert_eq!(
        open_wait(&seen).map(|g| &g.gate_id),
        Some(&round_two.gate_id)
    );
    assert_eq!(
        card_cps(&seen, "Build", "K-1").len(),
        1,
        "K-1 ran in round 2 before Continue"
    );
    decide(d, sid, &round_two, "stop").await?;
    let seen = wait_for(d, root, sid, |s| s.s.status == SessionStatus::Stopped).await?;
    // Two gates, one a round, each decided by the person.
    let db = store_of(d, root).await?;
    let decided = db.db().list_gate_decisions(sid).await?;
    let waits: Vec<_> = seen.waits.iter().map(|(g, _)| &g.gate_id).collect();
    let on_waits: Vec<_> = decided
        .iter()
        .filter(|r| waits.contains(&&r.gate_id))
        .collect();
    assert_eq!(waits.len(), 2);
    assert!(
        on_waits.len() == 2 && on_waits.iter().all(|r| r.by == Actor::User),
        "{on_waits:?}"
    );
    Ok(())
}

#[tokio::test]
async fn in_a_card_line_the_gate_opens_once_the_first_card_can_enter() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let answers = [
        (
            "LPLAN_STEP",
            r#"echo '[{"code":"K-1","title":"One","brief":"x"}]'"#,
        ),
        ("LREVIEW_STEP", "echo approved"),
        ("LQA_STEP", "echo checked"),
        (
            "LBUILD_STEP",
            "n=0; while [ ! -f D/go ] && [ $n -lt 600 ]; do sleep 0.1; n=$((n+1)); done\necho built",
        ),
    ];
    let (d, project) = boot(&root, &answers).await?;
    let outcome = card_line(&d, &root, &project).await;
    d.shutdown().await;
    outcome
}

async fn card_line(d: &RunningDaemon, root: &Path, project: &Value) -> TestResult {
    let per_card = |id: &str, i: u32, title: &str, wait: bool| {
        json!({"id": id, "order_index": i, "title": title,
        "description": "", "output_kind": "Any", "step_mode": "per_card_loop", "wait_for_me": wait,
        "max_parallel_cards": 4})
    };
    let steps = json!([
        {"id": "s_plan", "order_index": 1, "title": "Plan", "description": "", "output_kind": "Cards"},
        per_card("s_build", 2, "Build", false),
        per_card("s_qa", 3, "QA", true),
        {"id": "s_review", "order_index": 4, "title": "Review", "description": "", "output_kind": "Verdict"},
    ]);
    let agents = [
        ("n_plan", "LPLAN_STEP", "s_plan"),
        ("n_build", "LBUILD_STEP", "s_build"),
        ("n_qa", "LQA_STEP", "s_qa"),
        ("n_review", "LREVIEW_STEP", "s_review"),
    ];
    let links = [
        ("start", "n_plan", "prompt"),
        ("n_plan", "n_build", "prompt"),
        ("n_build", "n_qa", "prompt"),
        ("n_qa", "n_review", "prompt"),
    ];
    save_flow(d, "flw_line", steps, &agents, &links).await?;
    let sid = launch(d, project, "flw_line", 1, json!({})).await?;
    let running = |s: &Seen, code: &str| {
        card_cps(s, "Build", code)
            .iter()
            .any(|cp| cp.state == CardExecutionState::Running)
    };
    wait_for(d, root, &sid, |s| running(s, "K-1")).await?;
    // A card added while Build works joins the line.
    let card = json!({"code": "K-9", "title": "Added", "brief": "Added mid-round", "column": "Backlog",
            "tags": [], "depends_on_codes": []});
    ok(d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
    // While no card has passed Build (K-1's build waits for `go`), QA asks nothing.
    let seen = wait_for(d, root, &sid, |s| running(s, "K-1") && s.s.cards.len() == 2).await?;
    assert!(
        seen.waits.is_empty(),
        "QA asked before a card could enter: {:?}",
        seen.waits
    );
    std::fs::write(root.join("go"), "")?;
    let seen = wait_for(d, root, &sid, |s| open_wait(s).is_some()).await?;
    let passed = |code| {
        card_cps(&seen, "Build", code)
            .iter()
            .any(|cp| cp.state == CardExecutionState::Succeeded)
    };
    assert!(
        passed("K-1") || passed("K-9"),
        "QA asked before a card passed Build"
    );
    assert!(
        log(root, "LQA_STEP").is_empty(),
        "QA started before Continue"
    );
    // One Continue lets every card of the round through QA.
    decide(d, &sid, open_wait(&seen).ok_or("no gate")?, "approve").await?;
    let seen = wait_for(d, root, &sid, |s| s.s.status == SessionStatus::Completed).await?;
    assert_eq!(seen.waits.len(), 1, "{:?}", seen.waits);
    for code in ["K-1", "K-9"] {
        let qa = card_cps(&seen, "QA", code);
        assert!(
            qa.iter()
                .any(|cp| cp.state == CardExecutionState::Succeeded),
            "{code}: {qa:?}"
        );
    }
    Ok(())
}

/// MIXED-03: an after step starts once its round was delivered and is told what the round (a
/// once-at-the-end step: the session) finished, each Done card with the files it changed and
/// the delivery; no other step is told it, and the later asks deliver nothing a second time.
/// A marked step and its checker run although their own runs hold no card step.
#[tokio::test]
async fn an_after_step_is_told_its_delivered_round_and_no_other_step_is() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "init"],
    ] {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&ws)
            .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .output()?;
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    let commit = "export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1\nprintf 'x\\n' > built.txt\n\
        git add -A && git -c user.name=F -c user.email=f@x.invalid commit -q -m build\necho built";
    let answers = [
        ("MWCHECK_STEP", "echo approved"),
        ("MREPORT_STEP", "echo reported"),
        ("MWRAP_STEP", "echo wrapped"),
        (
            "MPLAN_STEP",
            r#"echo '[{"code":"K-1","title":"One","brief":"x"}]'"#,
        ),
        ("MBUILD_STEP", commit),
    ];
    let (d, project) = boot(&root, &answers).await?;
    let outcome = after_steps(&d, &root, &project).await;
    d.shutdown().await;
    outcome
}

async fn after_steps(d: &RunningDaemon, root: &Path, project: &Value) -> TestResult {
    let step = |id: &str, i: u32, title: &str, more: Value| {
        let mut step = json!({"id": id, "order_index": i, "title": title, "description": "",
            "output_kind": "Text"});
        if let (Some(step), Some(more)) = (step.as_object_mut(), more.as_object()) {
            step.extend(more.clone());
        }
        step
    };
    let steps = json!([
        step("s_plan", 1, "Plan", json!({"output_kind": "Cards"})),
        step(
            "s_build",
            2,
            "Build",
            json!({"output_kind": "Any", "step_mode": "per_card_loop"})
        ),
        step("s_report", 3, "Report", json!({"segment": "after"})),
        step(
            "s_wrap",
            4,
            "Wrap",
            json!({"segment": "after", "after_cadence": "session_end", "check_by": "n_wcheck"})
        ),
    ]);
    let agents = [
        ("n_plan", "MPLAN_STEP", "s_plan"),
        ("n_build", "MBUILD_STEP", "s_build"),
        ("n_report", "MREPORT_STEP", "s_report"),
        ("n_wrap", "MWRAP_STEP", "s_wrap"),
        ("n_wcheck", "MWCHECK_STEP", "s_wrap"),
    ];
    let links = [
        ("start", "n_plan", "prompt"),
        ("n_plan", "n_build", "prompt"),
        ("n_build", "n_report", "prompt"),
        ("n_report", "n_wrap", "prompt"),
        ("n_wrap", "n_wcheck", "prompt"),
    ];
    save_flow(d, "flw_after", steps, &agents, &links).await?;
    let more = json!({"delivery_policy": "AfterEachRoundIntegration"});
    let sid = launch(d, project, "flw_after", 1, more).await?;
    let seen = wait_for(d, root, &sid, |s| s.s.status == SessionStatus::Completed).await?;
    let card = seen.s.cards.iter().find(|c| c.code == "K-1");
    assert!(card.is_some_and(|c| c.column == flow_contracts::BoardColumn::Done));
    let (report, wrap) = (log(root, "MREPORT_STEP"), log(root, "MWRAP_STEP"));
    for (text, scope) in [(&report, "in round 1"), (&wrap, "in this session")] {
        for line in [
            format!("## The finished work {scope}"),
            "Card K-1 (round 1): One".to_owned(),
            "  Summary: built".to_owned(),
            "    built.txt".to_owned(),
            "Delivered to main".to_owned(),
        ] {
            assert!(text.contains(&line), "{line:?} missing: {text}");
        }
    }
    // A marked step runs, and its checker checks it, as a flow of its own with no card step.
    for other in ["MPLAN_STEP", "MBUILD_STEP", "MWCHECK_STEP"] {
        let text = log(root, other);
        assert!(
            !text.is_empty() && !text.contains("The finished work"),
            "{text}"
        );
    }
    let store = store_of(d, root).await?;
    let deliveries = store.db().list_session_deliveries(&sid).await?;
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    Ok(())
}
