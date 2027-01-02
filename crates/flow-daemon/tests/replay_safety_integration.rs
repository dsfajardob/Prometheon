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
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentProfile, Blake3Hash, CardExecutionState, CliProviderDetector, EventStore,
    FlowConfigFile, FlowEngineBackend, FlowGraph, FlowId, FlowValue, GateDecision,
    GateDecisionRecord, GateId, HarnessDetection, HarnessId, LoginState, NewEvent,
    NodeExecutionSnapshot, NodeId, NodeRunStatus, PortId, QuotaStatus, RunId, RunKeyScope,
    RunStatus, Session, SessionCheckpoint, SessionEvent, SessionId, TokenUsage, TurnId, TurnStatus,
    WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, WorkspaceLookup, WorkspaceStore,
    agent_configs::persist_global_agent_profile_file_first, error::DaemonError,
    start_daemon_with_detector,
};
use flow_engine::{TurnRoundFlowEngine, replay_keys::handoff_hash};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The files every call of the fake CLI copies out as it starts ([`Chain::found`]).
const COPIED: [&str; 3] = ["notes.txt", "crlf.txt", "latin1.txt"];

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
        (items["items"].as_array().into_iter().flatten()).find_map(|i| {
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
    // hash, the person's words another; the hash covers the inputs and the words at their places
    // (the last one, the commit the nodes start from, is empty in a folder without Git).
    let inputs = BTreeMap::from([(PortId::from("prompt"), FlowValue::Text("start".to_owned()))]);
    let hash = |words: [&str; 5]| Some(handoff_hash(&inputs, &words).0);
    let asked = hash(["", "", "Goal", "", ""]);
    assert_ne!(asked, hash(["", "", "Another goal", "", ""]));
    assert_ne!(asked, hash(["", "", "Goal", "", "c0ffee"]));
    let (succeeded, failed) = ("Succeeded".to_owned(), "Failed".to_owned());
    assert_eq!(row(&db, &plain).await?, (None, None, succeeded.clone()));
    let tries = [
        (Some(k1.clone()), asked.clone(), failed),
        (Some(k1.clone()), asked.clone(), succeeded.clone()),
        (Some(k2), hash(["", "Again", "Goal", "", ""]), succeeded),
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
    // so the order read back is the order of writing, also when a clock set back gave a later
    // run an earlier start time (`run_old`).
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
        [text("run_same_time"), text("run_old"), text("run_new")]
    );
    assert!(recorded.iter().all(|r| r.handoff_hash.as_str() == "h"));
    Ok(())
}

// ---- KEYS-03B: a retried step goes on from its finished nodes --------------------------------

/// A session of `flw_go_on` on a Git workspace, and what its fake CLI wrote down.
struct Chain {
    d: RunningDaemon,
    s: Session,
    ws: TempDir,
    bin: TempDir,
    _data: TempDir,
}

/// `git -C dir args` with the sandbox Git config: its output, or why it failed.
fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox git config")?;
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {args:?} failed: {err}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

impl Chain {
    /// A daemon whose Hermes is a script that appends the run key it is handed to
    /// `<node>.calls` (one line a call), sleeps once when `<node>.slow` exists, and fails while
    /// `<node>.fail` holds a number above 0 (counting it down); a Git workspace; the flow
    /// `flw_go_on` of one step `work` whose output the person approves: the workspace Input and
    /// Start feed `n_a`, then `n_b`, the review node `n_r` (when `review`) and `n_c` in a chain,
    /// each handing on its text and its workspace; a session of it, launched.
    async fn launch(review: bool, fails: &[(&str, u32)], slow: Option<&str>) -> TestResult<Self> {
        Self::launch_writing(review, fails, slow, &[], &[]).await
    }

    /// [`Self::launch`] in a repository whose first commit holds the files `base`, where each
    /// node of `writes` appends its text to `try.txt` in its folder on its first call (before it
    /// fails, when it fails), or with a text that starts with `#!` runs it there as a script.
    /// Every call writes down what `try.txt` held when it started (`<node>.seen`, `none` without
    /// it), the bytes of each of [`COPIED`] it found (`<node>.<file>`) and its prompt
    /// (`<node>.args`).
    async fn launch_writing(
        review: bool,
        fails: &[(&str, u32)],
        slow: Option<&str>,
        writes: &[(&str, &str)],
        base: &[(&str, &[u8])],
    ) -> TestResult<Self> {
        Self::launch_shaped(Shape::Chain { review }, fails, slow, writes, base).await
    }

    /// A session of the flow `flw_go_on` shaped as `shape`, launched as [`Self::launch_writing`]
    /// says; a node whose text in `writes` starts with `#each` runs it on every call instead, as
    /// part of the CLI's script (so it can end the call: `exit 1` fails it), knowing its call
    /// count as `$i`.
    async fn launch_shaped(
        shape: Shape,
        fails: &[(&str, u32)],
        slow: Option<&str>,
        writes: &[(&str, &str)],
        base: &[(&str, &[u8])],
    ) -> TestResult<Self> {
        let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        git(ws.path(), &["init", "-q"])?;
        if !base.is_empty() {
            // A first commit without them, for a test to name a start the files do not fit.
            git(ws.path(), &["commit", "-q", "--allow-empty", "-m", "root"])?;
        }
        for (path, bytes) in base {
            std::fs::write(ws.path().join(path), bytes)?;
        }
        git(ws.path(), &["add", "-A"])?;
        git(ws.path(), &["commit", "-q", "--allow-empty", "-m", "init"])?;
        for (node, times) in fails {
            std::fs::write(bin.path().join(format!("{node}.fail")), times.to_string())?;
        }
        if let Some(node) = slow {
            std::fs::write(bin.path().join(format!("{node}.slow")), "")?;
        }
        for (node, text) in writes {
            let kind = if text.starts_with("#each") {
                "each.sh"
            } else if text.starts_with("#!") {
                "write.sh"
            } else {
                "write"
            };
            std::fs::write(bin.path().join(format!("{node}.{kind}")), text)?;
        }
        let copied = COPIED.join(" ");
        let cli = bin.path().join("hermes");
        let script = format!(
            "#!/bin/sh\nb='{}'\nk=\"${{PROMETHEON_RUN_KEY:-none}}\"\nn=\"${{k##*/n=}}\"\nn=\"${{n%%/*}}\"\n\
             printf '%s\\n' \"$k\" >> \"$b/$n.calls\"\n\
             (cat try.txt 2>/dev/null || echo none) | tr '\\n' ' ' >> \"$b/$n.seen\"; echo >> \"$b/$n.seen\"\n\
             printf '%s\\n' \"$*\" >> \"$b/$n.args\"\n\
             for a in \"$@\"; do case \"$a\" in *'Read it from the file '*) cat \"${{a##*Read it from the file }}\" >> \"$b/$n.args\";; esac; done\n\
             for f in {copied}; do if [ -f \"$f\" ]; then cat \"$f\" >> \"$b/$n.$f\"; fi; done\n\
             if [ -e \"$b/$n.each.sh\" ]; then i=$(wc -l < \"$b/$n.calls\" | tr -d ' '); . \"$b/$n.each.sh\"; fi\n\
             if [ -e \"$b/$n.write\" ]; then cat \"$b/$n.write\" >> try.txt; rm -f \"$b/$n.write\"; fi\n\
             if [ -e \"$b/$n.write.sh\" ]; then sh \"$b/$n.write.sh\"; rm -f \"$b/$n.write.sh\"; fi\n\
             if [ -e \"$b/$n.slow\" ]; then rm -f \"$b/$n.slow\"; sleep 30 & echo $! > \"$b/pid\"; wait; fi\n\
             c=$(cat \"$b/$n.fail\" 2>/dev/null || echo 0)\n\
             if [ \"$c\" -gt 0 ]; then echo $((c - 1)) > \"$b/$n.fail\"; echo broken; exit 1; fi\necho done\n",
            bin.path().display()
        );
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        let config = DaemonConfig {
            data_dir: data.path().to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let detector = Arc::new(FakeHermes(cli));
        let d = start_daemon_with_detector(support::accepted(config), detector).await?;
        let nodes: Vec<&str> = match shape {
            Shape::Chain { review } => ["n_a", "n_b", "n_r", "n_c"]
                .into_iter()
                .filter(|n| review || *n != "n_r")
                .collect(),
            Shape::Loop => vec!["n_b", "n_k", "n_c"],
        };
        let registry = d.state().harness_registry.as_ref();
        for &node in &nodes {
            let aid = format!("agt_{node}");
            let agent: AgentProfile = serde_json::from_value(json!({
                "id": aid, "project_id": null, "name": aid, "role": "worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                    "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
                "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
                "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
            }))?;
            persist_global_agent_profile_file_first(
                &d.state().db,
                data.path(),
                &agent,
                registry,
                false,
                None,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        }
        let (links, agents, loops) = match shape {
            Shape::Chain { .. } => {
                let (links, agents) = chain_links(&nodes);
                (links, agents, json!([]))
            }
            Shape::Loop => loop_links(),
        };
        let workspace = json!({"Workspace": {"repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD", "diff_asset": null}});
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_go_on", "name": "go on", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Any",
                "gate": {"kind": "approve_output"}}],
            "inputs": [{"node_id": "ws", "label": "Workspace", "media_kind": "Workspace", "value": workspace,
                "turn_id": null, "position": {"x": 0, "y": 1}}],
            "loops": loops, "agents": agents, "connections": links,
        }))?;
        Self::launched(flow, d, ws, bin, data).await
    }

    /// The session of `flow` (posted as `flw_go_on`) on the project of `ws`, launched.
    async fn launched(
        flow: FlowConfigFile,
        d: RunningDaemon,
        ws: TempDir,
        bin: TempDir,
        data: TempDir,
    ) -> TestResult<Self> {
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        let (st, body) = send(&d, Method::POST, "/api/flows", graph).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");
        let project = json!({"name": "P", "description": "", "root_path": ws.path()});
        let (st, project) = send(&d, Method::POST, "/api/projects", project).await?;
        assert_eq!(st, StatusCode::CREATED, "{project}");
        let req = json!({"project_id": project["id"], "flow_id": "flw_go_on", "title": "g", "brief": "Goal",
            "yolo_enabled": false, "turns": [], "max_rounds": 1});
        let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");
        let s = serde_json::from_value(body)?;
        Ok(Self {
            d,
            s,
            ws,
            bin,
            _data: data,
        })
    }

    /// The bytes of `file` each call of `node` found when it started, one after the other.
    fn found(&self, node: &str, file: &str) -> Vec<u8> {
        std::fs::read(self.bin.path().join(format!("{node}.{file}"))).unwrap_or_default()
    }

    /// What `try.txt` held when each call of `node` started (`none`: no such file), in order.
    fn seen(&self, node: &str) -> Vec<String> {
        let log = std::fs::read_to_string(self.bin.path().join(format!("{node}.seen")));
        log.unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_owned())
            .collect()
    }

    /// Every prompt `node` was handed, as one text.
    fn prompts(&self, node: &str) -> String {
        let log = std::fs::read_to_string(self.bin.path().join(format!("{node}.args")));
        log.unwrap_or_default()
    }

    /// The run keys `node`'s calls were handed, in order.
    fn calls(&self, node: &str) -> Vec<String> {
        let log = std::fs::read_to_string(self.bin.path().join(format!("{node}.calls")));
        log.unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// `node` fails its next `times` calls.
    fn fail(&self, node: &str, times: u32) -> TestResult {
        let file = self.bin.path().join(format!("{node}.fail"));
        Ok(std::fs::write(file, times.to_string())?)
    }

    /// The key text of `node` in the step's work asked for the `revision`th time.
    fn key(&self, revision: u32, node: &str) -> TestResult<String> {
        let turn = self.s.turns.first().ok_or("no turn")?.id.clone();
        let scope = RunKeyScope {
            session_id: self.s.id.clone(),
            round: 1,
            turn_id: turn,
            card_id: None,
            revision: NonZeroU32::new(revision).ok_or("revision 0")?,
        };
        Ok(scope.node_key(&NodeId::from(node), 1).to_string())
    }

    async fn store(&self) -> TestResult<Arc<WorkspaceStore>> {
        match self.d.state().workspaces.lookup(self.ws.path()).await? {
            WorkspaceLookup::Open(store) => Ok(store),
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Err("the workspace is not open".into()),
        }
    }

    /// Waits until the step's turn is `status` (`"Failed"`, `"WaitingForYou"`, …).
    async fn turn_is(&self, status: &str) -> TestResult<Value> {
        let uri = format!("/api/sessions/{}", self.s.id);
        wait_for(&self.d, &uri, |b| b["turns"][0]["status"] == json!(status)).await
    }

    /// Whether the step's failure, once `node`'s, says Try again keeps the files its try wrote.
    async fn keeps_files(&self, node: &str) -> TestResult<bool> {
        let uri = format!("/api/sessions/{}", self.s.id);
        let failed = |b: &Value| b["turns"][0]["failure"]["node_id"] == json!(node);
        let body = wait_for(&self.d, &uri, failed).await?;
        Ok(body["turns"][0]["failure"]["keeps_files"] == json!(true))
    }

    /// What the step's turn said, in order.
    async fn notes(&self) -> TestResult<Vec<String>> {
        let uri = format!("/api/sessions/{}", self.s.id);
        let body = send(&self.d, Method::GET, &uri, Value::Null).await?.1;
        let items = body["turns"][0]["activity"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        Ok(items
            .iter()
            .filter_map(|i| i["text"].as_str().map(str::to_owned))
            .collect())
    }

    /// Waits until attempt `attempt` of the step's turn is the latest checkpoint and `Failed`,
    /// and the turn itself is `Failed`.
    async fn failed(&self, attempt: u32) -> TestResult {
        let turn = self.s.turns.first().ok_or("no turn")?.id.clone();
        let store = self.store().await?;
        let mut ended = false;
        for _ in 0..300 {
            let cps = store.db().list_checkpoints(&self.s.id).await?;
            let latest = cps
                .iter()
                .filter(|c| c.turn_id == turn)
                .max_by_key(|c| c.attempt);
            if latest.is_some_and(|c| {
                c.attempt.get() == attempt && c.state == CardExecutionState::Failed
            }) {
                ended = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !ended {
            return Err(format!("attempt {attempt} never ended Failed").into());
        }
        self.turn_is("Failed").await?;
        Ok(())
    }

    /// Attempt `attempt` of the step's turn failed: Retry turn.
    async fn retry(&self, attempt: u32) -> TestResult {
        self.failed(attempt).await?;
        let turn = &self.s.turns.first().ok_or("no turn")?.id;
        let uri = format!("/api/sessions/{}/turns/{turn}/retry", self.s.id);
        let (st, body) = send(&self.d, Method::POST, &uri, Value::Null).await?;
        assert_eq!(st, StatusCode::ACCEPTED, "{body}");
        Ok(())
    }

    /// The next gate of the session that opened and is not in `seen` (it is added there).
    async fn gate(&self, seen: &mut Vec<Value>) -> TestResult<Value> {
        let sid = json!(self.s.id);
        let open = |items: &Value| {
            (items["items"].as_array().into_iter().flatten()).find_map(|i| {
                let gate = &i["gate"];
                let id = &gate["gate_id"];
                (i["session_id"] == sid && id.is_string() && !seen.contains(id))
                    .then(|| gate.clone())
            })
        };
        let items = wait_for(&self.d, "/api/attention", |items| open(items).is_some()).await?;
        let gate = open(&items).ok_or("no gate opened")?;
        seen.push(gate["gate_id"].clone());
        Ok(gate)
    }

    /// Decides `gate` as the person does.
    async fn decide(&self, gate: &Value, decision: Value) -> TestResult {
        let id = gate["gate_id"].as_str().unwrap_or_default();
        let uri = format!("/api/sessions/{}/gates/{id}/decide", self.s.id);
        let body = json!({"expected_version": 1, "decision": decision});
        let (st, answer) = send(&self.d, Method::POST, &uri, body).await?;
        assert_eq!(st, StatusCode::ACCEPTED, "{answer}");
        Ok(())
    }

    /// Writes the session's brief as the store holds it.
    async fn set_brief(&self, brief: &str) -> TestResult {
        let db = self.store().await?.db().clone();
        for _ in 0..50 {
            let mut s = db
                .get_session(&self.s.id, None)
                .await?
                .ok_or("no session")?;
            let read = s.updated_at_utc_ms;
            s.brief = brief.to_owned();
            match db.update_session(&s, read).await {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => return Err("session vanished".into()),
                Err(DaemonError::Conflict { .. }) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => return Err(err.into()),
            }
        }
        Err("the brief was never written".into())
    }
}

/// What [`Chain`] runs.
#[derive(Clone, Copy)]
enum Shape {
    /// `n_a`, `n_b`, the review node `n_r` (when `review`) and `n_c` one after the other.
    Chain { review: bool },
    /// The builder `n_b` and the checker `n_k` in the loop `rounds` (up to three rounds, until
    /// `n_k` approves), then `n_c` on the loop's work.
    Loop,
}

/// An edge of `kind` from `from` to `to` (node, port).
fn link(id: &str, from: (&str, &str), to: (&str, &str), kind: &str) -> Value {
    json!({"id": id, "from_node": from.0, "from_port": from.1, "to_node": to.0, "to_port": to.1,
        "kind": kind, "interaction": "OutputHandoff"})
}

/// The links and agents of [`Shape::Chain`] over `nodes`: Start and the workspace feed the
/// first, each hands its text and its workspace to the next.
fn chain_links(nodes: &[&str]) -> (Vec<Value>, Vec<Value>) {
    let mut links = vec![
        link("e_start", ("start", "out"), (nodes[0], "prompt"), "Forward"),
        link("e_ws", ("ws", "out"), (nodes[0], "workspace"), "Forward"),
    ];
    let mut agents = Vec::new();
    for (i, &node) in nodes.iter().enumerate() {
        let mut agent = json!({"node_id": node, "label": node, "agent_id": format!("agt_{node}"), "turn_id": "work",
            "position": {"x": i + 1, "y": 0}});
        if node == "n_r" {
            agent["gate_role"] = json!("HumanReview");
        }
        agents.push(agent);
        if let Some(&prev) = i.checked_sub(1).and_then(|p| nodes.get(p)) {
            let text = format!("e_{node}_text");
            links.push(link(&text, (prev, "text"), (node, "prompt"), "Forward"));
            let ws = format!("e_{node}_ws");
            links.push(link(
                &ws,
                (prev, "workspace"),
                (node, "workspace"),
                "Forward",
            ));
        }
    }
    (links, agents)
}

/// The links, agents and loop of [`Shape::Loop`] (shaped like the shipped Small fix's rounds).
fn loop_links() -> (Vec<Value>, Vec<Value>, Value) {
    let links = vec![
        link("e_start", ("start", "out"), ("n_b", "prompt"), "Forward"),
        link("e_ws", ("ws", "out"), ("n_b", "workspace"), "Forward"),
        link("e_in", ("start", "out"), ("rounds", "in"), "Forward"),
        link(
            "e_cont",
            ("rounds", "continue"),
            ("n_b", "feedback"),
            "Forward",
        ),
        link("e_k_text", ("n_b", "text"), ("n_k", "prompt"), "Forward"),
        link(
            "e_k_ws",
            ("n_b", "workspace"),
            ("n_k", "workspace"),
            "Forward",
        ),
        link(
            "e_back",
            ("n_k", "text"),
            ("rounds", "feedback"),
            "LoopBack",
        ),
        link("e_exit", ("rounds", "exit"), ("n_c", "feedback"), "Forward"),
        link(
            "e_c_ws",
            ("n_k", "workspace"),
            ("n_c", "workspace"),
            "Forward",
        ),
    ];
    let agent = |node: &str, x: u32, parent: Option<&str>| {
        json!({"node_id": node, "label": node, "agent_id": format!("agt_{node}"), "turn_id": "work",
            "parent_loop_id": parent, "position": {"x": x, "y": 0}})
    };
    let agents = vec![
        agent("n_b", 1, Some("rounds")),
        agent("n_k", 2, Some("rounds")),
        agent("n_c", 3, None),
    ];
    let policy = json!({"max_iterations": 3, "max_duration_ms": null, "max_loop_tokens": null, "max_run_tokens": null,
        "break_on_quota_warning": false, "until_data": [], "exit_when": "approved == true"});
    let loops = json!([{"node_id": "rounds", "label": "rounds", "turn_id": "work", "member_node_ids": ["n_b", "n_k"],
        "policy": policy, "position": {"x": 2, "y": 1}}]);
    (links, agents, loops)
}

const KEPT: &str = "Kept the finished work of";

fn kept(names: &str) -> String {
    format!("{KEPT} {names}. Only what was left runs again.")
}

#[tokio::test]
async fn a_retried_step_runs_only_what_was_left_until_it_is_asked_again() -> TestResult {
    let c = Chain::launch(true, &[("n_b", 2), ("n_c", 1)], None).await?;
    let mut seen = Vec::new();
    // Try 1: n_a finishes, n_b fails. Try 2 takes n_a from its record; n_b fails again.
    c.retry(1).await?;
    c.retry(2).await?;
    // Try 3 still takes what try 1 recorded; n_b delivers, the person approves at n_r, n_c fails.
    let review = c.gate(&mut seen).await?;
    assert_eq!(review["node_id"], json!("n_r"));
    c.decide(&review, json!({"decision": "approve"})).await?;
    c.retry(3).await?;
    // Try 4 takes n_a and n_b; the review node asks the person again, then n_c delivers.
    let again = c.gate(&mut seen).await?;
    assert_eq!(again["node_id"], json!("n_r"), "the person is asked again");
    c.decide(&again, json!({"decision": "approve"})).await?;
    let step = c.gate(&mut seen).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    let one = |node| c.key(1, node);
    // Each node ran under one key; the recorded ones zero more times, the failed ones again.
    assert_eq!(c.calls("n_a"), [one("n_a")?]);
    assert_eq!(c.calls("n_b"), [one("n_b")?, one("n_b")?, one("n_b")?]);
    assert_eq!(c.calls("n_r"), [one("n_r")?, one("n_r")?]);
    assert_eq!(c.calls("n_c"), [one("n_c")?, one("n_c")?]);
    let said: Vec<String> = (c.notes().await?.into_iter())
        .filter(|n| n.starts_with(KEPT))
        .collect();
    assert_eq!(said, [kept("n_a"), kept("n_a"), kept("n_a, n_b")]);

    // A Revise (sent back with a note) is new work: everything runs again under revision 2.
    c.decide(&step, json!({"decision": "send_back", "note": "Again"}))
        .await?;
    let review = c.gate(&mut seen).await?;
    assert_eq!(review["node_id"], json!("n_r"));
    c.decide(&review, json!({"decision": "approve"})).await?;
    c.gate(&mut seen).await?;
    let two = |node| c.key(2, node);
    assert_eq!(c.calls("n_a"), [one("n_a")?, two("n_a")?]);
    assert_eq!(c.calls("n_b").last(), Some(&two("n_b")?));
    assert_eq!(c.calls("n_b").len(), 4);
    assert_eq!(c.calls("n_c").len(), 3);
    let said = c.notes().await?.into_iter().filter(|n| n.starts_with(KEPT));
    assert_eq!(said.count(), 3, "nothing was kept for the revision");
    c.d.shutdown().await;
    Ok(())
}

/// UIFIX wave 6, decision 2: Try again keeps a failed agent's files. `n_b` writes `try.txt`
/// and fails; its Try again starts with the file in its folder, is told so in one sentence,
/// and hands it on (`n_c` works on it). `n_c` then fails having written nothing: its Try again
/// runs as before, told nothing.
#[tokio::test]
async fn try_again_continues_from_the_files_the_failed_try_wrote() -> TestResult {
    const LINE: &str = "You continue from your earlier try";
    let fails = [("n_b", 1), ("n_c", 1)];
    let c = Chain::launch_writing(false, &fails, None, &[("n_b", "first")], &[]).await?;
    assert!(
        c.keeps_files("n_b").await?,
        "its failure says its files are kept"
    );
    c.retry(1).await?;
    assert!(
        !c.keeps_files("n_c").await?,
        "a try that wrote nothing keeps nothing"
    );
    c.retry(2).await?;
    let step = c.gate(&mut Vec::new()).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    assert_eq!(c.seen("n_b"), ["none", "first"], "the retry sees the file");
    assert_eq!(
        c.seen("n_c"),
        ["first", "first"],
        "the retry's work keeps it"
    );
    let b = c.prompts("n_b");
    assert_eq!(b.matches(LINE).count(), 1, "told once, on its retry: {b}");
    assert!(
        !c.prompts("n_c").contains(LINE),
        "a try that wrote nothing tells nothing"
    );
    let said: Vec<String> = (c.notes().await?.into_iter())
        .filter(|n| n.contains("continues from the files"))
        .collect();
    assert_eq!(said, ["n_b continues from the files its earlier try wrote"]);
    c.d.shutdown().await;
    Ok(())
}

/// Review of decision 2: the failed try's files come back byte for byte, whatever they hold:
/// a change whose last hunk ends in a blank context line, a CRLF file and a file that is not
/// UTF-8 (Latin-1).
#[tokio::test]
async fn try_again_brings_back_the_failed_try_s_files_byte_for_byte() -> TestResult {
    const NOTES: &[u8] = b"one\ntwo\nthree\nfour\n\n";
    const CHANGED: &[u8] = b"one\nTWO\nthree\nfour\n\n";
    const CRLF: &[u8] = b"a\r\nb\r\n";
    const LATIN1: &[u8] = b"caf\xe9\n";
    let script = "#!/bin/sh\nprintf 'one\\nTWO\\nthree\\nfour\\n\\n' > notes.txt\n\
                  printf 'a\\r\\nb\\r\\n' > crlf.txt\nprintf 'caf\\351\\n' > latin1.txt\n";
    let writes = [("n_b", script)];
    let base = [("notes.txt", NOTES)];
    let c = Chain::launch_writing(false, &[("n_b", 1)], None, &writes, &base).await?;
    c.retry(1).await?;
    let step = c.gate(&mut Vec::new()).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    // Its first call found the file as committed, its retry the failed try's bytes.
    assert_eq!(c.found("n_b", "notes.txt"), [NOTES, CHANGED].concat());
    assert_eq!(c.found("n_b", "crlf.txt"), CRLF);
    assert_eq!(c.found("n_b", "latin1.txt"), LATIN1);
    // And the retry's work hands them on unchanged.
    let found = ["notes.txt", "crlf.txt", "latin1.txt"].map(|f| c.found("n_c", f));
    assert_eq!(found, [CHANGED, CRLF, LATIN1].map(<[u8]>::to_vec));
    c.d.shutdown().await;
    Ok(())
}

/// Decision 2, loops too: a builder inside a loop keeps its failed try's files. `n_b` writes in
/// round 1, `n_k` sends it back, and in round 2 `n_b` writes a CRLF file and fails. Its Try
/// again starts the loop again from round 1 with every file its failed try had, byte for byte,
/// and its brief says so; its next round starts from that round's work (the files are not put
/// there twice), and the loop's work hands them on to `n_c`.
#[tokio::test]
async fn a_builder_inside_a_loop_continues_from_the_files_of_its_failed_round() -> TestResult {
    const CRLF: &[u8] = b"a\r\nb\r\n";
    const LINE: &str = "were put in your folder when this loop started again from round 1";
    let builder = "#each\nprintf 'r%s\\n' \"$i\" >> try.txt\n\
                   if [ \"$i\" = 2 ]; then printf 'a\\r\\nb\\r\\n' > crlf.txt; echo broken; exit 1; fi\n";
    let checker = "#each\nif [ \"$i\" -ge 3 ]; then echo approved; else printf 'rejected\\nfix it\\n'; fi\nexit 0\n";
    let writes = [("n_b", builder), ("n_k", checker)];
    let c = Chain::launch_shaped(Shape::Loop, &[], None, &writes, &[]).await?;
    assert!(
        c.keeps_files("n_b").await?,
        "its failure says Try again continues from its files"
    );
    c.retry(1).await?;
    let step = c.gate(&mut Vec::new()).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    // Rounds 1 and 2 (failed), then the retry's round 1 with both rounds' files, and its
    // round 2 from its round 1's work.
    assert_eq!(c.seen("n_b"), ["none", "r1", "r1 r2", "r1 r2 r3"]);
    assert_eq!(c.found("n_b", "crlf.txt"), [CRLF, CRLF].concat());
    assert_eq!(c.seen("n_c"), ["r1 r2 r3 r4"], "the loop's work keeps them");
    assert_eq!(c.found("n_c", "crlf.txt"), CRLF);
    let b = c.prompts("n_b");
    assert_eq!(b.matches(LINE).count(), 2, "both rounds of its retry: {b}");
    let said: Vec<String> = (c.notes().await?.into_iter())
        .filter(|n| n.contains("continues from the files"))
        .collect();
    assert_eq!(
        said,
        ["n_b continues from the files its earlier try wrote; its loop starts again from round 1"]
    );
    c.d.shutdown().await;
    Ok(())
}

/// Decision 2, loops too, review: a reviewer is handed the builder's work each round, so what
/// its failed try left holds the builder's round too; it carries nothing (dev's behaviour) and
/// its Try again reaches the gate, the loop starting again from round 1 as before.
#[tokio::test]
async fn a_reviewer_inside_a_loop_that_fails_in_round_2_retries_as_before() -> TestResult {
    let builder = "#each\nprintf 'r%s\\n' \"$i\" >> try.txt\n";
    let checker = "#each\nprintf 'review %s\\n' \"$i\" >> review.md\n\
                   case \"$i\" in 1) printf 'rejected\\nfix it\\n'; exit 0;; 2) echo broken; exit 1;; esac\n\
                   echo approved\nexit 0\n";
    let writes = [("n_b", builder), ("n_k", checker)];
    let c = Chain::launch_shaped(Shape::Loop, &[], None, &writes, &[]).await?;
    assert!(
        !c.keeps_files("n_k").await?,
        "a reviewer's try holds the builder's round: nothing is promised"
    );
    c.retry(1).await?;
    let step = c.gate(&mut Vec::new()).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    assert_eq!(
        c.seen("n_b"),
        ["none", "r1", "none"],
        "the loop starts again"
    );
    assert_eq!(c.seen("n_c"), ["r3"]);
    let k = c.prompts("n_k");
    assert!(!k.contains("You continue from your earlier try"), "{k}");
    let notes = c.notes().await?;
    assert!(
        !notes.iter().any(|n| n.contains("continues from the files")),
        "{notes:?}"
    );
    c.d.shutdown().await;
    Ok(())
}

/// Review of decision 2: a saved try whose files no longer fit the retry's folder fails that
/// start in plain words, and is spent: the next Try again starts the agent from the beginning,
/// as it was told.
#[tokio::test]
async fn a_saved_try_that_no_longer_fits_is_spent_and_the_next_try_again_starts_clean() -> TestResult
{
    const NOTES: &[u8] = b"one\n";
    let script = "#!/bin/sh\nprintf 'TWO\\n' > notes.txt\n";
    let writes = [("n_b", script)];
    let base = [("notes.txt", NOTES)];
    let c = Chain::launch_writing(false, &[("n_b", 1)], None, &writes, &base).await?;
    c.failed(1).await?;
    // Its saved try now reads as made from a start without the file: it no longer fits.
    let ws = c.ws.path();
    let refs = git(ws, &["for-each-ref", "--format=%(refname)", "refs/flows/"])?;
    let from = (refs.lines())
        .find(|r| r.ends_with("/n_b/failed_1_from"))
        .ok_or_else(|| format!("no saved try: {refs}"))?;
    let root = git(ws, &["rev-list", "--max-parents=0", "HEAD"])?;
    git(ws, &["update-ref", from, &root])?;
    c.retry(1).await?;
    c.failed(2).await?;
    let uri = format!("/api/sessions/{}", c.s.id);
    let said = |b: &Value| {
        b["turns"][0]["failure"]
            .to_string()
            .contains("no longer fit")
    };
    wait_for(&c.d, &uri, said).await?;
    c.retry(2).await?;
    let step = c.gate(&mut Vec::new()).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    // Its first call and the clean one each found the file as committed.
    assert_eq!(c.found("n_b", "notes.txt"), [NOTES, NOTES].concat());
    let b = c.prompts("n_b");
    assert!(!b.contains("You continue from your earlier try"), "{b}");
    c.d.shutdown().await;
    Ok(())
}

/// Decision 2, loops too: a loop's member whose failed try wrote nothing keeps nothing, and its
/// Try again runs as before, told nothing.
#[tokio::test]
async fn a_loop_member_whose_failed_try_wrote_nothing_retries_as_before() -> TestResult {
    let checker = "#each\necho approved\nexit 0\n";
    let writes = [("n_k", checker)];
    let c = Chain::launch_shaped(Shape::Loop, &[("n_b", 1)], None, &writes, &[]).await?;
    assert!(
        !c.keeps_files("n_b").await?,
        "a try that wrote nothing keeps nothing"
    );
    c.retry(1).await?;
    let step = c.gate(&mut Vec::new()).await?;
    assert_eq!(step["kind"], json!("approve_output"), "{step}");
    assert_eq!(c.seen("n_b"), ["none", "none"]);
    let b = c.prompts("n_b");
    assert!(!b.contains("You continue from your earlier try"), "{b}");
    let notes = c.notes().await?;
    assert!(
        !notes.iter().any(|n| n.contains("continues from the files")),
        "{notes:?}"
    );
    c.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_send_back_at_a_review_node_with_an_empty_note_runs_its_revision_whole() -> TestResult {
    let c = Chain::launch(true, &[], None).await?;
    let mut seen = Vec::new();
    let review = c.gate(&mut seen).await?;
    assert_eq!(review["node_id"], json!("n_r"));
    // Sent back with an empty note (a route refuses one without draft comments; the store takes
    // it as a card gate with drafts would): the words and the revision stay as they were.
    c.fail("n_a", 1)?;
    let store = c.store().await?;
    let gate_id = GateId::new(review["gate_id"].as_str().unwrap_or_default());
    let decision = GateDecision::SendBack {
        note: String::new(),
    };
    let record = GateDecisionRecord {
        gate_id: gate_id.clone(),
        session_id: c.s.id.clone(),
        version: NonZeroU32::MIN,
        decision: decision.clone(),
        by: Actor::User,
        decided_at_utc_ms: flow_contracts::now_utc_ms(),
    };
    assert!(store.db().decide_gate(&record, &[]).await?.is_none());
    let turn_id = c.s.turns.first().map(|t| t.id.clone());
    let event = SessionEvent::GateResolved {
        gate_id,
        decision,
        by: Actor::User,
        turn_id,
        version: Some(NonZeroU32::MIN),
    };
    let events = store.db().event_store();
    events
        .append(NewEvent::session(c.s.id.clone(), None, event))
        .await?;
    let runs = Arc::clone(&c.d.state().run_manager);
    (c.d.state().session_drivers)
        .ensure(Arc::clone(&store), runs, c.s.id.clone())
        .await;
    // The step runs again whole: n_a runs (and fails on attempt 2), nothing is taken from before.
    c.retry(2).await?;
    // Nor by a plain retry later in that revision: n_a's newest success is from before it.
    let review = c.gate(&mut seen).await?;
    assert_eq!(review["node_id"], json!("n_r"));
    c.decide(&review, json!({"decision": "approve"})).await?;
    c.gate(&mut seen).await?;
    let one = |node| c.key(1, node);
    assert_eq!(c.calls("n_a"), [one("n_a")?, one("n_a")?, one("n_a")?]);
    assert_eq!(c.calls("n_b"), [one("n_b")?, one("n_b")?]);
    assert_eq!(c.calls("n_c"), [one("n_c")?]);
    assert!(!c.notes().await?.iter().any(|n| n.starts_with(KEPT)));
    c.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_changed_brief_or_a_lost_commit_runs_the_nodes_it_reaches_again() -> TestResult {
    let c = Chain::launch(false, &[("n_b", 3)], None).await?;
    // Try 1: n_a finishes, n_b fails. The session's brief changes: try 2 runs n_a again.
    c.failed(1).await?;
    c.set_brief("Another goal").await?;
    c.retry(1).await?;
    c.failed(2).await?;
    assert_eq!(c.calls("n_a").len(), 2, "a changed brief is a miss");
    // The commit n_a's newest record hands on is gone from the repository: try 3 runs it again.
    let store = c.store().await?;
    let cps = store.db().list_checkpoints(&c.s.id).await?;
    let second = cps.iter().find(|cp| cp.attempt.get() == 2);
    let run = second
        .and_then(|cp| cp.run_id.clone())
        .ok_or("no second run")?;
    let details = store.db().get_run_details(&run).await?.ok_or("no run")?;
    let a = details.nodes.iter().find(|n| n.node_id.as_str() == "n_a");
    let Some(FlowValue::Workspace(snap)) = a
        .and_then(|n| n.outputs.get(&PortId::from("workspace")))
        .cloned()
    else {
        return Err("n_a handed on no workspace".into());
    };
    let ws = c.ws.path();
    let ws_canon = std::fs::canonicalize(ws)?;
    for line in git(ws, &["worktree", "list", "--porcelain"])?.lines() {
        if let Some(wt) = line.strip_prefix("worktree ")
            && std::fs::canonicalize(wt).ok().as_ref() != Some(&ws_canon)
        {
            let _ = git(ws, &["worktree", "remove", "--force", wt]);
        }
    }
    git(ws, &["worktree", "prune"])?;
    let default_ref = git(ws, &["symbolic-ref", "HEAD"])?;
    for name in git(ws, &["for-each-ref", "--format=%(refname)"])?.lines() {
        if !name.is_empty() && name != default_ref {
            git(ws, &["update-ref", "-d", name])?;
        }
    }
    git(
        ws,
        &[
            "reflog",
            "expire",
            "--expire=now",
            "--expire-unreachable=now",
            "--all",
        ],
    )?;
    git(ws, &["gc", "-q", "--prune=now"])?;
    let mut lost_sha = snap.commit_sha.clone();
    if git(ws, &["cat-file", "-e", &format!("{lost_sha}^{{commit}}")]).is_ok() {
        lost_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_owned();
        let mut node = a.ok_or("no n_a")?.clone();
        let mut gone = snap;
        gone.commit_sha.clone_from(&lost_sha);
        node.outputs
            .insert(PortId::from("workspace"), FlowValue::Workspace(gone));
        store.db().upsert_node_run(&run, &node).await?;
    }
    assert!(
        git(ws, &["cat-file", "-e", &format!("{lost_sha}^{{commit}}")]).is_err(),
        "the commit is gone"
    );
    c.retry(2).await?;
    c.failed(3).await?;
    assert_eq!(c.calls("n_a").len(), 3, "a lost commit is a miss");
    // Try 4 takes n_a from try 3; n_b delivers, then n_c.
    c.retry(3).await?;
    c.gate(&mut Vec::new()).await?;
    assert_eq!(
        [
            c.calls("n_a").len(),
            c.calls("n_b").len(),
            c.calls("n_c").len()
        ],
        [3, 4, 1]
    );
    let said: Vec<_> = (c.notes().await?.into_iter())
        .filter(|n| n.starts_with(KEPT))
        .collect();
    assert_eq!(said, [kept("n_a")]);
    c.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_stopped_attempt_picks_up_from_its_whole_checkpoint_as_before() -> TestResult {
    let c = Chain::launch(false, &[], Some("n_b")).await?;
    let pid = c.bin.path().join("pid");
    let mut held = false;
    for _ in 0..300 {
        if std::fs::read_to_string(&pid).is_ok_and(|p| !p.trim().is_empty()) {
            held = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(held, "n_b never entered its slow sleep");
    let uri = format!("/api/sessions/{}/stop-now", c.s.id);
    let (st, body) = send(&c.d, Method::POST, &uri, json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let session = format!("/api/sessions/{}", c.s.id);
    wait_for(&c.d, &session, |b| {
        b["status"] == json!("Paused") && !c.d.state().session_drivers.driving(&c.s.id)
    })
    .await?;
    // The brief changes while it is paused: the cut attempt's finished node is seeded all the
    // same, as before (a plan over the records would miss it).
    c.set_brief("Another goal").await?;
    let uri = format!("/api/sessions/{}/resume", c.s.id);
    let (st, body) = send(&c.d, Method::POST, &uri, json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    c.gate(&mut Vec::new()).await?;
    assert_eq!(
        [
            c.calls("n_a").len(),
            c.calls("n_b").len(),
            c.calls("n_c").len()
        ],
        [1, 2, 1]
    );
    assert!(!c.notes().await?.iter().any(|n| n.starts_with(KEPT)));
    c.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn with_its_records_unreadable_a_retry_runs_the_whole_step() -> TestResult {
    let c = Chain::launch(false, &[("n_b", 1)], None).await?;
    c.failed(1).await?;
    let store = c.store().await?;
    for sql in [
        "DROP INDEX idx_node_runs_run_key",
        "ALTER TABLE node_runs DROP COLUMN handoff_hash",
    ] {
        sqlx::query(sql).execute(store.db().pool()).await?;
    }
    c.retry(1).await?;
    c.gate(&mut Vec::new()).await?;
    assert_eq!(
        [
            c.calls("n_a").len(),
            c.calls("n_b").len(),
            c.calls("n_c").len()
        ],
        [2, 2, 1]
    );
    assert!(!c.notes().await?.iter().any(|n| n.starts_with(KEPT)));
    c.d.shutdown().await;
    Ok(())
}
