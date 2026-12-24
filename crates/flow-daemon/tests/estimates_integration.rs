#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The driver keeps card run spans and the session estimate over a fake CLI: the first
//! estimate is kept once while the current one follows the cards, 3 Done cards of a size turn
//! rough harness defaults into history, and neither a gate wait between two runs of a card nor
//! a wait for a run slot is work. A card moved on the Board becomes history and stops being it.
//! The estimate routes answer from what the cards took and the project's history, and only read.
//! Every board write refreshes the estimate, made for the agent the project assigns.

mod support;

use std::{collections::HashMap, os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentProfile, BoardColumn, CardSize, CliProviderDetector, FlowAppetitePolicy,
    FlowConfigFile, FlowEngineBackend, FlowTemplateId, HarnessDetection, HarnessId, LoginState,
    ProjectFlowBinding, ProjectId, Session, SessionId, SessionStatus,
    session_runtime::{
        EstimateProvenance, PreRunEstimateResponse, SessionEstimateResponse, UsdMissing,
    },
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, session_estimates::load_history,
    start_daemon_with_detector,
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

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, value) = call(d, m, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

async fn call(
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

async fn wait_for(
    d: &RunningDaemon,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..300 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        if done(&s) {
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

/// What the fake Hermes reports at the end of each build run.
const RESULT: &str = r#"{"type":"result","result":"built","model":"hermes-default","usage":{"input_tokens":40,"output_tokens":7,"cache_read_tokens":3}}"#;

/// The daemon with a Hermes that prints `cards` for the plan step, waits for the file `go`
/// from its `hold`-th build run on (`0`: never), and a flow plan → build (per card) → the `steps` after it
/// (a step `build` among them replaces the default one); returns the daemon and the launched
/// session's id.
async fn launch(
    dirs: &Dirs,
    (cards, hold): (&str, usize),
    steps: Value,
) -> TestResult<(RunningDaemon, String)> {
    let state = dirs.2.path();
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*MAKE_CARDS*) printf '%s\\n' '{cards}' ;;\n\
         *) echo x >> \"$d/runs\"; sleep 0.2; n=0\n\
         while [ {hold} -gt 0 ] && [ $(wc -l < \"$d/runs\") -ge {hold} ] && [ ! -f \"$d/go\" ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n+1)); done; echo '{RESULT}' ;;\nesac\n",
        state.display()
    );
    let cli = state.join("hermes");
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
    for (id, prompt) in [("agt_cards", "MAKE_CARDS"), ("agt_build", "BUILD")] {
        add_agent(&d, dirs, (id, "Hermes", "hermes-default"), prompt).await?;
    }
    let mut turns = vec![
        json!({"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"}),
        json!({"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}),
    ];
    let steps: Vec<Value> = steps.as_array().into_iter().flatten().cloned().collect();
    turns.retain(|t| steps.iter().all(|s| s["id"] != t["id"]));
    turns.extend(steps);
    let (mut agents, mut links, mut from) = (Vec::new(), Vec::new(), ("start".to_owned(), "out"));
    for (i, turn) in turns.iter().enumerate() {
        let (step, node) = (turn["id"].as_str().unwrap_or_default(), format!("n_{i}"));
        let agent = if step == "plan" {
            "agt_cards"
        } else {
            "agt_build"
        };
        agents.push(json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": step, "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e{i}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_est", "name": "est", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "agents": agents, "connections": links, "inputs": [], "loops": [],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(&d, Method::POST, "/api/flows", graph).await?;
    let body = json!({"name": "P", "description": "", "root_path": dirs.1.path()});
    let project = ok(&d, Method::POST, "/api/projects", body).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_est", "title": "e", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1, "delivery_policy": "Manual"});
    let s = ok(&d, Method::POST, "/api/sessions", req).await?;
    Ok((d, s["id"].as_str().ok_or("no id")?.to_owned()))
}

/// Saves the global agent `id` on the CLI `harness` with `model`.
async fn add_agent(
    d: &RunningDaemon,
    dirs: &Dirs,
    (id, harness, model): (&str, &str, &str),
    prompt: &str,
) -> TestResult {
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": harness, "model": model, "effort": null,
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
    Ok(())
}

#[tokio::test]
async fn first_estimate_is_kept_and_three_done_cards_turn_defaults_into_history() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let card = |code: &str, brief: &str, deps: &[&str]| json!({"code": code, "title": code, "brief": brief, "size": "S", "depends_on_codes": deps});
    let cards = json!([
        card("K-1", "x", &[]),
        card("K-2", "x", &[]),
        card("K-3", "x", &[]),
        card("K-4", "x", &["K-1", "K-2", "K-3"])
    ]);
    let (d, sid) = launch(&dirs, (&cards.to_string(), 4), json!([])).await?;
    let provenance = |s: &Session| {
        let current = s.current_estimate.as_ref().map(|e| e.cards.values());
        current
            .into_iter()
            .flatten()
            .map(|c| c.provenance.clone())
            .collect::<Vec<_>>()
    };
    // K-1..K-3 are Done, K-4 is held: its estimate is the history of the 3 Done cards.
    let held = wait_for(&d, &sid, |s| {
        matches!(
            provenance(s).as_slice(),
            [EstimateProvenance::History { .. }]
        )
    })
    .await?;
    assert!(
        matches!(
            provenance(&held).as_slice(),
            [EstimateProvenance::History {
                sample_count: 3,
                ..
            }]
        ),
        "{:?}",
        held.current_estimate
    );
    // The first estimate came with the cards, before any was Done: rough harness defaults.
    let first = held.first_estimate.clone().ok_or("no first estimate")?;
    assert_eq!(first.cards.len(), 4);
    assert!(first.cards.values().all(|c| c.provenance
        == EstimateProvenance::HarnessDefaults {
            harness_id: HarnessId::new("Hermes")
        }));
    std::fs::write(dirs.2.path().join("go"), "")?;
    let done = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(done.first_estimate.as_ref(), Some(&first));
    let current = done.current_estimate.clone().ok_or("no current estimate")?;
    assert!(current.cards.is_empty() && current != first, "{current:?}");
    // Before a session: the harness defaults, unless the project's history has 3 cards of a size.
    let pid = done.project_id.as_ref().ok_or("no project")?;
    let defaults = EstimateProvenance::HarnessDefaults {
        harness_id: HarnessId::new("Hermes"),
    };
    for (query, s_from_history) in [
        (String::new(), false),
        ("?project_id=prj_unknown".to_owned(), false),
        (format!("?project_id={pid}"), true),
    ] {
        let uri = format!("/api/flows/flw_est/pre-run-estimate{query}");
        let pre: PreRunEstimateResponse =
            serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
        // A flow with no appetite of its own answers with the default minutes.
        assert_eq!(pre.appetite_policy, Some(FlowAppetitePolicy::default()));
        let got: Vec<_> = pre.sizes.iter().map(|c| (c.size, &c.provenance)).collect();
        let [(CardSize::S, s), (CardSize::M, m), (CardSize::L, l)] = got.as_slice() else {
            return Err(format!("{query}: {got:?}").into());
        };
        let history =
            matches!(s, EstimateProvenance::History { sample_count, .. } if *sample_count >= 3);
        assert_eq!(history, s_from_history, "{query}: {got:?}");
        assert!(**m == defaults && **l == defaults, "{query}: {got:?}");
    }
    let unknown = "/api/flows/flw_unknown/pre-run-estimate";
    assert_eq!(
        call(&d, Method::GET, unknown, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_gate_wait_between_two_runs_of_a_card_is_not_active_work() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","size":"M"}]"#;
    let qa = json!([{"id": "qa", "order_index": 3, "title": "qa", "description": "", "output_kind": "Any",
        "step_mode": "per_card_loop", "gate": {"kind": "pre_turn_wait_for_me", "prompt": "QA?"}}]);
    let (d, sid) = launch(&dirs, (cards, 0), qa).await?;
    let mut gate = None;
    for _ in 0..300 {
        let items = ok(&d, Method::GET, "/api/attention", Value::Null).await?;
        gate = items["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| i["session_id"] == json!(sid) && i["gate"].is_object())
            .map(|i| i["gate"].clone());
        if gate.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let gate = gate.ok_or("no gate opened")?;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let uri = format!(
        "/api/sessions/{sid}/gates/{}/decide",
        gate["gate_id"].as_str().unwrap_or_default()
    );
    ok(
        &d,
        Method::POST,
        &uri,
        json!({"expected_version": gate["version"], "decision": {"decision": "approve"}}),
    )
    .await?;
    wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let spans: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT started_at_utc_ms, ended_at_utc_ms FROM card_run_intervals ORDER BY id",
    )
    .fetch_all(store.db().pool())
    .await?;
    let history = load_history(store.db().pool()).await?;
    let ([(start, first_end), (second_start, end)], [sample]) =
        (spans.as_slice(), history.as_slice())
    else {
        return Err(format!("{spans:?}").into());
    };
    let worked = (first_end - start) + (end - second_start);
    assert!(second_start - first_end >= 1_000, "{spans:?}");
    assert_eq!(i64::try_from(sample.active_ms)?, worked);
    assert!(sample.active_ms < u64::try_from(end - start - 1_000)?);
    d.shutdown().await;
    Ok(())
}

/// The card rows of the workspace: card, start, end, and the start of the run they belong to.
async fn card_rows(d: &RunningDaemon, dirs: &Dirs) -> TestResult<Vec<(String, i64, i64, i64)>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    Ok(sqlx::query_as(
        "SELECT c.card_id, c.started_at_utc_ms, c.ended_at_utc_ms, r.started_at_ms \
         FROM card_run_intervals c JOIN runs r ON r.id = c.run_id ORDER BY c.started_at_utc_ms",
    )
    .fetch_all(store.db().pool())
    .await?)
}

#[tokio::test]
async fn a_wait_for_a_run_slot_is_not_active_work() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // One invocation at a time over the daemon, two cards side by side.
    let caps = json!({"concurrency": {"global_max_workers": 1}});
    std::fs::write(dirs.0.path().join("settings.json"), caps.to_string())?;
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","size":"S"},{"code":"K-2","title":"Two","brief":"x","size":"S"}]"#;
    let build = json!([{"id": "build", "order_index": 2, "title": "build", "description": "",
        "output_kind": "Any", "step_mode": "per_card_loop", "max_parallel_cards": 2}]);
    let (d, sid) = launch(&dirs, (cards, 0), build).await?;
    wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let rows = card_rows(&d, &dirs).await?;
    // One invocation each; the rows join the step runs they were taken from.
    let [(first, _, first_end, _), (second, start, _, run_start)] = rows.as_slice() else {
        return Err(format!("{rows:?}").into());
    };
    assert_ne!(first, second, "{rows:?}");
    // The second card's run started while the first worked, and waited in it for the slot...
    assert!(run_start < first_end, "{rows:?}");
    // ...but its row starts once the first card's invocation ended (ms rounding aside): its
    // active time leaves out the wait, from its run's start until then (no fixed margin, so
    // a loaded machine that starts the second run late cannot fail it).
    assert!(start + 5 >= *first_end, "{rows:?}");
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let history = load_history(store.db().pool()).await?;
    let spans: i64 = rows.iter().map(|r| r.2 - r.1).sum();
    let active: u64 = history.iter().map(|s| s.active_ms).sum();
    assert_eq!((history.len(), i64::try_from(active)?), (2, spans));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_card_moved_on_the_board_becomes_history_and_stops_being_it() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","size":"M"}]"#;
    let qa = json!([{"id": "qa", "order_index": 3, "title": "qa", "description": "", "output_kind": "Any",
        "step_mode": "per_card_loop", "gate": {"kind": "pre_turn_wait_for_me", "prompt": "QA?"}}]);
    let (d, sid) = launch(&dirs, (cards, 0), qa).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let pool = store.db().pool();
    let done_flags = || async {
        let flags: Vec<bool> = sqlx::query_scalar("SELECT card_done FROM card_run_intervals")
            .fetch_all(pool)
            .await?;
        TestResult::Ok(flags)
    };
    // Built and waiting at the QA gate: one row, the card still to do.
    for _ in 0..300 {
        if !done_flags().await?.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let waiting = wait_for(&d, &sid, |s| !s.cards.is_empty()).await?;
    let card = waiting.cards.first().ok_or("no card")?.clone();
    let to_do = |s: &Value| s["current_estimate"]["cards"][card.id.as_str()].is_object();
    assert_eq!(done_flags().await?, [false]);
    assert!(
        to_do(&serde_json::to_value(&waiting)?),
        "{:?}",
        waiting.current_estimate
    );
    // The card moves in the store (no route moves it); the next write through the board (a
    // PATCH changing nothing) brings the estimate and its history in line.
    let uri = format!("/api/sessions/{sid}/cards/{}", card.id.as_str());
    let session_id = SessionId::new(sid.as_str());
    support::set_card_column(&store, &session_id, &card.id, BoardColumn::Done).await?;
    ok(&d, Method::PATCH, &uri, json!({})).await?;
    let get = format!("/api/sessions/{sid}");
    assert_eq!(done_flags().await?, [true]);
    assert!(!to_do(&ok(&d, Method::GET, &get, Value::Null).await?));
    assert_eq!(load_history(pool).await?.len(), 1);
    support::set_card_column(&store, &session_id, &card.id, card.column).await?;
    ok(&d, Method::PATCH, &uri, json!({})).await?;
    assert_eq!(done_flags().await?, [false]);
    assert!(to_do(&ok(&d, Method::GET, &get, Value::Null).await?));
    assert!(load_history(pool).await?.is_empty());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_session_estimate_answers_what_a_card_took_and_the_gets_change_nothing() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","size":"S"}]"#;
    let (d, sid) = launch(&dirs, (cards, 1), json!([])).await?;
    // The build run holds until `go`: its invocation lasts at least the second slept here.
    let runs = dirs.2.path().join("runs");
    for _ in 0..300 {
        if runs.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    std::fs::write(dirs.2.path().join("go"), "")?;
    let done = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let pool = store.db().pool();
    let state = || async {
        let session = ok(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?;
        let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(pool)
            .await?;
        TestResult::Ok((session, events))
    };
    // The driver's last writes after the session completed have landed.
    let mut before = state().await?;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let again = state().await?;
        if again == before {
            break;
        }
        before = again;
    }
    let pid = done.project_id.as_ref().ok_or("no project")?;
    let pre = format!("/api/flows/flw_est/pre-run-estimate?project_id={pid}");
    ok(&d, Method::GET, &pre, Value::Null).await?;
    let uri = format!("/api/sessions/{sid}/estimate");
    let answer: SessionEstimateResponse =
        serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
    assert_eq!(answer.appetite_policy, Some(FlowAppetitePolicy::default()));
    assert_eq!(
        state().await?,
        before,
        "a GET changed the session or its events"
    );
    let card = done.cards.first().ok_or("no card")?;
    let actual = answer.actuals.get(&card.id).ok_or("no actual")?;
    let tokens = (
        actual.input_tokens,
        actual.output_tokens,
        actual.cache_read_tokens,
    );
    assert!(actual.active_secs >= 1, "{actual:?}");
    assert_eq!(tokens, (40, 7, 3), "{actual:?}");
    assert!(actual.runs_missing_usage.is_empty(), "{actual:?}");
    // The shipped harness file prices no model: the cost is missing and says why.
    let no_price = UsdMissing::NoPrice {
        model: Some("hermes-default".to_owned()),
    };
    assert!(
        actual.usd.is_some() || actual.usd_missing == Some(no_price),
        "{actual:?}"
    );
    assert!(answer.estimate.cards.is_empty(), "{:?}", answer.estimate);
    let unknown = call(
        &d,
        Method::GET,
        "/api/sessions/ses_unknown/estimate",
        Value::Null,
    )
    .await?;
    assert_eq!(unknown.0, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

/// A flow whose card step waits for the user before it starts (2 cards at once), launched
/// with the card `K-1` (S); returns once the session waits there, its id and its project's.
async fn launch_held(dirs: &Dirs) -> TestResult<(RunningDaemon, String, String)> {
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","size":"S"}]"#;
    let held = json!([{"id": "build", "order_index": 2, "title": "build", "description": "",
        "output_kind": "Any", "step_mode": "per_card_loop", "max_parallel_cards": 2,
        "gate": {"kind": "pre_turn_wait_for_me", "prompt": "Go?"}}]);
    let (d, sid) = launch(dirs, (cards, 0), held).await?;
    for _ in 0..300 {
        let items = ok(&d, Method::GET, "/api/attention", Value::Null).await?;
        let gate = (items["items"].as_array().into_iter().flatten())
            .any(|i| i["session_id"] == json!(sid) && i["gate"].is_object());
        let s = ok(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?;
        if gate
            && s["current_estimate"]["cards"]
                .as_object()
                .is_some_and(|c| c.len() == 1)
        {
            let pid = s["project_id"].as_str().ok_or("no project")?.to_owned();
            return Ok((d, sid, pid));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never waited at its card step".into())
}

fn card_id(s: &Value, title: &str) -> String {
    let cards = s["cards"].as_array().into_iter().flatten();
    let card = cards.into_iter().find(|c| c["title"] == title);
    card.and_then(|c| c["id"].as_str())
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn every_board_write_refreshes_the_estimate_and_answers_with_it() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, sid, _) = launch_held(&dirs).await?;
    let cards = format!("/api/sessions/{sid}/cards");
    let card = |s: &Value, id: &str| s["current_estimate"]["cards"][id].clone();
    let total = |s: &Value, of: &str| s["current_estimate"][of]["max"].as_u64().unwrap_or(0);
    // Each write answers with the estimate made after it.
    let body = json!({"title": "Hand", "brief": "", "column": "Backlog", "tags": [],
        "depends_on_codes": [], "size": "S"});
    let made = ok(&d, Method::POST, &cards, body).await?;
    let hand = card_id(&made, "Hand");
    let (small, one_s) = (card(&made, &hand), total(&made, "duration_secs"));
    assert_eq!(small["size"], "S", "{made}");
    let uri = format!("{cards}/{hand}");
    let resized = ok(&d, Method::PATCH, &uri, json!({"size": "L"})).await?;
    let large = card(&resized, &hand);
    assert!(large["size"] == "L" && large["duration_secs"] != small["duration_secs"]);
    let side_by_side = total(&resized, "duration_secs");
    assert!(side_by_side > one_s, "{resized}");
    // K-1 waits for the hand card: one after the other.
    let k1 = card_id(&made, "One");
    let deps = format!("{cards}/{k1}/dependencies");
    let code = (made["cards"].as_array().into_iter().flatten())
        .find(|c| c["id"] == json!(hand))
        .map(|c| c["code"].clone());
    let waits = ok(&d, Method::POST, &deps, json!({"prerequisite_code": code})).await?;
    assert!(total(&waits, "duration_secs") > side_by_side, "{waits}");
    // A card another waits for is not deleted: K-1 stops waiting first.
    let code = code.as_ref().and_then(Value::as_str).unwrap_or_default();
    ok(&d, Method::DELETE, &format!("{deps}/{code}"), Value::Null).await?;
    let gone = ok(&d, Method::DELETE, &uri, Value::Null).await?;
    assert!(card(&gone, &hand).is_null(), "{gone}");
    assert!(total(&gone, "tokens") < total(&waits, "tokens"), "{gone}");
    // Cards a turn hands over by a card sync are estimated too.
    let turns = made["turns"].as_array().into_iter().flatten();
    let plan = (turns.into_iter().find(|t| t["step_id"] == "plan")).ok_or("no plan turn")?;
    let sync = format!(
        "/api/sessions/{sid}/turns/{}/sync-cards",
        plan["id"].as_str().unwrap_or_default()
    );
    let body =
        json!({"author_name": "PM", "cards": [{"title": "Synced", "brief": "x", "size": "M"}]});
    let synced = ok(&d, Method::POST, &sync, body).await?;
    assert_eq!(
        card(&synced, &card_id(&synced, "Synced"))["size"],
        "M",
        "{synced}"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_estimate_is_for_the_agent_the_project_assigns() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, sid, pid) = launch_held(&dirs).await?;
    add_agent(&d, &dirs, ("agt_other", "Codex", "codex-other"), "BUILD").await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let binding = ProjectFlowBinding {
        project_id: ProjectId::new(pid.clone()),
        flow_template_id: FlowTemplateId::new("flw_est"),
        slot_assignments: HashMap::from([("n_1".to_owned(), AgentId::new("agt_other"))]),
        updated_at_utc_ms: 1,
    };
    store.db().upsert_project_flow_binding(&binding).await?;
    let by = |h: &str| EstimateProvenance::HarnessDefaults {
        harness_id: HarnessId::new(h),
    };
    let s = ok(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}"),
        Value::Null,
    )
    .await?;
    let k1 = card_id(&s, "One");
    let uri = format!("/api/sessions/{sid}/cards/{k1}");
    let patched: Session =
        serde_json::from_value(ok(&d, Method::PATCH, &uri, json!({"title": "Uno"})).await?)?;
    let uri = format!("/api/sessions/{sid}/estimate");
    let read: SessionEstimateResponse =
        serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
    let no_price = Some(UsdMissing::NoPrice {
        model: Some("codex-other".to_owned()),
    });
    for estimate in [
        patched.current_estimate.ok_or("no estimate")?,
        read.estimate,
    ] {
        let [estimate] = estimate.cards.values().collect::<Vec<_>>()[..] else {
            return Err(format!("{estimate:?}").into());
        };
        assert_eq!(estimate.provenance, by("Codex"), "{estimate:?}");
        assert!(
            estimate.usd.is_some() || estimate.usd_missing == no_price,
            "{estimate:?}"
        );
    }
    for (query, harness) in [
        (String::new(), "Hermes"),
        (format!("?project_id={pid}"), "Codex"),
    ] {
        let uri = format!("/api/flows/flw_est/pre-run-estimate{query}");
        let pre: PreRunEstimateResponse =
            serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
        assert_eq!(pre.sizes.len(), 3, "{query}");
        assert!(
            pre.sizes.iter().all(|c| c.provenance == by(harness)),
            "{query}: {pre:?}"
        );
    }
    d.shutdown().await;
    Ok(())
}
