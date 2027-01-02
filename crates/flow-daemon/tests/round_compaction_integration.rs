#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Old rounds keep one line (ROUND-03D), over the fake CLI `tests/fixtures/fake-rounds-team.mjs`.
//! The flow has two steps (`one` runs `a`, `two` runs `b` then `c`), repeats 4 rounds and pins
//! the tokens of each round. With `kept_rounds` 2, rounds 1 and 2 are reduced to their line when
//! rounds 3 and 4 start; rounds 3 and 4 stay whole.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, RunId, Session, SessionId, SessionStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, WorkspaceStore,
    round_compaction::compact_old_rounds, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use sqlx::Row;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeTeam(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            version: Some("2.1.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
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

/// The daemon over `<root>/ws` (not a Git repository) with the flow `flw_rounds`, and its project.
async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value)> {
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fake.join("fake-rounds-team.mjs"))?;
    let cli = root.join("claude");
    std::fs::write(
        &cli,
        format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display()),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    std::fs::create_dir_all(root.join("ws"))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeTeam(cli))).await?;
    let req = json!({"name": "P", "description": "", "root_path": root.join("ws")});
    let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
    let mut agents = Vec::new();
    for (i, (node, step)) in [("a", "one"), ("b", "two"), ("c", "two")]
        .into_iter()
        .enumerate()
    {
        let prompt = if node == "a" {
            "{{prompt}}\n{{feedback}}"
        } else {
            "{{prompt}}"
        };
        let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": format!("Round {node}"), "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-opus-4-6", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 90, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let (status, body) = send(&d, Method::POST, "/api/agents", profile).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "position": {"x": i + 1, "y": 0}}));
    }
    let link = |id: &str, from: &str, fp: &str, to: &str, tp: &str, how: &str| json!({"id": id, "from_node": from, "from_port": fp, "to_node": to, "to_port": tp, "kind": "Forward", "interaction": how});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_rounds", "name": "rounds", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": ""},
            {"id": "two", "order_index": 2, "title": "two", "description": ""}],
        "agents": agents, "inputs": [], "loops": [],
        "connections": [link("s-a", "start", "out", "a", "prompt", "OutputHandoff"),
            link("s-b", "start", "out", "b", "prompt", "OutputHandoff"),
            link("b-c", "b", "text", "c", "prompt", "OutputHandoff"),
            link("c-a", "c", "text", "a", "feedback", "NextRound")],
        "repeat": {"mode": {"kind": "rounds", "count": 4}},
        "default_pins": [{"name": "round.tokens", "label": "Tokens", "unit": "tokens", "source": {"kind": "kpi", "kpi_name": "round.tokens"}}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok((d, project))
}

async fn store(d: &RunningDaemon, root: &Path) -> TestResult<Arc<WorkspaceStore>> {
    match d.state().workspaces.lookup(&root.join("ws")).await? {
        WorkspaceLookup::Open(store) => Ok(store),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => Err("the workspace is not open".into()),
    }
}

/// What is left of each round: its row, whether its folder is there, its checkpoints, how many
/// of its runs (read from the invocations, which stay) keep their folder, and its runs' events
/// by kind.
async fn rounds_left(
    d: &RunningDaemon,
    store: &WorkspaceStore,
    sid: &SessionId,
) -> TestResult<Vec<Value>> {
    let (db, paths) = (store.db(), store.paths());
    let (_, rows) = send(
        d,
        Method::GET,
        &format!("/api/sessions/{sid}/rounds"),
        Value::Null,
    )
    .await?;
    let checkpoints = db.list_checkpoints(sid).await?;
    let mut out = Vec::new();
    for row in rows["rounds"].as_array().ok_or("no rounds")? {
        let n = u32::try_from(row["number"].as_u64().ok_or("no number")?)?;
        let runs: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT run_id FROM invocations WHERE session_id = ?1
             AND started_at_utc_ms BETWEEN ?2 AND ?3 ORDER BY run_id",
        )
        .bind(sid.as_str())
        .bind(row["started_at_utc_ms"].as_i64())
        .bind(row["ended_at_utc_ms"].as_i64())
        .fetch_all(db.pool())
        .await?;
        let mut events = std::collections::BTreeMap::<String, u32>::new();
        for run in &runs {
            let kinds = sqlx::query("SELECT kind FROM events WHERE run_id = ?1")
                .bind(run)
                .fetch_all(db.pool())
                .await?;
            for kind in kinds {
                *events.entry(kind.try_get("kind")?).or_default() += 1;
            }
        }
        let number = std::num::NonZeroU32::new(n).ok_or("round 0")?;
        let folder = paths.session_round_dir(sid, number).ok_or("no folder")?;
        let run_dirs = (runs.iter()).filter(|r| {
            paths
                .run_dir(&RunId::new(r.as_str()))
                .is_some_and(|p| p.exists())
        });
        out.push(json!({"row": row, "folder": folder.exists(), "runs": runs.len(), "run_folders": run_dirs.count(),
            "checkpoints": checkpoints.iter().filter(|cp| cp.round == Some(n)).count(), "events": events}));
    }
    Ok(out)
}

/// The Usage view's totals (the turns' tokens and their agents'), the invocations' tokens and
/// the pins' points.
async fn usage(d: &RunningDaemon, store: &WorkspaceStore, sid: &SessionId) -> TestResult<Value> {
    let (_, s) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
    let s: Session = serde_json::from_value(s)?;
    let turns: u64 = s
        .turns
        .iter()
        .map(|t| t.tokens.input_tokens + t.tokens.output_tokens)
        .sum();
    let agents: u64 = (s.turns.iter().flat_map(|t| &t.agents))
        .map(|a| a.tokens.input_tokens + a.tokens.output_tokens)
        .sum();
    let pool = store.db().pool();
    let invoked: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(u.input_tokens + u.output_tokens), 0) FROM invocations i
         JOIN invocation_usage u ON u.invocation_id = i.id WHERE i.session_id = ?1",
    )
    .bind(sid.as_str())
    .fetch_one(pool)
    .await?;
    let pins: Vec<i64> = sqlx::query_scalar(
        "SELECT round FROM dashboard_points WHERE session_id = ?1 ORDER BY round",
    )
    .bind(sid.as_str())
    .fetch_all(pool)
    .await?;
    Ok(json!({"turns": turns, "agents": agents, "invoked": [invoked.0, invoked.1], "pins": pins}))
}

/// The session once its driver is gone, as the driver left it (polled at most 60 s). Its status
/// alone does not say that it ended: between two steps, and while a round starts, its turns give
/// a `Paused` with no reason (one done, the next pending) while the driver goes on to the next
/// step (`edit_session_logged`), and a poll that lands there must not stop.
async fn driven_out(d: &RunningDaemon, sid: &SessionId) -> TestResult<Value> {
    let mut s = Value::Null;
    for _ in 0..3000 {
        // Read before the session: with no driver left, the read holds the driver's last write.
        let driving = d.state().session_drivers.driving(sid);
        s = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null)
            .await?
            .1;
        if !driving {
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(format!("the session was still driven after 60 s: {s}").into())
}

fn assert_one_line(round: &Value) {
    let summary = &round["row"]["summary"];
    assert!(
        summary["outputs"].as_u64() > Some(0) && summary["output_bytes"].as_u64() > Some(0),
        "{round}"
    );
    assert_eq!(
        (
            &round["folder"],
            &round["run_folders"],
            &round["checkpoints"]
        ),
        (&json!(false), &json!(0), &json!(0)),
        "{round}"
    );
    assert!(round["runs"].as_u64() > Some(0), "{round}");
    let events = round["events"].as_object().cloned().unwrap_or_default();
    assert_eq!(
        events.keys().map(String::as_str).collect::<Vec<_>>(),
        ["session.usage_recorded"],
        "{round}"
    );
}

fn assert_whole(round: &Value) {
    assert!(round["row"]["summary"].is_null(), "{round}");
    assert_eq!(
        (&round["folder"], &round["run_folders"]),
        (&json!(true), &round["runs"]),
        "{round}"
    );
    assert!(round["checkpoints"].as_u64() > Some(0), "{round}");
    let events = round["events"].as_object().cloned().unwrap_or_default();
    assert!(events.contains_key("session.step_run_started"), "{round}");
}

#[tokio::test]
async fn old_rounds_keep_one_line_and_the_kept_rounds_stay_whole() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root).await?;
    let (status, body) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({"kept_rounds": 2}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let req = json!({"project_id": project["id"], "flow_id": "flw_rounds", "title": "r", "brief": "ROUNDS_INPUT",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = SessionId::new(body["id"].as_str().ok_or("no id")?);
    let s = driven_out(&d, &sid).await?;
    assert_eq!(
        serde_json::from_value::<SessionStatus>(s["status"].clone())?,
        SessionStatus::Completed,
        "{s}"
    );
    let store = store(&d, &root).await?;
    let data = root.join("data");

    // Rounds 1 and 2 keep their line, their pins' points and their usage; 3 and 4 are whole.
    let left = rounds_left(&d, &store, &sid).await?;
    assert_eq!(left.len(), 4);
    left.iter().take(2).for_each(assert_one_line);
    left.iter().skip(2).for_each(assert_whole);
    // The line counts what the steps returned, as the turns showed it: one output for each of
    // the two steps, and the bytes of those outputs.
    let (_, shown) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}"),
        Value::Null,
    )
    .await?;
    let shown: Session = serde_json::from_value(shown)?;
    for round in left.iter().take(2) {
        let row = &round["row"];
        let within = |at: i64| {
            Some(at) >= row["started_at_utc_ms"].as_i64()
                && Some(at) <= row["ended_at_utc_ms"].as_i64()
        };
        let outputs: Vec<&str> = (shown.turns.iter().flat_map(|t| &t.outputs))
            .filter(|o| within(o.created_at_utc_ms))
            .map(|o| o.summary.as_str())
            .collect();
        let bytes: usize = outputs.iter().map(|o| o.len()).sum();
        assert_eq!(outputs.len(), 2, "{round} {outputs:?}");
        assert_eq!(
            row["summary"],
            json!({"outputs": 2, "output_bytes": bytes}),
            "{round}"
        );
    }
    let before = usage(&d, &store, &sid).await?;
    assert_eq!(before["pins"], json!([1, 2, 3, 4]), "{before}");
    assert_eq!(before["invoked"][0], json!(12), "{before}");
    let marks: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM events WHERE session_id = ?1 AND kind IN ('session.round_started', 'session.round_ended')",
    )
    .bind(sid.as_str())
    .fetch_all(store.db().pool())
    .await?;
    assert_eq!(marks.len(), 8);

    // Running it twice changes nothing, and a GET never compacts: with 1 kept round, round 3
    // stays whole while the session and its rounds are read.
    assert_eq!(
        compact_old_rounds(&store, Some(&data), &sid, 4).await?,
        None
    );
    assert_eq!(rounds_left(&d, &store, &sid).await?, left);
    let (status, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({"kept_rounds": 1}),
    )
    .await?;
    // At least 2 rounds are kept through the API; a settings file written before that rule may
    // still say 1.
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let file = data.join("settings.json");
    let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    saved["kept_rounds"] = json!(1);
    std::fs::write(&file, saved.to_string())?;
    for uri in [
        format!("/api/sessions/{sid}"),
        format!("/api/sessions/{sid}/rounds"),
        "/api/sessions".to_owned(),
    ] {
        assert_eq!(
            send(&d, Method::GET, &uri, Value::Null).await?.0,
            StatusCode::OK,
            "{uri}"
        );
    }
    assert_eq!(rounds_left(&d, &store, &sid).await?, left);

    // With 1 kept round, the round before the latest still stays whole: a break rule reads
    // `previous.*` from it (H8 review R1).
    assert_eq!(
        compact_old_rounds(&store, Some(&data), &sid, 4).await?,
        None
    );
    assert_eq!(rounds_left(&d, &store, &sid).await?, left);
    // When round 5 starts, a compaction of round 3 that stopped after removing its folder is
    // finished in full, with the same line; the usage and the pins' points are the same after it.
    let three = store
        .paths()
        .session_round_dir(&sid, std::num::NonZeroU32::new(3).ok_or("3")?)
        .ok_or("no folder")?;
    std::fs::remove_dir_all(three)?;
    compact_old_rounds(&store, Some(&data), &sid, 5).await?;
    let after = rounds_left(&d, &store, &sid).await?;
    after.iter().take(3).for_each(assert_one_line);
    assert_whole(after.get(3).ok_or("no round 4")?);
    let outputs = |r: Option<&Value>| r.map(|r| r["row"]["summary"]["outputs"].clone());
    assert_eq!(outputs(after.get(2)), outputs(after.get(1)));
    assert_eq!(&after[..2], &left[..2]);
    assert_eq!(usage(&d, &store, &sid).await?, before);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_stored_kept_rounds_of_1_reads_as_2_and_refuses_no_other_write() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, _) = boot(&root).await?;
    // A settings file written while the app still accepted 1.
    let file = root.join("data").join("settings.json");
    let mut saved: Value = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(&text)?,
        Err(_) => json!({}),
    };
    saved["kept_rounds"] = json!(1);
    std::fs::write(&file, saved.to_string())?;
    let (status, read) = send(&d, Method::GET, "/api/settings", Value::Null).await?;
    assert_eq!(
        (status, read["kept_rounds"].clone()),
        (StatusCode::OK, json!(2))
    );
    let other = json!({"keep_awake_while_running": true});
    let (status, body) = send(&d, Method::PATCH, "/api/settings", other).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["kept_rounds"], 2, "{body}");
    d.shutdown().await;
    Ok(())
}
