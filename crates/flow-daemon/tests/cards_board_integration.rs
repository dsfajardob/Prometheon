#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A card's moves over fake CLIs: the driver writes the card and its `CardMoved` together, the
//! log is the card's history, and a move never claims a column the card was not in.

mod support;

use std::{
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
    Actor, AgentProfile, BoardColumn, CardMoveReason, CliProviderDetector, DeliveryId, EventFilter,
    EventPayload, EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, Session, SessionCard, SessionEvent, SessionStatus, session_branch_name,
    session_runtime::OpenGate,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Detects Hermes at the given script.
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
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Git in `dir` with no global or system config.
fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    out.status
        .success()
        .then_some(text)
        .ok_or_else(|| err.into())
}

/// [`session_of`] with card C-1 on the Backlog.
async fn session_with_a_card(
    data: &Path,
    ws: &Path,
    held: bool,
) -> TestResult<(RunningDaemon, Session)> {
    let (d, s) = session_of(data, ws, held).await?;
    add_card(&d, &s, "C-1", &[]).await?;
    Ok((d, s))
}

/// Puts card `code`, waiting for the cards `deps`, on the session's Backlog.
async fn add_card(d: &RunningDaemon, s: &Session, code: &str, deps: &[&str]) -> TestResult {
    let card = json!({"code": code, "title": code, "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": deps, "assigned_agent_name": null});
    let (st, body) = send(
        d,
        Method::POST,
        &format!("/api/sessions/{}/cards", s.id),
        card,
    )
    .await?;
    assert!(st.is_success(), "{body}");
    Ok(())
}

/// A daemon whose Hermes adds a line to `work.txt` on each run (once the file `hold` in the
/// data folder is gone, if the test made one), with one flow (a per-card build step; with
/// `held`, a second per-card step that waits for the user before it starts), and a session of it.
async fn session_of(data: &Path, ws: &Path, held: bool) -> TestResult<(RunningDaemon, Session)> {
    session_with_flow(data, ws, held, None).await
}

/// Shared harness for [`session_of`] (`plan = None`) and planning flows (`plan = Some(select)`
/// puts a Cards `plan` step emitting `C-1` and `C-2` waiting on `C-1` ahead of `build`, with an
/// optional `select_items` gate and `max_rounds = 1`).
async fn session_with_flow(
    data: &Path,
    ws: &Path,
    held: bool,
    plan: Option<bool>,
) -> TestResult<(RunningDaemon, Session)> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(data)?;
    let cli = data.join("hermes");
    let hold = data.join("hold");
    let cards = r#"[{"code":"C-1","title":"C-1","brief":"Original brief"},{"code":"C-2","title":"C-2","brief":"Waiting brief","depends_on_codes":["C-1"]}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*MAKE_CARDS*) printf '%s\\n' '{cards}' ;;\n\
         *) n=0; while [ -f '{}' ] && [ $n -lt 1200 ]; do sleep 0.05; n=$((n+1)); done; \
         echo work >> work.txt ;;\nesac\n",
        hold.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let agents: &[(&str, &str)] = if plan.is_some() {
        &[("agt_cards", "MAKE_CARDS"), ("agt_build", "Go")]
    } else {
        &[("agt_build", "Go")]
    };
    for (id, prompt) in agents {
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
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let (mut turns, mut nodes, mut edges) = if let Some(select_gate) = plan {
        let mut step = json!({"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"});
        if select_gate {
            step["gate"] = json!({"kind": "select_items"});
        }
        (
            vec![
                step,
                json!({"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}),
            ],
            vec![
                json!({"node_id": "n_plan", "label": "n_plan", "agent_id": "agt_cards", "turn_id": "plan", "position": {"x": 1, "y": 0}}),
                json!({"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 2, "y": 0}}),
            ],
            vec![
                link("e_plan", "start", "out", "n_plan"),
                link("e_build", "n_plan", "text", "n_build"),
            ],
        )
    } else {
        (
            vec![
                json!({"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}),
            ],
            vec![
                json!({"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 1, "y": 0}}),
            ],
            vec![link("e_build", "start", "out", "n_build")],
        )
    };
    if held {
        turns.push(json!({"id": "check", "order_index": 2, "title": "check", "description": "", "output_kind": "Any",
            "step_mode": "per_card_loop", "gate": {"kind": "pre_turn_wait_for_me"}}));
        nodes.push(json!({"node_id": "n_check", "label": "n_check", "agent_id": "agt_build", "turn_id": "check", "position": {"x": 2, "y": 0}}));
        edges.push(link("e_check", "n_build", "text", "n_check"));
    }
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_board", "name": "flw_board", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": [], "agents": nodes, "connections": edges,
    });
    let config: FlowConfigFile = serde_json::from_value(flow)?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    assert_eq!(
        send(&d, Method::POST, "/api/flows", graph).await?.0,
        StatusCode::CREATED
    );
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", body).await?;
    let max_rounds = if plan.is_some() { 1 } else { 2 };
    let req = json!({"project_id": project["id"], "flow_id": "flw_board", "title": "t", "brief": "Goal", "yolo_enabled": false, "turns": [], "max_rounds": max_rounds});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    Ok((d, serde_json::from_value(body)?))
}

/// The card moves the session logged, as the session socket replays them: (who, from, to,
/// reason, comment, time).
type Move = (
    Actor,
    BoardColumn,
    BoardColumn,
    Option<CardMoveReason>,
    Option<String>,
    i64,
);

async fn moves(d: &RunningDaemon, ws: &Path, s: &Session) -> TestResult<Vec<Move>> {
    let store = d.state().workspaces.open(ws).await?;
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    Ok(events
        .into_iter()
        .filter_map(|e| match e.payload {
            EventPayload::Session(SessionEvent::CardMoved {
                by,
                from,
                to,
                reason,
                comment,
                ..
            }) => Some((by, from, to, reason, comment, e.ts_utc_ms)),
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        })
        .collect())
}

/// Polls until `done` holds for the session as read.
async fn wait_for(
    d: &RunningDaemon,
    s: &Session,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..300 {
        let (_, body) = send(
            d,
            Method::GET,
            &format!("/api/sessions/{}", s.id),
            Value::Null,
        )
        .await?;
        let read: Session = serde_json::from_value(body)?;
        if done(&read) {
            return Ok(read);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

#[tokio::test]
async fn a_finished_then_requeued_card_has_both_moves_in_its_history() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, s) = session_with_a_card(data.path(), ws.path(), false).await?;
    let done = wait_for(&d, &s, |r| r.status == SessionStatus::Completed).await?;
    let card = done.cards.first().ok_or("no card")?.clone();
    let history = moves(&d, ws.path(), &s).await?;
    // Its unit's start moved it In progress, its end Done.
    let [started, (by, from, to, reason, comment, at)] = history.as_slice() else {
        return Err(format!("two moves expected: {history:?}").into());
    };
    assert_eq!(
        (started.1, started.2, started.3),
        (
            BoardColumn::Backlog,
            BoardColumn::InProgress,
            Some(CardMoveReason::Started)
        )
    );
    assert_eq!(
        (by, *from, *to, *reason, comment),
        (
            &Actor::System,
            BoardColumn::InProgress,
            BoardColumn::Done,
            Some(CardMoveReason::Finished),
            &None
        )
    );
    let entered = card.column_entered_at_utc_ms.ok_or("no entry time")?;
    assert!(
        entered <= *at,
        "the card entered Done as its move was logged"
    );

    // A Done card is not returned to the Backlog, and nothing is written.
    let uri = format!("/api/sessions/{}/cards/{}/return", s.id, card.id);
    let (st, body) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    let refused = "A card in Done cannot be returned to the Backlog.";
    assert_eq!(body["detail"], refused);
    assert_eq!(moves(&d, ws.path(), &s).await?.len(), 2);

    // The delivery of its work was taken back: the person puts the card back on the Backlog.
    let store = d.state().workspaces.open(ws.path()).await?;
    let mut marked = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    let read = marked.updated_at_utc_ms;
    marked
        .cards
        .iter_mut()
        .for_each(|c| c.taken_back_delivery_id = Some(DeliveryId::new("dlv_gone")));
    store.db().update_session(&marked, read).await?;
    let uri = format!("/api/sessions/{}/cards/requeue-taken-back", s.id);
    let (st, body) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let history = moves(&d, ws.path(), &s).await?;
    let second = history.get(2).ok_or("no third move")?;
    assert_eq!(
        (&second.0, second.1, second.2, second.3),
        (
            &Actor::User,
            BoardColumn::Done,
            BoardColumn::Backlog,
            Some(CardMoveReason::Requeued)
        )
    );
    d.shutdown().await;
    Ok(())
}

/// The open gate before the held card's second step, once the card's first step passed, and
/// the card then (In progress: its first step's start moved it there, held off Done).
async fn held_card(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
) -> TestResult<(OpenGate, SessionCard)> {
    let store = d.state().workspaces.open(ws).await?;
    for _ in 0..600 {
        let gates = store.db().list_gates(Some(&s.id)).await?;
        if let Some(gate) = gates.into_iter().find_map(|(g, open)| open.then_some(g)) {
            let read = store.db().get_session(&s.id, None).await?;
            let card = read
                .and_then(|r| r.cards.first().cloned())
                .ok_or("no card")?;
            assert_eq!(
                card.column,
                BoardColumn::InProgress,
                "the card is held off Done"
            );
            return Ok((gate, card));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the wait-for-me gate never opened".into())
}

/// Lets the held card's second step start; the session then completes.
async fn approve_and_complete(d: &RunningDaemon, s: &Session, gate: &OpenGate) -> TestResult {
    let uri = format!("/api/sessions/{}/gates/{}/decide", s.id, gate.gate_id);
    let approve = json!({"expected_version": gate.version, "decision": {"decision": "approve"}});
    let (st, body) = send(d, Method::POST, &uri, approve).await?;
    assert!(st.is_success(), "{body}");
    wait_for(d, s, |r| r.status == SessionStatus::Completed).await?;
    Ok(())
}

/// A column changed in the store while the driver held the card is the `from` of the driver's
/// next move of it, never the column the driver last wrote. (Here the driver's next pass reads
/// the change before it decides; a change that lands between that read and the write is
/// refused by the write's version check and decided again.)
#[tokio::test]
async fn a_column_changed_in_the_store_is_the_from_of_the_drivers_next_move() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, s) = session_with_a_card(data.path(), ws.path(), true).await?;
    let (gate, card) = held_card(&d, ws.path(), &s).await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    support::set_card_column(&store, &s.id, &card.id, BoardColumn::ToTest).await?;
    approve_and_complete(&d, &s, &gate).await?;
    let history = moves(&d, ws.path(), &s).await?;
    let froms: Vec<_> = history.iter().map(|m| (m.1, m.2)).collect();
    // The move after the store's change starts from To test: the held card's second step
    // starts it again (In progress), then it goes Done.
    use BoardColumn::{Backlog, Done, InProgress, ToTest};
    let want = [
        (Backlog, InProgress),
        (ToTest, InProgress),
        (InProgress, Done),
    ];
    assert_eq!(froms, want);
    d.shutdown().await;
    Ok(())
}

/// A PATCH that sets a card Done while its work is under way is refused: the run does not drop
/// the card, which ends merged and Done by its own work, with that one move in its history.
#[tokio::test]
async fn a_card_set_done_on_the_board_while_it_works_is_refused_and_finishes() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        git(ws.path(), args)?;
    }
    let (d, s) = session_with_a_card(data.path(), ws.path(), true).await?;
    let (gate, card) = held_card(&d, ws.path(), &s).await?;
    let uri = format!("/api/sessions/{}/cards/{}", s.id, card.id);
    let (st, body) = send(&d, Method::PATCH, &uri, json!({"column": "Done"})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    let how = "A card moves when its work moves it; you can return it to the Backlog";
    assert_eq!(body["detail"], how);
    approve_and_complete(&d, &s, &gate).await?;
    let history = moves(&d, ws.path(), &s).await?;
    let moved: Vec<_> = history.iter().map(|m| (m.1, m.2, m.3)).collect();
    let (started, finished) = (
        Some(CardMoveReason::Started),
        Some(CardMoveReason::Finished),
    );
    let (backlog, working) = (BoardColumn::Backlog, BoardColumn::InProgress);
    let want = [
        (backlog, working, started),
        (working, BoardColumn::Done, finished),
    ];
    assert_eq!(moved, want);
    let merges = git(
        ws.path(),
        &[
            "log",
            "--first-parent",
            "--format=%s",
            &session_branch_name(&s.id),
        ],
    )?;
    assert!(merges.lines().any(|l| l.contains("C-1")), "{merges}");
    d.shutdown().await;
    Ok(())
}

/// In a flow with no selection gate the card whose work runs is not edited (409), a card that
/// waits for its turn is (200), and a dependency added to it reaches the run that goes on:
/// C-2, moved from waiting for C-1 to waiting for C-3, starts only once C-3 is Done.
#[tokio::test]
async fn a_waiting_card_is_edited_and_waits_for_its_new_dependency_a_working_one_is_not()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, s) = session_of(data.path(), ws.path(), false).await?;
    // C-1's work holds until the edits are made, so the same driver decides what runs next.
    let hold = data.path().join("hold");
    std::fs::write(&hold, "")?;
    // All three cards reach the run at once: C-1 works, C-2 and C-3 wait for it.
    let uri = format!("/api/sessions/{}", s.id);
    assert_eq!(
        send(&d, Method::POST, &format!("{uri}/pause"), json!({}))
            .await?
            .0,
        StatusCode::ACCEPTED
    );
    wait_for(&d, &s, |r| r.status == SessionStatus::Paused).await?;
    add_card(&d, &s, "C-1", &[]).await?;
    add_card(&d, &s, "C-2", &["C-1"]).await?;
    add_card(&d, &s, "C-3", &["C-1"]).await?;
    assert_eq!(
        send(&d, Method::POST, &format!("{uri}/resume"), json!({}))
            .await?
            .0,
        StatusCode::ACCEPTED
    );
    let read = wait_for(&d, &s, |r| r.cards.len() == 3).await?;
    let one = read.cards.iter().find(|c| c.code == "C-1").ok_or("C-1")?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let mut tries = 0;
    while !(store.db().list_checkpoints(&s.id).await?.iter())
        .any(|cp| cp.card_id.as_ref() == Some(&one.id) && cp.run_id.is_some())
    {
        tries += 1;
        assert!(tries < 600, "C-1's work never started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let card = |code: &str| -> TestResult<String> {
        let found = read
            .cards
            .iter()
            .find(|c| c.code == code)
            .ok_or("no card")?;
        Ok(format!("{uri}/cards/{}", found.id))
    };
    let (st, body) = send(&d, Method::PATCH, &card("C-1")?, json!({"title": "x"})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    let working = "The card is in In progress; return it to the Backlog to change it.";
    assert_eq!(body["detail"], working);
    let (st, body) = send(&d, Method::PATCH, &card("C-2")?, json!({"title": "Two"})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let deps = format!("{}/dependencies", card("C-2")?);
    let (st, body) = send(&d, Method::POST, &deps, json!({"prerequisite_code": "C-3"})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = send(&d, Method::DELETE, &format!("{deps}/C-1"), Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    std::fs::remove_file(&hold)?;
    let done = wait_for(&d, &s, |r| r.status == SessionStatus::Completed).await?;
    let id = |code: &str| {
        done.cards
            .iter()
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
    };
    let (two, three) = (id("C-2").ok_or("C-2")?, id("C-3").ok_or("C-3")?);
    // In the log, C-2's first run starts after C-3 moved to Done (not beside C-3's work).
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let log = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let at = |of: &dyn Fn(&SessionEvent) -> bool| {
        log.iter()
            .position(|e| matches!(&e.payload, EventPayload::Session(ev) if of(ev)))
    };
    let checkpoints = store.db().list_checkpoints(&s.id).await?;
    let runs_of_two: Vec<_> = (checkpoints.into_iter())
        .filter(|cp| cp.card_id.as_ref() == Some(&two))
        .filter_map(|cp| cp.run_id)
        .collect();
    let two_starts = at(
        &|e| matches!(e, SessionEvent::StepRunStarted { run_id, .. } if runs_of_two.contains(run_id)),
    );
    let three_done = at(
        &|e| matches!(e, SessionEvent::CardMoved { card_id, to: BoardColumn::Done, .. } if *card_id == three),
    );
    let (two_starts, three_done) = (
        two_starts.ok_or("C-2 never ran")?,
        three_done.ok_or("C-3 not Done")?,
    );
    assert!(three_done < two_starts, "C-2 started after C-3 was Done");
    assert_eq!(
        done.cards
            .iter()
            .find(|c| c.code == "C-2")
            .map(|c| c.title.as_str()),
        Some("Two")
    );
    d.shutdown().await;
    Ok(())
}

/// Dependency edits sent together to one card of a session with a flow all hold: each is
/// applied to the card as its driver reads it, never a list read before another edit landed.
#[tokio::test]
async fn dependency_edits_sent_together_to_one_card_all_hold() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, s) = session_of(data.path(), ws.path(), true).await?;
    let uri = format!("/api/sessions/{}", s.id);
    let (st, _) = send(&d, Method::POST, &format!("{uri}/pause"), json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED);
    wait_for(&d, &s, |r| r.status == SessionStatus::Paused).await?;
    for code in ["C-2", "C-3", "C-4", "C-5"] {
        add_card(&d, &s, code, &[]).await?;
    }
    add_card(&d, &s, "C-1", &["C-2"]).await?;
    let read = wait_for(&d, &s, |r| r.cards.len() == 5).await?;
    let one = read.cards.iter().find(|c| c.code == "C-1").ok_or("C-1")?;
    let deps = format!("{uri}/cards/{}/dependencies", one.id);
    let add = |code: &str| send(&d, Method::POST, &deps, json!({"prerequisite_code": code}));
    let (a, b) = tokio::join!(add("C-3"), add("C-4"));
    assert_eq!((a?.0, b?.0), (StatusCode::OK, StatusCode::OK));
    let removed = format!("{deps}/C-2");
    let (a, b) = tokio::join!(send(&d, Method::DELETE, &removed, Value::Null), add("C-5"));
    assert_eq!((a?.0, b?.0), (StatusCode::OK, StatusCode::OK));
    let (_, body) = send(&d, Method::GET, &uri, Value::Null).await?;
    let read: Session = serde_json::from_value(body)?;
    let one = read.cards.iter().find(|c| c.code == "C-1").ok_or("C-1")?;
    let mut waits = one.depends_on_codes.clone();
    waits.sort();
    assert_eq!(waits, ["C-3", "C-4", "C-5"]);
    d.shutdown().await;
    Ok(())
}

/// A merge refused for a cause the person removes (the session branch checked out elsewhere)
/// leaves the card Blocked; one call tries it again, with no pause and no resume: the card is
/// merged and Done. A card that no merge blocked is refused.
#[tokio::test]
async fn a_blocked_merge_is_tried_again_by_one_call() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        git(ws.path(), args)?;
    }
    let (d, s) = session_with_a_card(data.path(), ws.path(), true).await?;
    let (gate, card) = held_card(&d, ws.path(), &s).await?;
    let retry = format!("/api/sessions/{}/cards/{}/retry-merge", s.id, card.id);
    let (st, body) = send(&d, Method::POST, &retry, json!({})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    let none = "The card is not blocked by a merge; there is no merge to try again.";
    assert_eq!(body["detail"], none);
    // Someone checks the session branch out while the card works.
    let busy = data.path().join("busy").display().to_string();
    let branch = session_branch_name(&s.id);
    git(ws.path(), &["worktree", "add", "-q", &busy, &branch])?;
    let uri = format!("/api/sessions/{}/gates/{}/decide", s.id, gate.gate_id);
    let approve = json!({"expected_version": gate.version, "decision": {"decision": "approve"}});
    assert!(send(&d, Method::POST, &uri, approve).await?.0.is_success());
    let blocked = |r: &Session| r.cards.iter().all(|c| c.column == BoardColumn::Blocked);
    wait_for(&d, &s, blocked).await?;
    // The driver has settled: nothing else tries the merge once its cause is gone.
    for _ in 0..300 {
        if !d.state().session_drivers.driving(&s.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !d.state().session_drivers.driving(&s.id),
        "the driver never settled"
    );
    git(ws.path(), &["worktree", "remove", "--force", &busy])?;
    let (st, body) = send(&d, Method::POST, &retry, json!({})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let after: Session = serde_json::from_value(body)?;
    assert_eq!(
        after.cards.first().map(|c| c.column),
        Some(BoardColumn::Done)
    );
    let history = moves(&d, ws.path(), &s).await?;
    let moved: Vec<_> = history.iter().map(|m| (m.1, m.2, m.3)).collect();
    let (blocked, done) = (BoardColumn::Blocked, BoardColumn::Done);
    let working = BoardColumn::InProgress;
    let want = [
        (BoardColumn::Backlog, working, Some(CardMoveReason::Started)),
        (working, blocked, Some(CardMoveReason::MergeBlocked)),
        (blocked, done, Some(CardMoveReason::Finished)),
    ];
    assert_eq!(moved, want);
    let merges = git(
        ws.path(),
        &["log", "--first-parent", "--format=%s", &branch],
    )?;
    assert!(merges.lines().any(|l| l.contains("C-1")), "{merges}");
    d.shutdown().await;
    Ok(())
}

/// `sync-cards` skips cards outside the Backlog, so a card another agent works on (stored
/// `InProgress`) keeps its brief while a waiting Backlog card is updated.
#[tokio::test]
async fn sync_cards_skips_a_card_that_is_in_progress() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let hold = data.path().join("hold");
    std::fs::write(&hold, "")?;
    let (d, s) = session_with_flow(data.path(), ws.path(), false, Some(false)).await?;
    let running = wait_for(&d, &s, |r| {
        r.cards
            .iter()
            .any(|c| c.code == "C-1" && c.column == BoardColumn::InProgress)
    })
    .await?;
    let plan_turn = running
        .turns
        .iter()
        .find(|t| t.title == "plan")
        .ok_or("no plan turn")?;
    let uri = format!("/api/sessions/{}/turns/{}/sync-cards", s.id, plan_turn.id);
    let sync = json!({
        "author_name": "Planner",
        "cards": [
            {"code": "C-1", "title": "Rewritten C-1", "brief": "Rewritten brief", "tags": [], "depends_on_codes": []},
            {"code": "C-2", "title": "Updated C-2", "brief": "Updated waiting brief", "tags": [], "depends_on_codes": ["C-1"]},
        ],
    });
    let (st, body) = send(&d, Method::POST, &uri, sync).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let after: Session = serde_json::from_value(body)?;
    let one = after.cards.iter().find(|c| c.code == "C-1").ok_or("C-1")?;
    let two = after.cards.iter().find(|c| c.code == "C-2").ok_or("C-2")?;
    assert_eq!(
        (one.column, one.title.as_str(), one.brief.as_str()),
        (BoardColumn::InProgress, "C-1", "Original brief")
    );
    assert_eq!(
        (two.column, two.title.as_str(), two.brief.as_str()),
        (BoardColumn::Backlog, "Updated C-2", "Updated waiting brief")
    );
    std::fs::remove_file(&hold)?;
    wait_for(&d, &s, |r| r.status == SessionStatus::Completed).await?;
    d.shutdown().await;
    Ok(())
}

/// A card chosen by this round's selection gate that has not started refuses edits naming the
/// return; returning it leaves it in Backlog with one `CardMoved` that says so (Backlog to
/// Backlog, returned), makes it editable, and drops it from the round, also after a restart.
#[tokio::test]
async fn a_chosen_card_that_has_not_started_is_returned_out_of_the_round_and_then_edited()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let hold = data.path().join("hold");
    std::fs::write(&hold, "")?;
    let (d, s) = session_with_flow(data.path(), ws.path(), false, Some(true)).await?;
    let waiting = wait_for(&d, &s, |r| {
        r.status == SessionStatus::NeedsYou && r.cards.len() == 2
    })
    .await?;
    let id = |code: &str| {
        waiting
            .cards
            .iter()
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
            .ok_or("no card")
    };
    let (c1, c2) = (id("C-1")?, id("C-2")?);
    let store = d.state().workspaces.open(ws.path()).await?;
    let (gate, _) = store
        .db()
        .list_gates(Some(&s.id))
        .await?
        .into_iter()
        .find(|(_, open)| *open)
        .ok_or("no open select gate")?;
    let pick = json!({"expected_version": gate.version, "card_ids": [&c1, &c2]});
    let (st, body) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/gates/{}/select-cards", s.id, gate.gate_id),
        pick,
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    wait_for(&d, &s, |r| {
        r.cards
            .iter()
            .any(|c| c.id == c1 && c.column == BoardColumn::InProgress)
    })
    .await?;
    let c2_uri = format!("/api/sessions/{}/cards/{c2}", s.id);
    // Chosen for this round and not started: edit is refused naming the return.
    let (st, body) = send(&d, Method::PATCH, &c2_uri, json!({"title": "Renamed"})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["detail"],
        "Return the card to the Backlog first; it is planned for this round."
    );
    // Return takes it out of the round with no column change, logged as a return.
    let ret_uri = format!("{c2_uri}/return");
    let (st, body) = send(&d, Method::POST, &ret_uri, json!({})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let after_return: Session = serde_json::from_value(body)?;
    assert_eq!(
        after_return
            .cards
            .iter()
            .find(|c| c.id == c2)
            .map(|c| c.column),
        Some(BoardColumn::Backlog)
    );
    let c2_moves = |events: Vec<flow_contracts::StoredEvent>| {
        (events.into_iter())
            .filter_map(|e| match e.payload {
                EventPayload::Session(SessionEvent::CardMoved {
                    card_id,
                    from,
                    to,
                    reason,
                    ..
                }) if card_id == c2 => Some((from, to, reason)),
                EventPayload::Session(_) | EventPayload::Run(_) => None,
            })
            .collect::<Vec<_>>()
    };
    let backlog = BoardColumn::Backlog;
    let returned = vec![(backlog, backlog, Some(CardMoveReason::Returned))];
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    assert_eq!(c2_moves(events), returned, "C-2's return is logged");
    // A second return is refused as already in the Backlog.
    let (st, body) = send(&d, Method::POST, &ret_uri, json!({})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["detail"], "The card is already in the Backlog.");
    // After the return, editing C-2 succeeds.
    let (st, body) = send(&d, Method::PATCH, &c2_uri, json!({"title": "Renamed"})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    // A restart keeps the return: C-2 is not chosen again, and the round goes on without it.
    d.shutdown().await;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let hermes = Arc::new(FakeHermes(data.path().join("hermes")));
    let d = start_daemon_with_detector(support::accepted(config), hermes).await?;
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    let read: Session = serde_json::from_value(body)?;
    let c2_read = read.cards.iter().find(|c| c.id == c2).ok_or("C-2")?;
    assert_eq!(c2_read.chosen_for_round, None, "C-2 chosen again");
    std::fs::remove_file(&hold)?;
    let resume = format!("/api/sessions/{}/resume", s.id);
    let (st, body) = send(&d, Method::POST, &resume, json!({})).await?;
    assert!(st.is_success(), "{body}");
    let store = d.state().workspaces.open(ws.path()).await?;
    let ended = wait_for(&d, &s, |r| {
        matches!(
            r.status,
            SessionStatus::Completed | SessionStatus::StoppedAtLimit
        )
    })
    .await?;
    let c1_end = ended.cards.iter().find(|c| c.id == c1).ok_or("C-1")?;
    let c2_end = ended.cards.iter().find(|c| c.id == c2).ok_or("C-2")?;
    assert_eq!(c1_end.column, BoardColumn::Done);
    assert_eq!(
        (c2_end.column, c2_end.title.as_str()),
        (BoardColumn::Backlog, "Renamed")
    );
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    assert_eq!(
        c2_moves(events),
        returned,
        "C-2 never moved during the round"
    );
    let cps = store.db().list_checkpoints(&s.id).await?;
    assert!(
        !cps.iter().any(|cp| cp.card_id.as_ref() == Some(&c2)),
        "C-2 never started in the round: {cps:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// Two card codes that make one branch name ("K 1", "k-1" and "K-1", case ignored) are refused
/// at the second card, 422 `card_branch_taken` naming the first, with nothing stored. A card
/// made without a code skips a code whose branch a typed one has ("c 1" for "C-1").
#[tokio::test]
async fn a_card_code_whose_branch_another_card_has_is_refused() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let hold = data.path().join("hold");
    std::fs::write(&hold, "")?;
    let (d, s) = session_of(data.path(), ws.path(), false).await?;
    add_card(&d, &s, "K-1", &[]).await?;
    let uri = format!("/api/sessions/{}/cards", s.id);
    for code in ["K 1", "k-1"] {
        let card = json!({"code": code, "title": "Twin", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
        let (st, body) = send(&d, Method::POST, &uri, card).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{code}: {body}");
        assert_eq!(body["fields"][0]["code"], "card_branch_taken", "{body}");
        assert!(
            body["detail"]
                .as_str()
                .is_some_and(|d| d.contains("Card K-1")),
            "{body}"
        );
    }
    add_card(&d, &s, "c 1", &[]).await?;
    let card = json!({"title": "Coded by the app", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    let (st, body) = send(&d, Method::POST, &uri, card).await?;
    assert!(st.is_success(), "{body}");
    let coded =
        (body["cards"].as_array().into_iter().flatten()).find(|c| c["title"] == "Coded by the app");
    assert_eq!(coded.map(|c| &c["code"]), Some(&json!("C-2")), "{body}");
    let (_, read) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    assert_eq!(read["cards"].as_array().map(Vec::len), Some(3), "{read}");
    std::fs::remove_file(&hold)?;
    d.shutdown().await;
    Ok(())
}

/// Creating, editing, returning and syncing cards refuse secrets, disallowed control characters
/// and values past the character caps with 422 naming the field, storing and logging nothing.
#[tokio::test]
async fn card_text_routes_refuse_secrets_control_chars_and_oversize_values() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let hold = data.path().join("hold");
    std::fs::write(&hold, "")?;
    let (d, s) = session_with_flow(data.path(), ws.path(), false, Some(false)).await?;
    let running = wait_for(&d, &s, |r| {
        r.cards.len() == 2
            && (r.cards.iter()).any(|c| c.code == "C-1" && c.column == BoardColumn::InProgress)
    })
    .await?;
    let cid = |code: &str| {
        running
            .cards
            .iter()
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
            .ok_or("no card")
    };
    let (c1, c2) = (cid("C-1")?, cid("C-2")?);
    let plan = (running.turns.iter().find(|t| t.title == "plan"))
        .ok_or("no plan turn")?
        .id
        .clone();
    let store = d.state().workspaces.open(ws.path()).await?;
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let (create_u, update_u, return_u, sync_u) = (
        format!("/api/sessions/{}/cards", s.id),
        format!("/api/sessions/{}/cards/{c2}", s.id),
        format!("/api/sessions/{}/cards/{c1}/return", s.id),
        format!("/api/sessions/{}/turns/{plan}/sync-cards", s.id),
    );
    let before_ev = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let before_cards = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("session")?
        .cards;

    let card_body = |field: &str, val: &str| {
        let mut obj = json!({
            "code": "C-2", "title": "Ok", "brief": "", "column": "Backlog",
            "tags": [], "depends_on_codes": [],
        });
        obj[field] = json!(val);
        obj
    };
    let secret = "ghp_123456789012345678901234567890123456";
    let mut cases: Vec<(Method, &str, Value, String, &str)> = Vec::new();
    for field in ["title", "brief", "acceptance_criteria"] {
        let mut c = card_body(field, secret);
        c.as_object_mut().map(|m| m.remove("code"));
        cases.push((Method::POST, &create_u, c, field.into(), "forbidden_secret"));
        cases.push((
            Method::PATCH,
            &update_u,
            json!({ field: secret }),
            field.into(),
            "forbidden_secret",
        ));
        let sync = json!({"author_name": "Planner", "cards": [card_body(field, secret)]});
        cases.push((
            Method::POST,
            &sync_u,
            sync,
            format!("cards.0.{field}"),
            "forbidden_secret",
        ));
    }
    cases.push((
        Method::POST,
        &return_u,
        json!({"comment": format!("token {secret}")}),
        "comment".into(),
        "forbidden_secret",
    ));
    // Text the routes store beside those three fields: a group name and a tag.
    let mut c_group = card_body("group_name", secret);
    c_group.as_object_mut().map(|m| m.remove("code"));
    let sync_group = json!({"author_name": "Planner", "cards": [card_body("group_name", secret)]});
    cases.push((
        Method::POST,
        &create_u,
        c_group,
        "group_name".into(),
        "forbidden_secret",
    ));
    cases.push((
        Method::PATCH,
        &update_u,
        json!({"tags": [secret]}),
        "tags[0]".into(),
        "forbidden_secret",
    ));
    cases.push((
        Method::POST,
        &sync_u,
        sync_group,
        "cards.0.group_name".into(),
        "forbidden_secret",
    ));
    // Disallowed control chars and Unicode character caps across all four routes.
    let mut c_ctrl = card_body("title", "Bad\u{0007}title");
    c_ctrl.as_object_mut().map(|m| m.remove("code"));
    let mut c_len = card_body("title", &"é".repeat(301));
    c_len.as_object_mut().map(|m| m.remove("code"));
    cases.extend([
        (
            Method::POST,
            &*create_u,
            c_ctrl,
            "title".into(),
            "control_characters",
        ),
        (
            Method::PATCH,
            &*update_u,
            json!({"brief": "Esc\u{001b}x"}),
            "brief".into(),
            "control_characters",
        ),
        (
            Method::POST,
            &*return_u,
            json!({"comment": "Nul\u{0000}x"}),
            "comment".into(),
            "control_characters",
        ),
        (
            Method::POST,
            &*sync_u,
            json!({"author_name": "P", "cards": [card_body("brief", "FF\u{000c}x")]}),
            "cards.0.brief".into(),
            "control_characters",
        ),
        (Method::POST, &*create_u, c_len, "title".into(), "too_long"),
        (
            Method::PATCH,
            &*update_u,
            json!({"brief": "a".repeat(32_001)}),
            "brief".into(),
            "too_long",
        ),
        (
            Method::PATCH,
            &*update_u,
            json!({"acceptance_criteria": "a".repeat(32_001)}),
            "acceptance_criteria".into(),
            "too_long",
        ),
        (
            Method::POST,
            &*return_u,
            json!({"comment": "a".repeat(4_001)}),
            "comment".into(),
            "too_long",
        ),
        (
            Method::POST,
            &*sync_u,
            json!({"author_name": "P", "cards": [card_body("title", &"a".repeat(301))]}),
            "cards.0.title".into(),
            "too_long",
        ),
    ]);
    for (method, uri, payload, field, code) in cases {
        let (st, body) = send(&d, method, uri, payload).await?;
        assert_eq!(
            st,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{uri} {field}: {body}"
        );
        let ok = body["fields"]
            .as_array()
            .is_some_and(|fs| fs.iter().any(|f| f["field"] == field && f["code"] == code));
        assert!(ok, "expected ({field}, {code}) in {body}");
    }
    let after_ev = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let after_cards = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("session")?
        .cards;
    // The held card's run keeps logging while the routes are tried: count only the events
    // a card route could add, which carry no run.
    let routes_only =
        |evs: &[flow_contracts::StoredEvent]| evs.iter().filter(|e| e.run_id.is_none()).count();
    assert_eq!(
        routes_only(&after_ev),
        routes_only(&before_ev),
        "refused write logged event"
    );
    assert_eq!(after_cards, before_cards, "refused write mutated cards");

    // Exact caps with line breaks and tabs succeed.
    let ok_edit = json!({
        "title": "é".repeat(300),
        "brief": format!("Line 1\r\n\t{}", "b".repeat(31_991)),
        "acceptance_criteria": "c".repeat(32_000),
    });
    assert_eq!(
        send(&d, Method::PATCH, &update_u, ok_edit).await?.0,
        StatusCode::OK
    );
    let ok_ret = json!({"comment": format!("Reason\n\t{}", "r".repeat(3_992))});
    assert_eq!(
        send(&d, Method::POST, &return_u, ok_ret).await?.0,
        StatusCode::OK
    );

    std::fs::remove_file(&hold)?;
    d.shutdown().await;
    Ok(())
}

/// After a decided selection gate, only chosen Backlog cards whose work has not started carry
/// `chosen_for_round`; a card that starts or is taken out loses it, and the stored session JSON
/// never holds the key.
#[tokio::test]
async fn chosen_for_round_marks_only_unstarted_selected_backlog_cards() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let hold = data.path().join("hold");
    std::fs::write(&hold, "")?;
    let (d, s) = session_with_flow(data.path(), ws.path(), false, Some(true)).await?;
    wait_for(&d, &s, |r| {
        r.status == SessionStatus::NeedsYou && r.cards.len() == 2
    })
    .await?;
    add_card(&d, &s, "C-3", &[]).await?;
    add_card(&d, &s, "C-4", &["C-1"]).await?;

    let ses_uri = format!("/api/sessions/{}", s.id);
    let (st, body) = send(&d, Method::GET, &ses_uri, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let before: Session = serde_json::from_value(body)?;
    assert!(before.cards.iter().all(|c| c.chosen_for_round.is_none()));
    let cid = |code: &str| {
        before
            .cards
            .iter()
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
            .ok_or("no card")
    };
    let (c1, c2, c3, c4) = (cid("C-1")?, cid("C-2")?, cid("C-3")?, cid("C-4")?);

    let store = d.state().workspaces.open(ws.path()).await?;
    let (gate, _) = (store.db().list_gates(Some(&s.id)).await?)
        .into_iter()
        .find(|(_, open)| *open)
        .ok_or("no open select gate")?;
    let pick = json!({"expected_version": gate.version, "card_ids": [&c1, &c2, &c4]});
    let (st, body) = send(
        &d,
        Method::POST,
        &format!("{ses_uri}/gates/{}/select-cards", gate.gate_id),
        pick,
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");

    let running = wait_for(&d, &s, |r| {
        r.cards
            .iter()
            .any(|c| c.id == c1 && c.column == BoardColumn::InProgress)
    })
    .await?;
    let mark = |ses: &Session, id: &flow_contracts::CardId| {
        ses.cards
            .iter()
            .find(|c| c.id == *id)
            .and_then(|c| c.chosen_for_round)
    };
    assert_eq!(
        (
            mark(&running, &c1),
            mark(&running, &c2),
            mark(&running, &c3),
            mark(&running, &c4)
        ),
        (None, Some(true), None, Some(true))
    );

    // Taking C-2 out of the round clears its mark immediately and on fresh GET.
    let (st, body) = send(
        &d,
        Method::POST,
        &format!("{ses_uri}/cards/{c2}/return"),
        json!({}),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let after_ret: Session = serde_json::from_value(body)?;
    assert_eq!(
        (mark(&after_ret, &c2), mark(&after_ret, &c4)),
        (None, Some(true))
    );
    let (st, body) = send(&d, Method::GET, &ses_uri, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let after_get: Session = serde_json::from_value(body)?;
    assert_eq!(
        (mark(&after_get, &c2), mark(&after_get, &c4)),
        (None, Some(true))
    );

    let raw: String = sqlx::query_scalar("SELECT session_json FROM sessions WHERE id = ?1")
        .bind(s.id.as_str())
        .fetch_one(store.db().pool())
        .await?;
    assert!(!raw.contains("chosen_for_round"), "{raw}");

    std::fs::remove_file(&hold)?;
    let ended = wait_for(&d, &s, |r| {
        matches!(
            r.status,
            SessionStatus::Completed | SessionStatus::StoppedAtLimit
        )
    })
    .await?;
    assert!(ended.cards.iter().all(|c| c.chosen_for_round.is_none()));
    d.shutdown().await;
    Ok(())
}
