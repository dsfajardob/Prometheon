#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Human gates over fake CLIs: a decision is taken once against the gate's version (409 on a
//! repeat, a stale version or the wrong kind), select-cards runs only the chosen cards up to
//! the round limit, Stop here ends the session Stopped, a send back reruns the turn once (also
//! across a restart) and a gate whose turn is deleted closes.

use std::{num::NonZeroU32, os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CardExecutionState, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    GateDecision, GateId, HarnessDetection, HarnessId, LoginState, Session, SessionCheckpoint,
    SessionId, SessionStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, gates_routes::decide_in_store,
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

/// Starts a daemon on the data folder of `dirs` with the fake Hermes of `dirs`.
async fn boot(dirs: &(TempDir, TempDir, TempDir)) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let cli = dirs.2.path().join("hermes");
    Ok(start_daemon_with_detector(config, Arc::new(FakeHermes(cli))).await?)
}

/// Boots a daemon whose Hermes prints two cards, a rejecting verdict or `done`, with a flow of
/// `steps` (`[id, agent, extra step fields]`), and launches it.
async fn launch(
    dirs: &(TempDir, TempDir, TempDir),
    steps: &[(&str, &str, Value)],
    max_rounds: u32,
) -> TestResult<(RunningDaemon, Session)> {
    let cli = dirs.2.path().join("hermes");
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{cards}' ;; *QA_VERDICT*) echo rejected ;; *) echo done ;; esac\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let (data, ws) = (dirs.0.path(), dirs.1.path());
    let d = boot(dirs).await?;
    for (id, prompt) in [
        ("agt_ok", "Go"),
        ("agt_cards", "MAKE_CARDS"),
        ("agt_qa", "QA_VERDICT"),
    ] {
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
    let (mut turns, mut agents, mut links) = (Vec::new(), Vec::new(), Vec::new());
    let mut from = ("start".to_owned(), "out");
    for (i, (step, agent, extra)) in steps.iter().enumerate() {
        let mut turn = json!({"id": step, "order_index": i + 1, "title": step, "description": "", "output_kind": "Any"});
        for (k, v) in extra.as_object().into_iter().flatten() {
            turn[k] = v.clone();
        }
        turns.push(turn);
        let node = format!("n_{step}");
        agents.push(json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": step, "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e_{step}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_gates", "name": "gates", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": [], "agents": agents, "connections": links,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    assert_eq!(
        send(&d, Method::POST, "/api/flows", graph).await?.0,
        StatusCode::CREATED
    );
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", body).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_gates", "title": "g", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": max_rounds});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    Ok((d, serde_json::from_value(body)?))
}

/// Waits for a "Needs you" item of the session that carries an open gate other than `not`.
async fn wait_gate(d: &RunningDaemon, sid: &SessionId, not: Option<&Value>) -> TestResult<Value> {
    for _ in 0..300 {
        let (_, items) = send(d, Method::GET, "/api/attention", Value::Null).await?;
        let gate = items.as_array().into_iter().flatten().find(|i| {
            i["session_id"] == json!(sid)
                && i["gate"].is_object()
                && Some(&i["gate"]["gate_id"]) != not
        });
        if let Some(item) = gate {
            assert_eq!(item["kind"], json!("HumanReviewGate"));
            return Ok(item["gate"].clone());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("no gate opened".into())
}

async fn wait_status(
    d: &RunningDaemon,
    sid: &SessionId,
    want: SessionStatus,
) -> TestResult<Session> {
    for _ in 0..300 {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let session: Session = serde_json::from_value(body)?;
        if session.status == want {
            return Ok(session);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session never reached {want:?}").into())
}

async fn checkpoints(
    d: &RunningDaemon,
    ws: &Path,
    sid: &SessionId,
) -> TestResult<Vec<SessionCheckpoint>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    Ok(store.db().list_checkpoints(sid).await?)
}

async fn post_gate(
    d: &RunningDaemon,
    sid: &SessionId,
    gate: &Value,
    action: &str,
    body: Value,
) -> TestResult<StatusCode> {
    Ok(post_gate_body(d, sid, gate, action, body).await?.0)
}

async fn post_gate_body(
    d: &RunningDaemon,
    sid: &SessionId,
    gate: &Value,
    action: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let gate_id = gate["gate_id"].as_str().unwrap_or_default();
    let uri = format!("/api/sessions/{sid}/gates/{gate_id}/{action}");
    send(d, Method::POST, &uri, body).await
}

/// The attempts of the first turn, with the round each ran in, in the order they started.
async fn attempts(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
) -> TestResult<Vec<(u32, Option<u32>, CardExecutionState)>> {
    let cps = checkpoints(d, ws, &s.id).await?;
    let turn = &s.turns.first().ok_or("no turn")?.id;
    let ran = cps.iter().filter(|c| &c.turn_id == turn);
    Ok(ran.map(|c| (c.attempt.get(), c.round, c.state)).collect())
}

#[tokio::test]
async fn select_cards_runs_only_the_chosen_card_until_the_round_limit() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let steps = [
        (
            "plan",
            "agt_cards",
            json!({"output_kind": "Cards", "gate": {"kind": "select_items"}}),
        ),
        ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
        ("qa", "agt_qa", json!({"output_kind": "Verdict"})),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let gate = wait_gate(&d, &s.id, None).await?;
    assert_eq!(
        (gate["version"].clone(), gate["kind"].clone()),
        (json!(1), json!("select_items"))
    );
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    let read: Session = serde_json::from_value(body)?;
    let k1 = read
        .cards
        .iter()
        .find(|c| c.code == "K-1")
        .ok_or("no K-1")?
        .id
        .clone();
    let none = json!({"expected_version": 1, "card_ids": []});
    assert_eq!(
        post_gate(&d, &s.id, &gate, "select-cards", none).await?,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let pick = json!({"expected_version": 1, "card_ids": [k1]});
    assert_eq!(
        post_gate(&d, &s.id, &gate, "select-cards", pick.clone()).await?,
        StatusCode::ACCEPTED
    );
    // The same selection again, and one against the closed gate's new version, are refused.
    assert_eq!(
        post_gate(&d, &s.id, &gate, "select-cards", pick).await?,
        StatusCode::CONFLICT
    );
    let stale = json!({"expected_version": 2, "decision": {"decision": "approve"}});
    assert_eq!(
        post_gate(&d, &s.id, &gate, "decide", stale).await?,
        StatusCode::CONFLICT
    );
    let ended = wait_status(&d, &s.id, SessionStatus::StoppedAtLimit).await?;
    let cps = checkpoints(&d, dirs.1.path(), &s.id).await?;
    let built: Vec<_> = cps
        .iter()
        .filter(|c| c.turn_id == ended.turns[1].id)
        .collect();
    assert!(
        !built.is_empty() && built.iter().all(|c| c.card_id.as_ref() == Some(&k1)),
        "{built:?}"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_approval_is_taken_once_and_stop_here_ends_the_session() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let steps = [
        (
            "build",
            "agt_ok",
            json!({"gate": {"kind": "pre_turn_wait_for_me", "prompt": "Start the build?"}}),
        ),
        (
            "ship",
            "agt_ok",
            json!({"gate": {"kind": "approve_output"}}),
        ),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let first = wait_gate(&d, &s.id, None).await?;
    assert_eq!(first["prompt"], json!("Start the build?"));
    let wrong = json!({"expected_version": 1, "card_ids": []});
    assert_eq!(
        post_gate(&d, &s.id, &first, "select-cards", wrong).await?,
        StatusCode::CONFLICT
    );
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve.clone()).await?,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve).await?,
        StatusCode::CONFLICT
    );
    let second = wait_gate(&d, &s.id, Some(&first["gate_id"])).await?;
    let stop = json!({"expected_version": 1, "decision": {"decision": "stop"}});
    assert_eq!(
        post_gate(&d, &s.id, &second, "decide", stop).await?,
        StatusCode::ACCEPTED
    );
    let ended = wait_status(&d, &s.id, SessionStatus::Stopped).await?;
    let cps = checkpoints(&d, dirs.1.path(), &s.id).await?;
    let ran = |i: usize| {
        cps.iter()
            .filter(|c| c.turn_id == ended.turns[i].id)
            .count()
    };
    assert_eq!([ran(0), ran(1)], [1, 1]);
    let (_, items) = send(&d, Method::GET, "/api/attention", Value::Null).await?;
    assert!(
        !items
            .as_array()
            .into_iter()
            .flatten()
            .any(|i| i["session_id"] == json!(s.id)),
        "{items}"
    );
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    assert_eq!(store.db().list_gate_decisions(&s.id).await?.len(), 2);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_sent_back_output_reruns_its_turn_once_even_across_a_restart() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let steps = [(
        "ship",
        "agt_ok",
        json!({"gate": {"kind": "approve_output"}}),
    )];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let first = wait_gate(&d, &s.id, None).await?;
    let back =
        json!({"expected_version": 1, "decision": {"decision": "send_back", "note": "Again"}});
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", back.clone()).await?,
        StatusCode::ACCEPTED
    );
    let (st, body) = post_gate_body(&d, &s.id, &first, "decide", back).await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"error": "This gate is already decided or no longer waits for you",
            "reason": "closed", "current_version": 2})
    );
    let second = wait_gate(&d, &s.id, Some(&first["gate_id"])).await?;
    assert_eq!(second["version"], json!(1));
    let done = CardExecutionState::Succeeded;
    let ran = [(1, Some(1), done), (2, Some(1), done)];
    assert_eq!(attempts(&d, ws, &s).await?, ran);
    let stale = json!({"expected_version": 2, "decision": {"decision": "approve"}});
    let (st, body) = post_gate_body(&d, &s.id, &second, "decide", stale).await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(
        (&body["reason"], &body["current_version"]),
        (&json!("stale"), &json!(1))
    );
    d.shutdown().await;

    // The second send back is recorded while no driver runs, as if the daemon stopped right
    // after the decision; the restarted daemon's first pass still reruns the turn once.
    let d = boot(&dirs).await?;
    let store = d.state().workspaces.open(ws).await?;
    let session = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    let gate_id = GateId::new(second["gate_id"].as_str().unwrap_or_default());
    let note = "Once more".to_owned();
    let decision = GateDecision::SendBack { note };
    decide_in_store(store.db(), &session, gate_id, NonZeroU32::MIN, decision)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let runs = Arc::clone(&d.state().run_manager);
    d.state()
        .session_drivers
        .ensure(Arc::clone(&store), runs, s.id.clone())
        .await;
    let third = wait_gate(&d, &s.id, Some(&second["gate_id"])).await?;
    let ran = [(1, Some(1), done), (2, Some(1), done), (3, Some(1), done)];
    assert_eq!(attempts(&d, ws, &s).await?, ran);
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    assert_eq!(
        post_gate(&d, &s.id, &third, "decide", approve).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    assert_eq!(attempts(&d, ws, &s).await?.len(), 3);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_gate_closes_when_its_turn_is_deleted() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let wait = json!({"gate": {"kind": "pre_turn_wait_for_me"}});
    let steps = [("build", "agt_ok", wait), ("ship", "agt_ok", json!({}))];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let gate = wait_gate(&d, &s.id, None).await?;
    let turn = &s.turns.first().ok_or("no turn")?.id;
    let uri = format!("/api/sessions/{}/turns/{turn}", s.id);
    assert_eq!(
        send(&d, Method::DELETE, &uri, Value::Null).await?.0,
        StatusCode::OK
    );
    let (_, items) = send(&d, Method::GET, "/api/attention", Value::Null).await?;
    let listed = items.as_array().into_iter().flatten();
    assert!(
        !listed
            .into_iter()
            .any(|i| i["gate"]["gate_id"] == gate["gate_id"]),
        "{items}"
    );
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    let (st, body) = post_gate_body(&d, &s.id, &gate, "decide", approve).await?;
    assert_eq!(
        (st, &body["reason"]),
        (StatusCode::CONFLICT, &json!("closed"))
    );
    let empty = json!({"expected_version": 1, "card_ids": []});
    let (st, _) = post_gate_body(&d, &s.id, &gate, "select-cards", empty).await?;
    assert_eq!(st, StatusCode::CONFLICT);
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn wait_for_me_on_a_turn_opens_a_gate_before_it_starts() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let wait = json!({"gate": {"kind": "pre_turn_wait_for_me"}});
    let steps = [("build", "agt_ok", wait), ("ship", "agt_ok", json!({}))];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let first = wait_gate(&d, &s.id, None).await?;
    // The user ticks "Wait for me" on the second turn, whose step declares no gate.
    let ship = &s.turns.get(1).ok_or("no second turn")?.id;
    let uri = format!("/api/sessions/{}/turns/{ship}", s.id);
    let (st, _) = send(&d, Method::PATCH, &uri, json!({"human_gate": true})).await?;
    assert_eq!(st, StatusCode::OK);
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve).await?,
        StatusCode::ACCEPTED
    );
    let second = wait_gate(&d, &s.id, Some(&first["gate_id"])).await?;
    assert_eq!(
        (&second["kind"], &second["turn_id"]),
        (&json!("pre_turn_wait_for_me"), &json!(ship))
    );
    let cps = checkpoints(&d, dirs.1.path(), &s.id).await?;
    assert!(cps.iter().all(|c| &c.turn_id != ship), "{cps:?}");
    d.shutdown().await;
    Ok(())
}
