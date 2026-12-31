#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! YOLO over a fake CLI: the preflight offers the flow's switches, switching YOLO on at an
//! open card review decides it as the system when QA passed, a card that failed QA holds the
//! session `BlockedNeedsYou` (its sibling unflagged and Done) until the user decides or YOLO
//! is turned off, a decision YOLO loses to the user's is taken over, a gate whose turn was
//! deleted is left while the other runs go on, an active plan limit hold keeps YOLO from
//! starting model work until it clears, and a paused session's review gate waits for the
//! resume before YOLO decides it.

mod support;

use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    Actor, AgentProfile, BoardColumn, CliProviderDetector, EventFilter, EventPayload, EventStore,
    FlowConfigFile, FlowEngineBackend, GateDecision, HarnessDetection, HarnessId, LoginState,
    Session, SessionEvent, SessionStatus, TurnStatus,
};
use flow_daemon::{
    DaemonConfig, DaemonError, RunningDaemon, WorkspaceDb, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first,
    gates_routes::{Taken, decide_in_store, decide_or_take_winner},
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        // Codex too (the same script), for a session that moves its nodes there.
        ["Hermes", "Codex"]
            .map(|id| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.0.clone()),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .to_vec()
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
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

async fn session(d: &RunningDaemon, s: &Session) -> TestResult<Session> {
    let uri = format!("/api/sessions/{}", s.id);
    Ok(serde_json::from_value(
        send(d, Method::GET, &uri, Value::Null).await?,
    )?)
}

/// Marks each card's QA result straight in the store, as the QA step would. The build step
/// starts to wait when its first card gate opens, and the driver writes once more for every
/// other card's gate: a write on a version that is gone is taken again on a fresh read. Any
/// other error stops the test.
async fn mark_qa(
    d: &RunningDaemon,
    db: &WorkspaceDb,
    s: &Session,
    passed: impl Fn(&str) -> bool,
) -> TestResult {
    for _ in 0..100 {
        let mut qa = session(d, s).await?;
        let read = qa.updated_at_utc_ms;
        for card in &mut qa.cards {
            card.qa_passed = Some(passed(&card.code));
        }
        match db.update_session(&qa, read).await {
            Ok(_) => return Ok(()),
            Err(DaemonError::Conflict { .. }) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(other) => return Err(other.into()),
        }
    }
    Err("the session never settled for the QA marks".into())
}

async fn wait_for(
    d: &RunningDaemon,
    s: &Session,
    ok: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let mut last = None;
    for _ in 0..300 {
        let now = session(d, s).await?;
        if ok(&now) {
            return Ok(now);
        }
        last = Some(now);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let seen = last.map(|s| {
        let turns: Vec<_> = (s.turns.iter())
            .map(|t| (t.title.clone(), t.status))
            .collect();
        format!(
            "{:?} blocked_by {:?} turns {turns:?}",
            s.status, s.blocked_by
        )
    });
    Err(format!("the session never got there: {seen:?}").into())
}

/// A daemon whose fake Hermes plans two cards and builds each, with a flow (YOLO switch
/// `approve_card` by default) of a plan step and a per-card build whose cards are reviewed.
async fn boot(dirs: &(TempDir, TempDir, TempDir)) -> TestResult<(RunningDaemon, Value)> {
    boot_with(dirs, false).await
}

/// [`boot`]; with `waiting_check`, the first build takes 3 s and the second 8 s, the build is
/// not reviewed and a per-card "check" step after it waits for the user before it starts.
async fn boot_with(
    dirs: &(TempDir, TempDir, TempDir),
    waiting_check: bool,
) -> TestResult<(RunningDaemon, Value)> {
    let cli = dirs.2.path().join("hermes");
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
    let first = dirs.2.path().join("first");
    let work = if waiting_check {
        format!(
            "mkdir '{}' 2>/dev/null && sleep 3 || sleep 8; ",
            first.display()
        )
    } else {
        String::new()
    };
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{cards}' ;; *) {work}echo done ;; esac\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    for (id, prompt) in [("agt_ok", "Go"), ("agt_cards", "MAKE_CARDS")] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(
            &d.state().db,
            dirs.0.path(),
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let mut flow = json!({
        "schema_version": 1, "flow_id": "flw_yolo", "name": "yolo", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [
            {"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any",
                "step_mode": "per_card_loop", "gate": {"kind": "approve_card"}}],
        "agents": [
            {"node_id": "n_plan", "label": "n_plan", "agent_id": "agt_cards", "turn_id": "plan", "position": {"x": 1, "y": 0}},
            {"node_id": "n_build", "label": "n_build", "agent_id": "agt_ok", "turn_id": "build", "position": {"x": 2, "y": 0}}],
        "connections": [link("e1", "start", "out", "n_plan"), link("e2", "n_plan", "text", "n_build")],
        "inputs": [], "loops": [],
    });
    if waiting_check {
        flow["turns"][1]["gate"] = Value::Null;
        let check = json!({"id": "check", "order_index": 3, "title": "check", "description": "",
            "output_kind": "Any", "step_mode": "per_card_loop", "gate": {"kind": "pre_turn_wait_for_me"}});
        let node = json!({"node_id": "n_check", "label": "n_check", "agent_id": "agt_ok", "turn_id": "check", "position": {"x": 3, "y": 0}});
        (flow["turns"].as_array_mut().ok_or("turns")?).push(check);
        (flow["agents"].as_array_mut().ok_or("agents")?).push(node);
        let edge = link("e3", "n_build", "text", "n_check");
        (flow["connections"].as_array_mut().ok_or("connections")?).push(edge);
    }
    let flow: FlowConfigFile = serde_json::from_value(flow)?;
    let mut graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    graph["ui_meta"]["default_yolo"] = json!({"auto_resolve_gates": ["approve_card"]});
    send(&d, Method::POST, "/api/flows", graph).await?;
    let body = json!({"name": "P", "description": "", "root_path": dirs.1.path()});
    let project = send(&d, Method::POST, "/api/projects", body).await?;
    Ok((d, project["id"].clone()))
}

#[tokio::test]
async fn live_yolo_approves_passed_cards_and_blocks_on_failed_qa_until_the_user_decides()
-> TestResult {
    // (K-2 passed QA, status YOLO reaches, cards auto-approved)
    for (k2_passed, want, approved) in [
        (true, SessionStatus::Completed, true),
        (false, SessionStatus::BlockedNeedsYou, false),
    ] {
        let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        let (d, project) = boot(&dirs).await?;
        let req = json!({"project_id": project, "flow_id": "flw_yolo", "title": "y", "brief": "Goal",
            "yolo_enabled": false, "turns": [], "max_rounds": 1});
        let pre = send(&d, Method::POST, "/api/sessions/preflight", req.clone()).await?;
        assert_eq!(
            pre["defaults"]["yolo"],
            json!({"auto_resolve_gates": ["approve_card"]})
        );
        let s: Session =
            serde_json::from_value(send(&d, Method::POST, "/api/sessions", req).await?)?;
        // YOLO off: the card review waits for the user.
        let waiting = |s: &Session| {
            s.turns
                .iter()
                .any(|t| t.title == "build" && t.status == TurnStatus::WaitingForYou)
        };
        let s = wait_for(&d, &s, waiting).await?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
            return Err("workspace not open".into());
        };
        let db = store.db();
        mark_qa(&d, db, &s, |code| code == "K-1" || k2_passed).await?;
        let on = json!({"yolo": {"auto_resolve_gates": ["approve_card"]}});
        assert_eq!(
            send(
                &d,
                Method::PATCH,
                &format!("/api/sessions/{}/yolo", s.id),
                on
            )
            .await?["yolo_enabled"],
            json!(true)
        );
        // The session keeps the switches in force: a later GET returns them.
        let uri = format!("/api/sessions/{}", s.id);
        let read = send(&d, Method::GET, &uri, Value::Null).await?;
        let kept = json!({"auto_resolve_gates": ["approve_card"], "auto_answer_questions": false});
        assert_eq!(read["yolo"], kept);
        let got = wait_for(&d, &s, |s| s.status == want).await?;
        let flags = |code: &str| {
            got.cards
                .iter()
                .find(|c| c.code == code)
                .map(|c| (c.auto_approved, c.qa_not_passed_flag))
        };
        // K-1 passed QA: its own gate is approved whatever K-2's QA said.
        assert_eq!(flags("K-1"), Some((Some(true), None)));
        assert_eq!(
            flags("K-2"),
            Some((approved.then_some(true), (!approved).then_some(true)))
        );
        let k2 = got
            .cards
            .iter()
            .find(|c| c.code == "K-2")
            .map(|c| vec![c.id.clone()]);
        assert_eq!(got.blocked_by, k2.filter(|_| !approved));
        let filter = EventFilter {
            session_id: Some(s.id.clone()),
            run_id: None,
        };
        let log = db.event_store().replay(&filter, 0, u32::MAX).await?;
        assert!(log.iter().any(|e| matches!(
            &e.payload,
            EventPayload::Session(SessionEvent::SettingsChanged {
                by: Actor::User,
                ..
            })
        )));
        // One gate per card: YOLO approved each card that passed QA, K-2's gate stays open
        // when it did not.
        let decided = db.list_gate_decisions(&s.id).await?;
        assert_eq!(
            decided.iter().map(|r| r.by.clone()).collect::<Vec<_>>(),
            vec![Actor::System; if approved { 2 } else { 1 }]
        );
        let card_gates = db.list_gates(Some(&s.id)).await?;
        assert!(card_gates.iter().all(|(g, _)| g.card_id.is_some()));
        assert_eq!(card_gates.len(), 2);
        if !approved {
            // The sibling went on to Done while K-2 held the session.
            let column = |s: &Session, code: &str| {
                (s.cards.iter().find(|c| c.code == code)).map(|c| c.column)
            };
            assert_eq!(column(&got, "K-1"), Some(BoardColumn::Done));
            // Every switch off turns YOLO off: the session is no longer blocked.
            let uri = format!("/api/sessions/{}/yolo", s.id);
            let off = json!({"yolo": {"auto_resolve_gates": [], "auto_answer_questions": false}});
            let patched = send(&d, Method::PATCH, &uri, off).await?;
            assert_eq!(patched["yolo_enabled"], json!(false));
            assert!(patched.get("yolo").is_none());
            let free = wait_for(&d, &s, |s| s.blocked_by.is_none()).await?;
            // The user decides first: YOLO's decision loses the race and takes the user's.
            let gate = db
                .list_gates(Some(&s.id))
                .await?
                .into_iter()
                .find(|(_, open)| *open)
                .ok_or("no open gate")?
                .0;
            let one = std::num::NonZeroU32::MIN;
            let (id, approve) = (gate.gate_id.clone(), GateDecision::Approve);
            decide_in_store(db, &free, id.clone(), one, approve.clone())
                .await
                .map_err(|_| "the user's decision was refused")?;
            let taken = decide_or_take_winner(db, &free, id, one, approve, Actor::System).await?;
            let Taken::TookWinner(won) = taken else {
                return Err(format!("YOLO did not take the user's decision: {taken:?}").into());
            };
            assert_eq!(won.by, Actor::User);
            // The old PATCH that turns YOLO on, every logged switch off, takes the flow's
            // default switches and wakes the driver, which goes on to the end.
            let uri = format!("/api/sessions/{}", s.id);
            let on = send(&d, Method::PATCH, &uri, json!({"yolo_enabled": true})).await?;
            assert_eq!((&on["yolo_enabled"], &on["yolo"]), (&json!(true), &kept));
            let done = wait_for(&d, &s, |s| s.status == SessionStatus::Completed).await?;
            assert_eq!(done.blocked_by, None);
        }
        d.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn a_launch_with_yolo_on_and_no_switches_takes_the_flows_defaults() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(&dirs).await?;
    let req = json!({"project_id": project, "flow_id": "flw_yolo", "title": "y", "brief": "Goal",
        "yolo_enabled": true, "turns": [], "max_rounds": 1});
    let s = send(&d, Method::POST, "/api/sessions", req).await?;
    // The graph's default, as the preflight shows it: on exactly while a switch is.
    let want = json!({"auto_resolve_gates": ["approve_card"], "auto_answer_questions": false});
    assert_eq!((&s["yolo_enabled"], &s["yolo"]), (&json!(true), &want));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_active_plan_limit_keeps_yolo_from_starting_model_work_until_it_clears() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(&dirs).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let now = flow_contracts::now_utc_ms();
    sqlx::query(
        "INSERT INTO limit_events (id, harness_id, why, next_try_at_utc_ms, tries, active,
            created_at_utc_ms, updated_at_utc_ms) VALUES ('lim_t', 'Hermes', 'quota', ?1, 0, 1, ?2, ?2)",
    )
    .bind(now + 3_600_000)
    .bind(now)
    .execute(store.db().pool())
    .await?;
    let req = json!({"project_id": project, "flow_id": "flw_yolo", "title": "y", "brief": "Goal",
        "yolo_enabled": true, "yolo": {"auto_resolve_gates": ["approve_card"]}, "turns": [], "max_rounds": 1});
    let s: Session = serde_json::from_value(send(&d, Method::POST, "/api/sessions", req).await?)?;
    // The driver's first pass is over when the launch answers: nothing started.
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let log = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    let started = |e: &flow_contracts::StoredEvent| {
        matches!(
            &e.payload,
            EventPayload::Session(SessionEvent::TurnStarted { .. })
        )
    };
    assert!(!log.iter().any(started));
    assert!(
        session(&d, &s)
            .await?
            .turns
            .iter()
            .all(|t| t.status == TurnStatus::Pending)
    );
    // The hold clears: the parked session goes on with its plan.
    sqlx::query("UPDATE limit_events SET active = 0")
        .execute(store.db().pool())
        .await?;
    send(&d, Method::POST, "/api/limits/Hermes/try-now", Value::Null).await?;
    let plan_done =
        |s: &Session| (s.turns.iter()).any(|t| t.title == "plan" && t.status == TurnStatus::Done);
    wait_for(&d, &s, plan_done).await?;
    d.shutdown().await;
    Ok(())
}

/// ENGINE2 review, major 3: a plan limit holds a session by the CLI its nodes run on after the
/// session's change, not by their agents' own. A hold on Hermes leaves a session that moved its
/// nodes to Codex going; a hold on Codex holds it.
#[tokio::test]
async fn a_plan_limit_holds_by_the_cli_a_sessions_change_gives_its_nodes() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(&dirs).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let hold = async |cli: &str| -> TestResult {
        let now = flow_contracts::now_utc_ms();
        sqlx::query("UPDATE limit_events SET active = 0")
            .execute(store.db().pool())
            .await?;
        sqlx::query(
            "INSERT INTO limit_events (id, harness_id, why, next_try_at_utc_ms, tries, active,
                created_at_utc_ms, updated_at_utc_ms) VALUES (?1, ?2, 'quota', ?3, 0, 1, ?4, ?4)",
        )
        .bind(format!("lim_{cli}"))
        .bind(cli)
        .bind(now + 3_600_000)
        .bind(now)
        .execute(store.db().pool())
        .await?;
        Ok(())
    };
    let to_codex = json!({"provider": "Codex"});
    let req = json!({"project_id": project, "flow_id": "flw_yolo", "title": "y", "brief": "Goal",
        "yolo_enabled": true, "yolo": {"auto_resolve_gates": ["approve_card"]}, "turns": [], "max_rounds": 1,
        "node_overrides": [{"node_id": "n_plan", "changes": to_codex}, {"node_id": "n_build", "changes": to_codex}]});
    let started = async |s: &Session, within: Duration| -> TestResult<bool> {
        let filter = EventFilter {
            session_id: Some(s.id.clone()),
            run_id: None,
        };
        let until = std::time::Instant::now() + within;
        loop {
            let log = (store.db().event_store())
                .replay(&filter, 0, u32::MAX)
                .await?;
            let turn_started = log.iter().any(|e| {
                matches!(
                    &e.payload,
                    EventPayload::Session(SessionEvent::TurnStarted { .. })
                )
            });
            if turn_started || std::time::Instant::now() > until {
                return Ok(turn_started);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    // Held on the agents' own CLI: the session runs on Codex, so it goes on.
    hold("Hermes").await?;
    let s: Session =
        serde_json::from_value(send(&d, Method::POST, "/api/sessions", req.clone()).await?)?;
    assert!(
        started(&s, Duration::from_secs(10)).await?,
        "a hold on Hermes held a session moved to Codex"
    );
    // Held on the CLI the session moved to: nothing starts (the first pass is over when the
    // launch answers).
    hold("Codex").await?;
    let s: Session = serde_json::from_value(send(&d, Method::POST, "/api/sessions", req).await?)?;
    assert!(
        !started(&s, Duration::from_millis(500)).await?,
        "a hold on Codex left a session moved to Codex going"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn yolo_leaves_a_gate_whose_turn_was_deleted_and_the_other_runs_go_on() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot_with(&dirs, true).await?;
    let req = json!({"project_id": project, "flow_id": "flw_yolo", "title": "y", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let s: Session = serde_json::from_value(send(&d, Method::POST, "/api/sessions", req).await?)?;
    // "check" waits for the user while both builds run.
    let check_waits = |s: &Session| {
        (s.turns.iter()).any(|t| t.title == "check" && t.status == TurnStatus::WaitingForYou)
    };
    let s = wait_for(&d, &s, check_waits).await?;
    let check = (s.turns.iter()).find(|t| t.title == "check");
    let uri = format!(
        "/api/sessions/{}/turns/{}",
        s.id,
        check.ok_or("no check")?.id
    );
    // The driver may write the session meanwhile (a 409): try again.
    let mut deleted = Err("the turn was never deleted".into());
    for _ in 0..10 {
        deleted = send(&d, Method::DELETE, &uri, Value::Null).await;
        if deleted.is_ok() {
            break;
        }
    }
    deleted?;
    // YOLO on with the switch of that gate while the builds still run: the first build ends,
    // YOLO finds the gate gone and leaves it; the second build goes on to the end.
    let on = json!({"yolo": {"auto_resolve_gates": ["pre_turn_wait_for_me"]}});
    send(
        &d,
        Method::PATCH,
        &format!("/api/sessions/{}/yolo", s.id),
        on,
    )
    .await?;
    let done = wait_for(&d, &s, |s| s.status == SessionStatus::Completed).await?;
    assert!((done.turns.iter()).all(|t| t.status == TurnStatus::Done));
    assert!((done.cards.iter()).all(|c| c.column == BoardColumn::Done));
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    assert!(store.db().list_gate_decisions(&s.id).await?.is_empty());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn yolo_leaves_a_review_gate_open_while_the_session_is_paused_and_decides_it_on_resume()
-> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(&dirs).await?;
    let req = json!({"project_id": project, "flow_id": "flw_yolo", "title": "y", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let s: Session = serde_json::from_value(send(&d, Method::POST, "/api/sessions", req).await?)?;
    let waiting = |s: &Session| {
        (s.turns.iter()).any(|t| t.title == "build" && t.status == TurnStatus::WaitingForYou)
    };
    let s = wait_for(&d, &s, waiting).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let db = store.db();
    // Every card passed QA: YOLO would approve each review at once.
    mark_qa(&d, db, &s, |_| true).await?;
    send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/pause", s.id),
        Value::Null,
    )
    .await?;
    wait_for(&d, &s, |s| s.status == SessionStatus::Paused).await?;
    // YOLO switched on while paused wakes the driver, which decides nothing.
    let on = json!({"yolo": {"auto_resolve_gates": ["approve_card"]}});
    send(
        &d,
        Method::PATCH,
        &format!("/api/sessions/{}/yolo", s.id),
        on,
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(db.list_gate_decisions(&s.id).await?.is_empty());
    let open = db.list_gates(Some(&s.id)).await?;
    assert!(
        open.iter().any(|(_, open)| *open),
        "the review gate closed while paused"
    );
    assert_eq!(session(&d, &s).await?.status, SessionStatus::Paused);
    // Resumed: YOLO decides the waiting reviews as the system and the session completes.
    send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/resume", s.id),
        Value::Null,
    )
    .await?;
    let done = wait_for(&d, &s, |s| s.status == SessionStatus::Completed).await?;
    assert!((done.cards.iter()).all(|c| c.auto_approved == Some(true)));
    let decided = db.list_gate_decisions(&s.id).await?;
    assert!(!decided.is_empty() && decided.iter().all(|r| r.by == Actor::System));
    d.shutdown().await;
    Ok(())
}
