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
//! across a restart) and a gate whose turn is deleted closes. A human review node waits at a
//! gate of its own, and a turn with an open gate cannot be completed or unticked past it.

mod support;

use std::{num::NonZeroU32, os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CardExecutionState, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    GateDecision, GateId, HarnessDetection, HarnessId, LoginState, OpenGate, Session,
    SessionCheckpoint, SessionId, SessionStatus, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, WorkspaceLookup,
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
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let cli = dirs.2.path().join("hermes");
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?)
}

/// Boots a daemon whose Hermes prints two cards, a rejecting verdict or `done`, with a flow of
/// `steps` (`[id, agent, extra step fields]`), and launches it.
async fn launch(
    dirs: &(TempDir, TempDir, TempDir),
    steps: &[(&str, &str, Value)],
    max_rounds: u32,
) -> TestResult<(RunningDaemon, Session)> {
    let cli = dirs.2.path().join("hermes");
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"},{"code":"K-3","title":"Three","brief":"Third"}]"#;
    let log = dirs.2.path().join("calls.log");
    let script = format!(
        "#!/bin/sh\n{{ printf '%s' \"$*\" | tr '\\n' ' '; echo; }} >> '{}'\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{cards}' ;; *QA_VERDICT*) echo rejected ;; *) echo done ;; esac\n",
        log.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let (data, ws) = (dirs.0.path(), dirs.1.path());
    let d = boot(dirs).await?;
    for (id, prompt) in [
        ("agt_ok", "Go"),
        ("agt_cards", "MAKE_CARDS"),
        ("agt_qa", "QA_VERDICT"),
        ("agt_review", "Go"),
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
        let node = format!("n_{step}");
        let mut agent = json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": step, "position": {"x": i, "y": 0}});
        // `node` fields go on the step's agent node, `review_after` adds a review node after it
        // in the same step, the others go on the step.
        let mut review_after = None;
        for (k, v) in extra.as_object().into_iter().flatten() {
            match (k.as_str(), v.as_object()) {
                ("node", Some(fields)) => fields.iter().for_each(|(f, v)| agent[f] = v.clone()),
                ("review_after", _) => review_after = Some(format!("{node}_review")),
                _ => turn[k] = v.clone(),
            }
        }
        turns.push(turn);
        agents.push(agent);
        links.push(json!({"id": format!("e_{step}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
        if let Some(review) = review_after {
            agents.push(
                json!({"node_id": review, "label": review, "agent_id": "agt_review", "turn_id": step,
                "gate_role": "HumanReview", "position": {"x": i, "y": 1}}),
            );
            links.push(json!({"id": format!("e_{review}"), "from_node": from.0, "from_port": from.1, "to_node": review, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
            from = (review, "text");
        }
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
        let gate = items["items"].as_array().into_iter().flatten().find(|i| {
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
    // A decision seen in a round the session is not in changes nothing.
    let other_round =
        json!({"expected_version": 1, "decision": {"decision": "approve"}, "round": 2});
    let (st, body) = post_gate_body(&d, &s.id, &first, "decide", other_round).await?;
    assert_eq!(
        (st, &body["reason"]),
        (StatusCode::CONFLICT, &json!("gate_round_stale")),
        "{body}"
    );
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}, "round": 1});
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
        !items["items"]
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
    let listed = items["items"].as_array().into_iter().flatten();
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

#[tokio::test]
async fn a_turn_with_an_open_gate_is_not_completed_or_unticked_past_it() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let wait = json!({"gate": {"kind": "pre_turn_wait_for_me"}});
    let (d, s) = launch(&dirs, &[("build", "agt_ok", wait)], 1).await?;
    let gate = wait_gate(&d, &s.id, None).await?;
    let turn = &s.turns.first().ok_or("no turn")?.id;
    let uri = format!("/api/sessions/{}/turns/{turn}", s.id);
    for body in [json!({"status": "Done"}), json!({"human_gate": false})] {
        let (st, refused) = send(&d, Method::PATCH, &uri, body).await?;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(
            (&refused["reason"], &refused["current_version"]),
            (&json!("gate_open"), &json!(1))
        );
    }
    let (st, _) = send(&d, Method::PATCH, &uri, json!({"title": "Build it"})).await?;
    assert_eq!(st, StatusCode::OK);
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    assert_eq!(
        post_gate(&d, &s.id, &gate, "decide", approve).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    d.shutdown().await;
    Ok(())
}

/// The open review gates of the session, oldest first, once there are `n` of them.
async fn open_gates(
    d: &RunningDaemon,
    ws: &Path,
    sid: &SessionId,
    n: usize,
) -> TestResult<Vec<OpenGate>> {
    for _ in 0..300 {
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
            return Err("workspace not open".into());
        };
        let gates = store.db().list_gates(Some(sid)).await?.into_iter();
        let open: Vec<_> = gates.filter(|(_, open)| *open).map(|(g, _)| g).collect();
        if open.len() == n {
            return Ok(open);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("never {n} open gates").into())
}

/// The attempts of turn `i` of the session, in the order they started.
async fn turn_attempts(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
    i: usize,
) -> TestResult<Vec<(u32, CardExecutionState)>> {
    let turn = &s.turns.get(i).ok_or("no such turn")?.id;
    let cps = checkpoints(d, ws, &s.id).await?;
    let ran = cps.iter().filter(|c| &c.turn_id == turn);
    Ok(ran.map(|c| (c.attempt.get(), c.state)).collect())
}

fn approve() -> Value {
    json!({"expected_version": 1, "decision": {"decision": "approve"}})
}

#[tokio::test]
async fn a_review_node_waits_and_a_send_back_reruns_the_step_that_feeds_it_with_the_note()
-> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let review = || json!({"node": {"gate_role": "HumanReview"}});
    let steps = [
        ("build", "agt_ok", json!({})),
        ("review", "agt_ok", review()),
        ("check", "agt_ok", review()),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let first = wait_gate(&d, &s.id, None).await?;
    let review_turn = &s.turns.get(1).ok_or("no review turn")?.id;
    assert_eq!(
        (&first["kind"], &first["node_id"], &first["turn_id"]),
        (
            &json!("node_human_review"),
            &json!("n_review"),
            &json!(review_turn)
        )
    );
    assert!(first.get("sends_back").is_none(), "{first}");
    let log = dirs.2.path().join("calls.log");
    let calls = || std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(calls().lines().count(), 1, "only the build agent ran");
    // A key-shaped note never reaches an agent: 422 naming the field, nothing written.
    let leaky = json!({"expected_version": 1,
        "decision": {"decision": "send_back", "note": "use sk-ant-api03-neverstorethiskey"}});
    let (st, body) = post_gate_body(&d, &s.id, &first, "decide", leaky).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.to_string().contains("decision.note"), "{body}");
    let back = json!({"expected_version": 1,
        "decision": {"decision": "send_back", "note": "Name the risks"}});
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", back).await?,
        StatusCode::ACCEPTED
    );
    // The build step that feeds the review runs again with the note, then the review asks again.
    let second = wait_gate(&d, &s.id, Some(&first["gate_id"])).await?;
    assert_eq!(second["node_id"], json!("n_review"));
    let ran = calls();
    let rebuilt = ran.lines().nth(1).ok_or("the build step never ran again")?;
    assert!(
        rebuilt.contains("Feedback from the person") && rebuilt.contains("Name the risks"),
        "{ran}"
    );
    assert!(
        !ran.lines()
            .next()
            .unwrap_or_default()
            .contains("Name the risks")
    );
    let done = CardExecutionState::Succeeded;
    assert_eq!(turn_attempts(&d, ws, &s, 0).await?, [(1, done), (2, done)]);
    assert_eq!(
        post_gate(&d, &s.id, &second, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    // Approved, the reviewed agent runs; then the next review asks.
    let third = wait_gate(&d, &s.id, Some(&second["gate_id"])).await?;
    assert_eq!(third["node_id"], json!("n_check"));
    assert_eq!(calls().lines().count(), 3, "{}", calls());
    assert_eq!(
        turn_attempts(&d, ws, &s, 1).await?,
        [(1, CardExecutionState::Failed), (2, done)]
    );
    let stop = json!({"expected_version": 1, "decision": {"decision": "stop"}});
    assert_eq!(
        post_gate(&d, &s.id, &third, "decide", stop).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Stopped).await?;
    assert_eq!(calls().lines().count(), 3, "the stopped node never ran");
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    assert_eq!(store.db().list_gate_decisions(&s.id).await?.len(), 3);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_review_that_no_step_feeds_cannot_send_back() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let steps = [(
        "review",
        "agt_ok",
        json!({"node": {"gate_role": "HumanReview"}}),
    )];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let gate = wait_gate(&d, &s.id, None).await?;
    assert_eq!(gate["sends_back"], json!(false));
    let back = json!({"expected_version": 1,
        "decision": {"decision": "send_back", "note": "Again"}});
    let (st, body) = post_gate_body(&d, &s.id, &gate, "decide", back).await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(body["reason"], json!("wrong_kind"));
    assert_eq!(
        post_gate(&d, &s.id, &gate, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_cards_review_gate_stays_open_while_the_next_card_starts() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let steps = [
        ("plan", "agt_cards", json!({"output_kind": "Cards"})),
        (
            "build",
            "agt_ok",
            json!({"step_mode": "per_card_loop", "max_parallel_cards": 2,
                "node": {"gate_role": "HumanReview"}}),
        ),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let two = open_gates(&d, ws, &s.id, 2).await?;
    let (c1, c2) = (&two[0], &two[1]);
    let gate = |g: &OpenGate| json!({"gate_id": g.gate_id});
    assert_eq!(
        post_gate(&d, &s.id, &gate(c1), "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    // C1 finishes and the third card starts: C2's gate is still open and decidable.
    let now = open_gates(&d, ws, &s.id, 2).await?;
    assert!(now.iter().any(|g| g.gate_id == c2.gate_id), "{now:?}");
    assert!(
        now.iter()
            .any(|g| g.card_id != c2.card_id && g.card_id != c1.card_id)
    );
    for g in &now {
        assert_eq!(
            post_gate(&d, &s.id, &gate(g), "decide", approve()).await?,
            StatusCode::ACCEPTED
        );
    }
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    let build = turn_attempts(&d, ws, &s, 1).await?;
    assert_eq!(build.len(), 3, "{build:?}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_wake_while_the_daemon_stops_starts_nothing() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let review = || json!({"node": {"gate_role": "HumanReview"}});
    let steps = [
        ("build", "agt_ok", json!({})),
        ("review", "agt_ok", review()),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    wait_gate(&d, &s.id, None).await?;
    let before = turn_attempts(&d, ws, &s, 1).await?;
    let calls = || std::fs::read_to_string(dirs.2.path().join("calls.log")).unwrap_or_default();
    let called = calls();

    // Shutdown has begun; a wake that comes now neither rebuilds the session nor starts a run.
    let runs = Arc::clone(&d.state().run_manager);
    runs.cancel_all_active().await;
    let store = d.state().workspaces.open(ws).await?;
    (d.state().session_drivers)
        .ensure(Arc::clone(&store), Arc::clone(&runs), s.id.clone())
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(turn_attempts(&d, ws, &s, 1).await?, before);
    assert_eq!(calls(), called);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_review_gate_open_at_a_restart_carries_over_to_the_next_attempt() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let review = || json!({"node": {"gate_role": "HumanReview"}});
    let steps = [
        ("build", "agt_ok", json!({})),
        ("review", "agt_ok", review()),
        ("check", "agt_ok", review()),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let first = wait_gate(&d, &s.id, None).await?;
    d.shutdown().await;

    // Restarted with the review gate open: no write closes it, the next attempt waits at it.
    let d = boot(&dirs).await?;
    let store = d.state().workspaces.open(ws).await?;
    let runs = Arc::clone(&d.state().run_manager);
    (d.state().session_drivers)
        .ensure(Arc::clone(&store), runs, s.id.clone())
        .await;
    let fail = CardExecutionState::Failed;
    for _ in 0..300 {
        if turn_attempts(&d, ws, &s, 1).await? == [(1, fail), (2, CardExecutionState::Running)] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let open = open_gates(&d, ws, &s.id, 1).await?;
    assert_eq!(json!(open[0].gate_id), first["gate_id"]);
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    // Approved, the step goes on without asking again: the next gate is the check's.
    let second = wait_gate(&d, &s.id, Some(&first["gate_id"])).await?;
    assert_eq!(second["node_id"], json!("n_check"));
    d.shutdown().await;

    // The decision is made while the daemon is down: the restarted driver goes on with it.
    let d = boot(&dirs).await?;
    let store = d.state().workspaces.open(ws).await?;
    assert_eq!(open_gates(&d, ws, &s.id, 1).await?.len(), 1);
    let session = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    let gate_id = GateId::new(second["gate_id"].as_str().unwrap_or_default());
    decide_in_store(
        store.db(),
        &session,
        gate_id,
        NonZeroU32::MIN,
        GateDecision::Approve,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let runs = Arc::clone(&d.state().run_manager);
    (d.state().session_drivers)
        .ensure(Arc::clone(&store), runs, s.id.clone())
        .await;
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    let done = CardExecutionState::Succeeded;
    assert_eq!(turn_attempts(&d, ws, &s, 2).await?, [(1, fail), (2, done)]);
    assert_eq!(
        store.db().list_gates(Some(&s.id)).await?.len(),
        2,
        "asked once each"
    );
    let calls = std::fs::read_to_string(dirs.2.path().join("calls.log"))?;
    assert_eq!(calls.lines().count(), 3, "{calls}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn auto_resume_after_a_restart_goes_back_to_the_open_gate() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let wait = json!({"gate": {"kind": "pre_turn_wait_for_me"}});
    let (d, s) = launch(&dirs, &[("build", "agt_ok", wait)], 1).await?;
    let first = wait_gate(&d, &s.id, None).await?;
    d.shutdown().await;
    // What a daemon killed while the session was running leaves, with the auto-resume policy.
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    let mut running = db.get_session(&s.id, None).await?.ok_or("no session")?;
    let read = running.updated_at_utc_ms;
    running.status = SessionStatus::Running;
    db.update_session(&running, read).await?;
    db.pool().close().await;
    let settings = dirs.0.path().join("settings.json");
    std::fs::write(settings, r#"{"after_restart":"auto_resume"}"#)?;
    let d = boot(&dirs).await?;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    let resumed = db.get_session(&s.id, None).await?.ok_or("no session")?;
    db.pool().close().await;
    // Resumed as the person's resume would: back at the gate, which stayed open.
    assert_eq!(
        (resumed.status, resumed.pause_reason),
        (SessionStatus::NeedsYou, None)
    );
    let open = open_gates(&d, dirs.1.path(), &s.id, 1).await?;
    assert_eq!(json!(open[0].gate_id), first["gate_id"]);
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_pause_keeps_an_open_review_gate_and_a_decision_made_while_paused_counts() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let review = || json!({"node": {"gate_role": "HumanReview"}});
    let steps = [
        ("build", "agt_ok", json!({})),
        ("review", "agt_ok", review()),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let first = wait_gate(&d, &s.id, None).await?;
    let control = |action: &'static str| {
        let uri = format!("/api/sessions/{}/{action}", s.id);
        let d = &d;
        async move { send(d, Method::POST, &uri, json!({})).await }
    };
    assert_eq!(control("pause").await?.0, StatusCode::ACCEPTED);
    wait_status(&d, &s.id, SessionStatus::Paused).await?;

    // Paused, the gate is still open and listed in Needs you; it can be decided.
    let open = open_gates(&d, ws, &s.id, 1).await?;
    assert_eq!(json!(open[0].gate_id), first["gate_id"]);
    assert_eq!(
        wait_gate(&d, &s.id, None).await?["gate_id"],
        first["gate_id"]
    );
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    let calls = || std::fs::read_to_string(dirs.2.path().join("calls.log")).unwrap_or_default();
    assert_eq!(calls().lines().count(), 1, "nothing ran while paused");

    // Resumed, the step goes on with the decision: the reviewed agent runs, nobody is asked again.
    assert_eq!(control("resume").await?.0, StatusCode::ACCEPTED);
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    let done = CardExecutionState::Succeeded;
    assert_eq!(
        turn_attempts(&d, ws, &s, 1).await?,
        [(1, CardExecutionState::Failed), (2, done)]
    );
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    assert_eq!(
        store.db().list_gates(Some(&s.id)).await?.len(),
        1,
        "asked once"
    );
    assert_eq!(calls().lines().count(), 2, "{}", calls());
    d.shutdown().await;
    Ok(())
}

/// Stop now on a run held only at a review gate (no started node), then a resume: through
/// the routes, or with the run marked cut while the session goes on (the resume came before
/// the driver recorded the cut). The next attempt takes the same gate over: nobody is asked
/// again and the turn never fails.
async fn stop_now_then_resume_at_a_review_gate(through_routes: bool) -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let review = || json!({"node": {"gate_role": "HumanReview"}});
    let steps = [
        ("build", "agt_ok", json!({})),
        ("review", "agt_ok", review()),
    ];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let first = wait_gate(&d, &s.id, None).await?;
    if through_routes {
        let (stop, resume) = (
            format!("/api/sessions/{}/stop-now", s.id),
            format!("/api/sessions/{}/resume", s.id),
        );
        assert_eq!(
            send(&d, Method::POST, &stop, json!({})).await?.0,
            StatusCode::ACCEPTED
        );
        assert_eq!(
            send(&d, Method::POST, &resume, json!({})).await?.0,
            StatusCode::ACCEPTED
        );
    } else {
        let turn = &s.turns.get(1).ok_or("no turn")?.id;
        // The driver records the attempt's run (its running checkpoint) only after the run
        // started (session_driver.rs, `start_run_from` then `checkpoint(.., Running, ..)`), and
        // a review step's run opens its gate at once: the gate can be seen first.
        let mut run_id = None;
        for _ in 0..300 {
            let cps = checkpoints(&d, ws, &s.id).await?;
            run_id = (cps.iter().find(|c| &c.turn_id == turn)).and_then(|c| c.run_id.clone());
            if run_id.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let run_id = run_id.ok_or("no run")?;
        d.state().run_manager.stop_run_now(&run_id).await;
        // The wake a resume gives the driver.
        let store = d.state().workspaces.open(ws).await?;
        let runs = Arc::clone(&d.state().run_manager);
        (d.state().session_drivers)
            .ensure(store, runs, s.id.clone())
            .await;
    }
    let fail = CardExecutionState::Failed;
    let mut next = Vec::new();
    for _ in 0..300 {
        next = turn_attempts(&d, ws, &s, 1).await?;
        if next == [(1, fail), (2, CardExecutionState::Running)] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(next, [(1, fail), (2, CardExecutionState::Running)]);
    let open = open_gates(&d, ws, &s.id, 1).await?;
    assert_eq!(json!(open[0].gate_id), first["gate_id"]);
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    let done = CardExecutionState::Succeeded;
    assert_eq!(turn_attempts(&d, ws, &s, 1).await?, [(1, fail), (2, done)]);
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let gates = store.db().list_gates(Some(&s.id)).await?;
    assert_eq!(gates.len(), 1, "asked once");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stop_now_then_resume_at_a_review_gate_takes_the_gate_over() -> TestResult {
    stop_now_then_resume_at_a_review_gate(true).await
}

#[tokio::test]
async fn a_stop_now_cut_recorded_after_the_resume_takes_the_gate_over() -> TestResult {
    stop_now_then_resume_at_a_review_gate(false).await
}

#[tokio::test]
async fn a_review_gate_carried_over_a_restart_never_reruns_the_agent_before_it() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let steps = [("build", "agt_ok", json!({"review_after": true}))];
    let (d, s) = launch(&dirs, &steps, 1).await?;
    let ws = dirs.1.path();
    let first = wait_gate(&d, &s.id, None).await?;
    assert_eq!(first["node_id"], json!("n_build_review"));
    let calls = || std::fs::read_to_string(dirs.2.path().join("calls.log")).unwrap_or_default();
    assert_eq!(calls().lines().count(), 1, "the agent before the gate ran");
    d.shutdown().await;

    // Only waiting at the gate, the session is left as it was by the restart.
    let d = boot(&dirs).await?;
    let store = d.state().workspaces.open(ws).await?;
    let kept = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    assert_eq!(
        (kept.status, kept.pause_reason),
        (SessionStatus::NeedsYou, None)
    );
    let runs = Arc::clone(&d.state().run_manager);
    (d.state().session_drivers)
        .ensure(Arc::clone(&store), runs, s.id.clone())
        .await;
    let fail = CardExecutionState::Failed;
    for _ in 0..300 {
        if turn_attempts(&d, ws, &s, 0).await? == [(1, fail), (2, CardExecutionState::Running)] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let open = open_gates(&d, ws, &s.id, 1).await?;
    assert_eq!(json!(open[0].gate_id), first["gate_id"]);
    assert_eq!(
        post_gate(&d, &s.id, &first, "decide", approve()).await?,
        StatusCode::ACCEPTED
    );
    wait_status(&d, &s.id, SessionStatus::Completed).await?;
    // The approval applies to the output the person saw: the agent ran once, the reviewed
    // node once.
    assert_eq!(calls().lines().count(), 2, "{}", calls());
    d.shutdown().await;
    Ok(())
}
