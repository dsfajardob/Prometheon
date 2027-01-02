#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The session plan over a fake CLI: dependency edits that would close a cycle or name an
//! unknown card are refused 422 and a Done card is in no wave; with user-written cards the
//! cards step's agent never runs and the build starts after the passed spec check with no
//! gate between; YOLO stops with a summary when only cards put off for later are left. The
//! plan carries the engine's preselection, a cycle inside a linked group is named, and the
//! select gate refuses a card put off for later or waiting on a card that does not exist.

mod support;

use std::{
    collections::BTreeSet, os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, BoardColumn, CardId, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, Session, SessionId, SessionPlanResponse,
    SessionStatus, TurnStatus,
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
type Dirs = (TempDir, TempDir, TempDir);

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

async fn wait_for(
    d: &RunningDaemon,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let mut last = None;
    for _ in 0..300 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        if done(&s) {
            return Ok(s);
        }
        last = Some((
            s.status,
            s.blocked_by,
            s.turns.iter().map(|t| t.status).collect::<Vec<_>>(),
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session never got there: {last:?}").into())
}

fn lines(dir: &Path, file: &str) -> usize {
    std::fs::read_to_string(dir.join(file)).map_or(0, |s| s.lines().count())
}

/// The daemon, its agents, a flow (checked spec, cards step skipped when the user writes the
/// cards and chosen at a select gate, per-card build) and the project; returns the project id.
async fn boot(dirs: &Dirs) -> TestResult<(RunningDaemon, Value)> {
    let cards =
        r#"[{"code":"K-1","title":"One","brief":"x"},{"code":"K-2","title":"Two","brief":"y"}]"#;
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) if [ -f \"$d/reject\" ]; then printf 'rejected\\nvague\\n'; else echo approved; fi ;;\n\
         *WRITE_SPEC*) n=0; while [ ! -f \"$d/go\" ] && [ $n -lt 200 ]; do sleep 0.1; n=$((n+1)); done; printf '# Spec\\n' > spec.md; echo written ;;\n\
         *MAKE_CARDS*) echo x >> \"$d/plan.log\"; printf '%s\\n' '{cards}' ;;\n*) echo x >> \"$d/build.log\"; echo built ;;\nesac\n",
        dirs.2.path().display()
    );
    let cli = dirs.2.path().join("hermes");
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
    let text = json!({"kind": "text", "expected_files": ["spec.md"]});
    let (any, verdict) = (json!({"kind": "any"}), json!({"kind": "verdict"}));
    for (id, prompt, contract) in [
        ("agt_spec", "WRITE_SPEC", &text),
        ("agt_check", "CHECK_SPEC", &verdict),
        ("agt_cards", "MAKE_CARDS", &any),
        ("agt_build", "BUILD", &any),
    ] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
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
    let link = |id: &str, from: &str, to: &str| json!({"id": id, "from_node": from, "from_port": "text", "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let node = |n: &str, a: &str, t: &str, x: i32| json!({"node_id": n, "label": n, "agent_id": a, "turn_id": t, "position": {"x": x, "y": 0}});
    let mut check = node("n_check", "agt_check", "spec", 1);
    check["output_kind"] = json!("Verdict");
    let mut start = link("e0", "start", "n_spec");
    start["from_port"] = json!("out");
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_plan", "name": "plan", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text", "check_by": "n_check"},
            {"id": "plan", "order_index": 2, "title": "plan", "description": "", "output_kind": "Cards", "skippable_when": "user_authored_cards", "gate": {"kind": "select_items"}},
            {"id": "build", "order_index": 3, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}],
        "agents": [node("n_spec", "agt_spec", "spec", 1), check, node("n_plan", "agt_cards", "plan", 2), node("n_build", "agt_build", "build", 3)],
        "connections": [start, link("e1", "n_spec", "n_check"), link("e2", "n_spec", "n_plan"), link("e3", "n_plan", "n_build")],
        "inputs": [], "loops": [],
    }))?;
    ok(
        &d,
        Method::POST,
        "/api/flows",
        serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?,
    )
    .await?;
    let project = ok(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": dirs.1.path()}),
    )
    .await?;
    Ok((d, project["id"].clone()))
}

async fn add_card(d: &RunningDaemon, sid: &str, code: &str, deps: &[&str]) -> TestResult<String> {
    let body = json!({"code": code, "title": code, "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": deps});
    add_card_body(d, sid, code, body).await
}

async fn add_card_body(
    d: &RunningDaemon,
    sid: &str,
    code: &str,
    body: Value,
) -> TestResult<String> {
    let s = ok(d, Method::POST, &format!("/api/sessions/{sid}/cards"), body).await?;
    let card = s["cards"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["code"] == code);
    Ok(card
        .and_then(|c| c["id"].as_str())
        .ok_or("no card")?
        .to_owned())
}

#[tokio::test]
async fn dependency_edits_refuse_cycles_and_unknown_cards_and_the_plan_skips_done_cards()
-> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(&dirs).await?;
    let cards_turn = json!({"title": "plan", "round": 1, "requires": "", "human_gate": false, "loop_label": null, "agent_names": [],
        "output_spec": {"requirement": "Required", "expected_kind": "Cards", "description": ""}});
    let req = json!({"project_id": project, "title": "r", "brief": "b", "yolo_enabled": false, "turns": [cards_turn]});
    let s = ok(&d, Method::POST, "/api/sessions", req).await?;
    let (sid, tid) = (
        s["id"].as_str().ok_or("no id")?,
        s["turns"][0]["id"].as_str().ok_or("no turn")?,
    );
    let sid = sid.to_owned();
    let sync = format!("/api/sessions/{sid}/turns/{tid}/sync-cards");
    let draft = |code: &str, dep: &str| json!({"code": code, "title": code, "brief": "", "tags": [], "depends_on_codes": [dep], "size": "M"});
    // A is finished: its work took it to Done (no route moves a card there).
    let a = CardId::new(add_card(&d, &sid, "A", &[]).await?);
    let store = d.state().workspaces.open(dirs.1.path()).await?;
    let session_id = SessionId::new(sid.as_str());
    support::set_card_column(&store, &session_id, &a, BoardColumn::Done).await?;
    let b = add_card(&d, &sid, "B", &["A"]).await?;
    let c = add_card(&d, &sid, "C", &["B"]).await?;
    let card = |id: &str| format!("/api/sessions/{sid}/cards/{id}");
    let deps = |id: &str| format!("{}/dependencies", card(id));
    let cases = [
        (
            Method::POST,
            deps(&b),
            json!({"prerequisite_code": "C"}),
            "dependency_cycle",
            "B -> C -> B",
        ),
        (
            Method::PATCH,
            card(&b),
            json!({"depends_on_codes": ["A", "C"]}),
            "dependency_cycle",
            "B -> C -> B",
        ),
        (
            Method::POST,
            deps(&c),
            json!({"prerequisite_code": "Z"}),
            "unknown_card",
            "Z",
        ),
        (
            Method::PATCH,
            card(&c),
            json!({"depends_on_codes": ["Z"]}),
            "unknown_card",
            "Z",
        ),
        (
            Method::POST,
            format!("/api/sessions/{sid}/cards"),
            json!({"code": "D", "title": "D", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": ["Z"]}),
            "unknown_card",
            "Z",
        ),
        (
            Method::POST,
            sync.clone(),
            json!({"author_name": "PM", "cards": [draft("X", "Y"), draft("Y", "X")]}),
            "dependency_cycle",
            "X -> Y -> X",
        ),
    ];
    for (method, uri, body, code, named) in cases {
        let (status, env) = send(&d, method, &uri, body).await?;
        assert_eq!(
            (
                status,
                env["fields"][0]["field"].as_str(),
                env["fields"][0]["code"].as_str()
            ),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Some("depends_on_codes"),
                Some(code)
            ),
            "{uri}"
        );
        assert!(
            env["fields"][0]["message"]
                .as_str()
                .is_some_and(|m| m.contains(named)),
            "{env}"
        );
    }
    ok(
        &d,
        Method::POST,
        &deps(&c),
        json!({"prerequisite_code": "A"}),
    )
    .await?;
    ok(&d, Method::DELETE, &format!("{}/B", deps(&c)), Value::Null).await?;
    let raw = ok(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/plan"),
        Value::Null,
    )
    .await?;
    // The engine's preselection reaches the wire.
    assert_eq!(raw["preselected_codes"], json!(["B", "C"]), "{raw}");
    let plan: SessionPlanResponse = serde_json::from_value(raw)?;
    let waves: Vec<Vec<String>> = plan.waves.iter().map(|w| w.card_codes.clone()).collect();
    assert_eq!(
        waves,
        [vec!["B".to_owned(), "C".to_owned()]],
        "A is Done, C no longer waits for B"
    );
    assert_eq!(plan.edges.len(), 2);
    // A dependency removed from a linked group answers like a PATCH would.
    let group = |code: &str, deps: &[&str]| json!({"code": code, "title": code, "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": deps, "group_id": "grp"});
    let g1 = add_card_body(&d, &sid, "G1", group("G1", &[])).await?;
    let s = ok(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        group("G2", &["G1"]),
    )
    .await?;
    let g2 = s["cards"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["code"] == "G2");
    let g2 = g2.and_then(|c| c["id"].as_str()).ok_or("no G2")?;
    // A cycle inside a linked group is named, not answered as a group error.
    let (status, env) = send(
        &d,
        Method::POST,
        &deps(&g1),
        json!({"prerequisite_code": "G2"}),
    )
    .await?;
    assert_eq!(
        (status, env["fields"][0]["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("dependency_cycle")),
        "{env}"
    );
    assert!(
        env["detail"]
            .as_str()
            .is_some_and(|m| m.contains("G1 -> G2 -> G1")),
        "{env}"
    );
    let (status, env) = send(&d, Method::DELETE, &format!("{}/G1", deps(g2)), Value::Null).await?;
    assert_eq!(
        (status, env["fields"][0]["code"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("multiple_group_roots")
        )
    );
    // A card another card waits for is not deleted: the cards waiting are named.
    let e = add_card(&d, &sid, "E", &[]).await?;
    add_card(&d, &sid, "F", &["E", "A"]).await?;
    let (status, env) = send(&d, Method::DELETE, &card(&e), Value::Null).await?;
    let refused = (status, env["fields"][0]["code"].as_str());
    assert_eq!(
        refused,
        (StatusCode::CONFLICT, Some("card_waited_for")),
        "{env}"
    );
    assert!(
        env["detail"].as_str().is_some_and(|m| m.contains(": F.")),
        "{env}"
    );
    // A session that already holds a cycle still takes an edit that leaves dependencies alone.
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let mut held = store
        .db()
        .get_session(&SessionId::new(sid.as_str()), None)
        .await?
        .ok_or("no session")?;
    for card in &mut held.cards {
        match card.code.as_str() {
            "B" => card.depends_on_codes = vec!["C".to_owned()],
            "C" => card.depends_on_codes = vec!["B".to_owned()],
            _ => {}
        }
    }
    store
        .db()
        .update_session(&held, held.updated_at_utc_ms)
        .await?
        .ok_or("not written")?;
    ok(&d, Method::PATCH, &card(&b), json!({"title": "B2"})).await?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn user_cards_skip_the_cards_agent_and_yolo_stops_when_only_later_cards_are_left()
-> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(&dirs).await?;
    let state = dirs.2.path();
    let launch = |cards_by: Value| json!({"project_id": project, "flow_id": "flw_plan", "title": "s", "brief": "Goal", "yolo_enabled": false, "turns": [], "max_rounds": 1, "cards_by": cards_by});
    // The user writes the cards while the spec is written; nobody decides anything after.
    let sid = ok(&d, Method::POST, "/api/sessions", launch(json!("user"))).await?["id"]
        .as_str()
        .ok_or("no id")?
        .to_owned();
    add_card(&d, &sid, "A", &[]).await?;
    add_card(&d, &sid, "B", &["A"]).await?;
    std::fs::write(state.join("go"), "")?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let plan = s
        .turns
        .iter()
        .find(|t| t.title == "plan")
        .ok_or("no plan turn")?;
    assert_eq!(
        (
            plan.status,
            lines(state, "plan.log"),
            lines(state, "build.log")
        ),
        (TurnStatus::Skipped, 0, 2)
    );
    // A spec the checker keeps rejecting never reaches the build: the session waits for you.
    std::fs::write(state.join("reject"), "")?;
    let rejected = ok(&d, Method::POST, "/api/sessions", launch(json!("user"))).await?;
    let rejected = rejected["id"].as_str().ok_or("no id")?;
    add_card(&d, rejected, "A", &[]).await?;
    let s = wait_for(&d, rejected, |s| s.status == SessionStatus::NeedsYou).await?;
    let spec = s
        .turns
        .iter()
        .find(|t| t.title == "spec")
        .ok_or("no spec turn")?;
    assert_eq!(
        (spec.status, lines(state, "build.log")),
        (TurnStatus::WaitingForYou, 2)
    );
    std::fs::remove_file(state.join("reject"))?;
    // Agents write the cards; the user puts both off for later, then turns YOLO on.
    let sid = ok(&d, Method::POST, "/api/sessions", launch(Value::Null)).await?["id"]
        .as_str()
        .ok_or("no id")?
        .to_owned();
    let s = wait_for(&d, &sid, |s| {
        s.status == SessionStatus::NeedsYou && s.cards.len() == 2
    })
    .await?;
    // The user may not choose a card put off for later, nor one waiting on a card that no
    // longer exists: the select gate names it.
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let sid_typed = SessionId::new(sid.as_str());
    let gates = store.db().list_gates(Some(&sid_typed)).await?;
    let (gate, _) = gates
        .into_iter()
        .find(|(_, open)| *open)
        .ok_or("no open gate")?;
    let (k1, k2) = (
        s.cards.first().ok_or("no K-1")?,
        s.cards.get(1).ok_or("no K-2")?,
    );
    ok(
        &d,
        Method::PATCH,
        &format!("/api/sessions/{sid}/cards/{}", k1.id),
        json!({"later": true}),
    )
    .await?;
    let mut held = store
        .db()
        .get_session(&sid_typed, None)
        .await?
        .ok_or("no session")?;
    for card in &mut held.cards {
        if card.id == k2.id {
            card.depends_on_codes = vec!["GONE".to_owned()];
        }
    }
    store
        .db()
        .update_session(&held, held.updated_at_utc_ms)
        .await?
        .ok_or("not written")?;
    let select = format!("/api/sessions/{sid}/gates/{}/select-cards", gate.gate_id);
    for (card, why) in [(k1, "put off for later"), (k2, "GONE")] {
        let body = json!({"expected_version": gate.version, "card_ids": [card.id]});
        let (status, env) = send(&d, Method::POST, &select, body).await?;
        let detail = env["detail"].as_str().unwrap_or_default();
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{env}");
        assert!(
            detail.contains(card.code.as_str()) && detail.contains(why),
            "{env}"
        );
    }
    for card in &s.cards {
        ok(
            &d,
            Method::PATCH,
            &format!("/api/sessions/{sid}/cards/{}", card.id),
            json!({"later": true}),
        )
        .await?;
    }
    ok(
        &d,
        Method::PATCH,
        &format!("/api/sessions/{sid}/yolo"),
        json!({"yolo": {"auto_resolve_gates": ["select_items"]}}),
    )
    .await?;
    let s = wait_for(&d, &sid, |s| s.blocked_by.is_some()).await?;
    let ids: BTreeSet<_> = s.cards.iter().map(|c| c.id.clone()).collect();
    assert_eq!(s.blocked_by.map(BTreeSet::from_iter), Some(ids));
    let plan = s
        .turns
        .iter()
        .find(|t| t.title == "plan")
        .ok_or("no plan turn")?;
    let said = plan
        .activity
        .iter()
        .filter(|a| {
            a.text
                .contains("put off for later are left to choose (K-1, K-2)")
        })
        .count();
    assert_eq!((said, lines(state, "build.log")), (1, 2));
    d.shutdown().await;
    Ok(())
}
