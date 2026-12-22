#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Replay safety over a fake CLI (a shell script that writes down the run key it is handed,
//! never a real CLI): every node of a session's unit runs under its run key, the same for every
//! try of the work and another once the work was delivered and asked for again, and its row
//! records the key and the hash of what it was handed. A run outside a session has neither.
//! The rows of one scope are read back, succeeded only and newest first, from a read-only store.

mod support;

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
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
    AgentProfile, Blake3Hash, CliProviderDetector, FlowConfigFile, FlowEngineBackend, FlowGraph,
    FlowId, FlowValue, HarnessDetection, HarnessId, LoginState, NodeExecutionSnapshot, NodeId,
    NodeRunStatus, PortId, QuotaStatus, RunId, RunKeyScope, RunStatus, Session, SessionCheckpoint,
    SessionId, TokenUsage, TurnId, TurnStatus, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::{TurnRoundFlowEngine, replay_keys::handoff_hash};
use serde_json::{Value, json};
use tempfile::TempDir;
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

/// Polls `uri` until `done` holds for its body.
async fn wait_for(
    d: &RunningDaemon,
    uri: &str,
    done: impl Fn(&Value) -> bool,
) -> TestResult<Value> {
    let mut body = Value::Null;
    for _ in 0..300 {
        body = send(d, Method::GET, uri, Value::Null).await?.1;
        if done(&body) {
            return Ok(body);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("{uri} never got there: {body}").into())
}

/// The id of an open gate of `sid` other than `not`.
async fn wait_gate(d: &RunningDaemon, sid: &SessionId, not: Option<&Value>) -> TestResult<Value> {
    let open = |items: &Value| {
        (items.as_array().into_iter().flatten()).find_map(|i| {
            let gate = &i["gate"]["gate_id"];
            (i["session_id"] == json!(sid) && gate.is_string() && Some(gate) != not)
                .then(|| gate.clone())
        })
    };
    let items = wait_for(d, "/api/attention", |items| open(items).is_some()).await?;
    open(&items).ok_or_else(|| "no gate opened".into())
}

/// A daemon whose Hermes is a script that writes down the run key it is handed (`none`
/// without one) and its arguments, and fails its first keyed call; one step `ship` whose
/// output the person approves; its project on `ws`.
async fn boot(data: &Path, ws: &Path, bin: &Path) -> TestResult<(RunningDaemon, Value)> {
    let (cli, keys, args) = (
        bin.join("hermes"),
        bin.join("keys.log"),
        bin.join("args.log"),
    );
    let failed_once = bin.join("failed_once");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"${{PROMETHEON_RUN_KEY:-none}}\" >> '{}'\nprintf '%s\\n' \"$*\" >> '{}'\n\
         if [ -n \"${{PROMETHEON_RUN_KEY:-}}\" ] && [ ! -e '{f}' ]; then : > '{f}'; echo broken; exit 1; fi\necho done\n",
        keys.display(),
        args.display(),
        f = failed_once.display(),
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
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_ok", "project_id": null, "name": "agt_ok", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_keys", "name": "keys", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "ship", "order_index": 1, "title": "ship", "description": "", "output_kind": "Any",
            "gate": {"kind": "approve_output"}}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_ship", "label": "n_ship", "agent_id": "agt_ok", "turn_id": "ship", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_ship", "from_node": "start", "from_port": "out", "to_node": "n_ship",
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (st, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (st, project) = send(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(st, StatusCode::CREATED, "{project}");
    Ok((d, project["id"].clone()))
}

/// What `n_ship` holds in its row of `run` (it runs once): its key, its hash and its status.
type Row = (Option<String>, Option<String>, String);

async fn row(db: &WorkspaceDb, run: &RunId) -> TestResult<Row> {
    let sql = "SELECT run_key, handoff_hash, status FROM node_runs
               WHERE run_id = ?1 AND node_id = 'n_ship' AND iteration = 1";
    Ok(sqlx::query_as(sql)
        .bind(run.as_str())
        .fetch_one(db.pool())
        .await?)
}

/// The files under `dir` that hold `text`.
fn files_holding(dir: &Path, text: &str) -> Vec<PathBuf> {
    let (mut found, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(next) = dirs.pop() {
        for path in std::fs::read_dir(next)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
        {
            let bytes = if path.is_dir() {
                None
            } else {
                std::fs::read(&path).ok()
            };
            match bytes {
                None => dirs.push(path),
                Some(b) if b.windows(text.len()).any(|w| w == text.as_bytes()) => found.push(path),
                Some(_) => {}
            }
        }
    }
    found
}

#[tokio::test]
async fn every_try_of_a_unit_runs_under_its_key_and_its_row_records_the_key_and_the_handoff()
-> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path(), bin.path()).await?;

    // A run outside a session: no key for the process, none on its row.
    let uri = "/api/flows/flw_keys/runs";
    let (st, started) = send(&d, Method::POST, uri, json!({"workspace_root": ws.path()})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{started}");
    let plain = RunId::new(started["run_id"].as_str().unwrap_or_default());
    let ended = |b: &Value| {
        matches!(
            b["summary"]["status"].as_str(),
            Some("Succeeded" | "Failed")
        )
    };
    let run = wait_for(&d, &format!("/api/runs/{plain}"), ended).await?;
    assert_eq!(run["summary"]["status"], json!(RunStatus::Succeeded));

    // The session's first try fails, its retry delivers, and the person sends it back.
    let req = json!({"project_id": project, "flow_id": "flw_keys", "title": "k", "brief": "Goal",
        "yolo_enabled": false, "turns": []});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let s: Session = serde_json::from_value(body)?;
    let failed = |b: &Value| b["turns"][0]["status"] == json!(TurnStatus::Failed);
    wait_for(&d, &format!("/api/sessions/{}", s.id), failed).await?;
    let turn = s.turns.first().ok_or("no turn")?.id.clone();
    let retry = format!("/api/sessions/{}/turns/{turn}/retry", s.id);
    assert_eq!(
        send(&d, Method::POST, &retry, Value::Null).await?.0,
        StatusCode::ACCEPTED
    );
    let first = wait_gate(&d, &s.id, None).await?;
    let gate = first.as_str().unwrap_or_default();
    let back =
        json!({"expected_version": 1, "decision": {"decision": "send_back", "note": "Again"}});
    let decide = format!("/api/sessions/{}/gates/{gate}/decide", s.id);
    assert_eq!(
        send(&d, Method::POST, &decide, back).await?.0,
        StatusCode::ACCEPTED
    );
    wait_gate(&d, &s.id, Some(&first)).await?;

    let paths = WorkspacePaths::of(ws.path());
    let db = WorkspaceDb::connect_readonly(&paths.store_db)
        .await?
        .ok_or("outdated store")?;
    let cps: Vec<SessionCheckpoint> = db.list_checkpoints(&s.id).await?;
    let runs: Vec<RunId> = cps.iter().filter_map(|c| c.run_id.clone()).collect();
    assert_eq!(
        cps.iter().map(|c| c.attempt.get()).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    let scope = |revision| -> TestResult<RunKeyScope> {
        Ok(RunKeyScope {
            session_id: s.id.clone(),
            round: 1,
            turn_id: TurnId::new(turn.as_str()),
            card_id: None,
            revision: NonZeroU32::new(revision).ok_or("revision 0")?,
        })
    };
    let node = NodeId::from("n_ship");
    let (k1, k2) = (
        scope(1)?.node_key(&node, 1).to_string(),
        scope(2)?.node_key(&node, 1).to_string(),
    );

    // Two tries of the unit print one key; the work asked again after it was delivered another.
    let printed = std::fs::read_to_string(bin.path().join("keys.log"))?;
    assert_eq!(printed.lines().collect::<Vec<_>>(), ["none", &k1, &k1, &k2]);
    // The key is in the process's environment only, never on its command line or in its prompt.
    let args = std::fs::read_to_string(bin.path().join("args.log"))?;
    assert!(!args.contains("n=n_ship"), "{args}");

    // The rows hold the key and the hash after their runs ended: the same handoff the same
    // hash, the person's words another; the hash covers the inputs and the words at their places.
    let inputs = BTreeMap::from([(PortId::from("prompt"), FlowValue::Text("start".to_owned()))]);
    let hash = |words: [&str; 4]| Some(handoff_hash(&inputs, &words).0);
    let asked = hash(["", "", "Goal", ""]);
    assert_ne!(asked, hash(["", "", "Another goal", ""]));
    let (succeeded, failed) = ("Succeeded".to_owned(), "Failed".to_owned());
    assert_eq!(row(&db, &plain).await?, (None, None, succeeded.clone()));
    let tries = [
        (Some(k1.clone()), asked.clone(), failed),
        (Some(k1.clone()), asked.clone(), succeeded.clone()),
        (Some(k2), hash(["", "Again", "Goal", ""]), succeeded),
    ];
    for (run, want) in runs.iter().zip(tries) {
        assert_eq!(row(&db, run).await?, want, "{run}");
    }
    // Read back by scope: the succeeded row only.
    let recorded = db.recorded_outputs(&scope(1)?).await?;
    let found: Vec<_> = recorded
        .iter()
        .map(|r| (r.run_key.as_str(), r.node.status))
        .collect();
    assert_eq!(found, [(k1.as_str(), NodeRunStatus::Succeeded)]);
    // Nothing of it in the app's data folder (`state.db`, definition files).
    assert_eq!(files_holding(data.path(), &k1), Vec::<PathBuf>::new());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn recorded_outputs_are_the_succeeded_rows_of_one_scope_newest_first() -> TestResult {
    let ws = TempDir::new()?;
    let paths = WorkspacePaths::of(ws.path());
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let scope = |revision| -> TestResult<RunKeyScope> {
        Ok(RunKeyScope {
            session_id: SessionId::new("ses_1"),
            round: 1,
            turn_id: TurnId::new("trn_1"),
            card_id: None,
            revision: NonZeroU32::new(revision).ok_or("revision 0")?,
        })
    };
    let flow = FlowGraph {
        id: FlowId::from("flw_1"),
        name: String::new(),
        description: String::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        ui_meta: None,
    };
    let node = NodeId::from("writer");
    // (run, its start time, the revision of its key, how its node ended): written in this order,
    // so the order read back is the runs' start times, not the order of writing.
    let rows = [
        ("run_new", 2, 1, NodeRunStatus::Succeeded),
        ("run_old", 1, 1, NodeRunStatus::Succeeded),
        ("run_same_time", 2, 1, NodeRunStatus::Succeeded),
        ("run_failed", 3, 1, NodeRunStatus::Failed),
        ("run_asked_again", 4, 2, NodeRunStatus::Succeeded),
    ];
    for (run, started, revision, status) in rows {
        let run_id = RunId::new(run);
        db.insert_run(&run_id, &flow, RunStatus::Succeeded, started)
            .await?;
        let key = scope(revision)?.node_key(&node, 1);
        db.record_run_key(&run_id, &node, 1, &key, &Blake3Hash::new("h"))
            .await?;
        // The run's own write after the record keeps the two columns.
        let outputs = BTreeMap::from([(PortId::from("out"), FlowValue::Text(run.to_owned()))]);
        let snapshot = NodeExecutionSnapshot {
            node_id: node.clone(),
            status,
            iteration: 1,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::default(),
            break_reason: None,
            outputs,
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        db.upsert_node_run(&run_id, &snapshot).await?;
    }
    let read = WorkspaceDb::connect_readonly(&paths.store_db)
        .await?
        .ok_or("outdated store")?;
    let recorded = read.recorded_outputs(&scope(1)?).await?;
    let order: Vec<_> = (recorded.iter())
        .map(|r| r.node.outputs.get(&PortId::from("out")).cloned())
        .collect();
    let text = |s: &str| Some(FlowValue::Text(s.to_owned()));
    assert_eq!(
        order,
        [text("run_same_time"), text("run_new"), text("run_old")]
    );
    assert!(recorded.iter().all(|r| r.handoff_hash.as_str() == "h"));
    Ok(())
}
