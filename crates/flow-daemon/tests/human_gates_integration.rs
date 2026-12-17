#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Human gates over fake CLIs: a decision is taken once against the gate's version (409 on a
//! repeat, a stale version or the wrong kind), select-cards runs only the chosen cards up to
//! the round limit, and Stop here ends the session Stopped.

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionCheckpoint, SessionId, SessionStatus,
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
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(FakeHermes(cli))).await?;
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
    let gate_id = gate["gate_id"].as_str().unwrap_or_default();
    let uri = format!("/api/sessions/{sid}/gates/{gate_id}/{action}");
    Ok(send(d, Method::POST, &uri, body).await?.0)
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
