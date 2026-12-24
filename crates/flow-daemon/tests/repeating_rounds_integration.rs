#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A session repeats its rounds and keeps a record of each (ROUND-03), over the fake CLI
//! `tests/fixtures/fake-rounds-team.mjs`, which answers only from what it was handed: its prompt
//! and its run key. The flow `flw_rounds` has two steps: `one` runs `a`, `two` runs `b` then
//! `c`; Start hands the session's input to `a` and `b`, and a Next round edge hands `c`'s value
//! to `a`. The flow repeats 3 rounds. The wait between two rounds, Start now and Stop are
//! ROUND-03B's.

mod support;

use std::{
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
    CardExecutionState, CliProviderDetector, EventFilter, EventPayload, EventStore, FlowConfigFile,
    FlowEngineBackend, HarnessDetection, HarnessId, LoginState, Session, SessionEvent,
    SessionStatus, TurnStatus, now_utc_ms, session_runtime::PauseReason,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, WorkspaceStore, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeTeam(PathBuf);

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

struct Rig {
    d: RunningDaemon,
    root: PathBuf,
    project: Value,
}

async fn daemon(root: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let fake = FakeTeam(root.join("claude"));
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(fake)).await?)
}

impl Rig {
    /// The daemon over `<root>/ws` (not a Git repository) and the flow; `extra` adds to the
    /// main prompt of a node.
    async fn boot(root: &Path, extra: &[(&str, String)]) -> TestResult<Self> {
        Self::boot_with(root, extra, Value::Null).await
    }

    /// [`Self::boot`] with `gate` on the step `two`.
    async fn boot_with(root: &Path, extra: &[(&str, String)], gate: Value) -> TestResult<Self> {
        let more = |node: &str| {
            let mine = extra.iter().filter(|(n, _)| n == &node);
            mine.map(|(_, e)| e.as_str()).collect::<Vec<_>>().join("\n")
        };
        let any = json!({"kind": "any"});
        let team = [("a", "one"), ("b", "two"), ("c", "two")]
            .map(|(node, step)| (node, step, any.clone(), more(node)));
        let steps = json!([{"id": "one", "order_index": 1, "title": "one", "description": ""},
            {"id": "two", "order_index": 2, "title": "two", "description": "", "gate": gate}]);
        let links = [
            ("start.out", "a.prompt", "OutputHandoff"),
            ("start.out", "b.prompt", "OutputHandoff"),
            ("b.text", "c.prompt", "OutputHandoff"),
            ("c.text", "a.feedback", "NextRound"),
        ];
        let repeat = json!({"mode": {"kind": "rounds", "count": 3}});
        Self::boot_flow(root, &team, steps, &links, repeat).await
    }

    /// The daemon over `<root>/ws` and the flow `flw_rounds` of `team` (node, step, output
    /// contract, what its prompt adds), `steps`, `links` (`node.port` to `node.port`, how) and
    /// `repeat`. A node a `feedback` link reaches is handed it in its prompt.
    async fn boot_flow(
        root: &Path,
        team: &[(&str, &str, Value, String)],
        steps: Value,
        links: &[(&str, &str, &str)],
        repeat: Value,
    ) -> TestResult<Self> {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        let fake = std::fs::canonicalize(fake.join("fake-rounds-team.mjs"))?;
        let cli = root.join("claude");
        let script = format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display());
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        std::fs::create_dir_all(root.join("ws"))?;
        let d = daemon(root).await?;
        let req = json!({"name": "P", "description": "", "root_path": root.join("ws")});
        let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
        let mut agents = Vec::new();
        for (i, (node, step, contract, more)) in team.iter().enumerate() {
            let log = root.join("calls.log");
            let fed = links.iter().any(|l| l.1 == format!("{node}.feedback"));
            let feedback = if fed { "\n{{feedback}}" } else { "" };
            let prompt = format!(
                "{{{{prompt}}}}{feedback}\nLOG_CALLS {}\n{more}",
                log.display()
            );
            let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
            let profile = json!({"project_id": null, "name": format!("Round {node}"), "role": "Worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-opus-4-6", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
                "output_contract": contract, "budgets": {"timeout_secs": 90, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
            let (status, body) = send(&d, Method::POST, "/api/agents", profile).await?;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "position": {"x": i + 1, "y": 0}}));
        }
        let connections: Vec<Value> = (links.iter())
            .map(|(from, to, interaction)| {
                let (from, to) = (from.split_once('.'), to.split_once('.'));
                let ((fn_, fp), (tn, tp)) = (from.unwrap_or_default(), to.unwrap_or_default());
                json!({"id": format!("{fn_}-{tn}"), "from_node": fn_, "from_port": fp, "to_node": tn,
                    "to_port": tp, "kind": "Forward", "interaction": interaction})
            })
            .collect();
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_rounds", "name": "rounds", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": steps, "agents": agents, "inputs": [], "loops": [],
            "connections": connections, "repeat": repeat,
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let root = root.to_path_buf();
        Ok(Self { d, root, project })
    }

    /// Starts a session of `flow_id` (`flw_rounds` unless `more` says) with the fields of `more`.
    async fn start(&self, more: Value) -> TestResult<(StatusCode, Value)> {
        let mut req = json!({"project_id": self.project["id"], "flow_id": "flw_rounds", "title": "r",
            "brief": "ROUNDS_INPUT", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
        if let (Some(req), Some(more)) = (req.as_object_mut(), more.as_object()) {
            req.extend(more.clone());
        }
        send(&self.d, Method::POST, "/api/sessions", req).await
    }

    async fn get(&self, uri: &str) -> TestResult<Value> {
        Ok(send(&self.d, Method::GET, uri, Value::Null).await?.1)
    }

    /// Polls the session (at most 60 s) until `done` holds.
    async fn wait(&self, sid: &str, done: impl Fn(&Session) -> bool) -> TestResult<Session> {
        let mut last = Value::Null;
        for _ in 0..600 {
            last = self.get(&format!("/api/sessions/{sid}")).await?;
            if let Ok(s) = serde_json::from_value::<Session>(last.clone())
                && done(&s)
            {
                return Ok(s);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("the session never got there: {last}").into())
    }

    async fn store(&self) -> TestResult<Arc<WorkspaceStore>> {
        match self
            .d
            .state()
            .workspaces
            .lookup(&self.root.join("ws"))
            .await?
        {
            WorkspaceLookup::Open(store) => Ok(store),
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Err("the workspace is not open".into()),
        }
    }

    async fn events(&self, s: &Session) -> TestResult<Vec<SessionEvent>> {
        let filter = EventFilter {
            session_id: Some(s.id.clone()),
            run_id: None,
        };
        let store = self.store().await?;
        let all = store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        Ok(all
            .into_iter()
            .filter_map(|e| match e.payload {
                EventPayload::Session(event) => Some(event),
                EventPayload::Run(_) => None,
            })
            .collect())
    }

    /// What node `node` answered in round `round`.
    async fn value(&self, s: &Session, node: &str, round: u32) -> TestResult<String> {
        let store = self.store().await?;
        let db = store.db();
        for cp in db.list_checkpoints(&s.id).await? {
            let Some(run_id) = cp
                .run_id
                .filter(|_| cp.round == Some(round) && cp.state == CardExecutionState::Succeeded)
            else {
                continue;
            };
            let details = db.get_run_details(&run_id).await?.ok_or("no run")?;
            if let Some(n) = details.nodes.iter().find(|n| n.node_id.as_str() == node) {
                return Ok(serde_json::to_string(&n.outputs)?);
            }
        }
        Err(format!("{node} answered nothing in round {round}").into())
    }

    /// The calls of `node` in `round`, from the fake's log.
    fn calls(&self, node: &str, round: u32) -> usize {
        let log = std::fs::read_to_string(self.root.join("calls.log")).unwrap_or_default();
        let (n, r) = (format!("/n={node}/"), format!("/r={round}/"));
        log.lines()
            .filter(|l| l.contains(&n) && l.contains(&r))
            .count()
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

fn endings(rounds: &Value) -> Vec<Value> {
    let list = rounds["rounds"].as_array().cloned().unwrap_or_default();
    list.iter().map(|r| r["ending"].clone()).collect()
}

async fn wait_for_file(path: &Path) -> TestResult {
    for _ in 0..600 {
        if path.exists() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("{} never appeared", path.display()).into())
}

#[tokio::test]
async fn a_flow_that_repeats_runs_and_records_each_round_and_a_start_replaces_its_repeat()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[]).await?;
    // (the start's repeat, how it ends, its rounds, its stop)
    let until = json!({"mode": {"kind": "until_stopped", "max_rounds": 2}});
    let stop = json!({"cause": {"cause": "limit", "kind": "rounds"}, "reason": "Limit of 2 rounds reached."});
    let cases = [
        (None, SessionStatus::Completed, 3, Value::Null),
        (
            Some(json!({"mode": {"kind": "once"}})),
            SessionStatus::Completed,
            1,
            Value::Null,
        ),
        (Some(until), SessionStatus::StoppedAtLimit, 2, stop),
    ];
    for (repeat, status, n, stop) in cases {
        let (code, body) = rig.start(json!({"repeat": repeat})).await?;
        assert_eq!(code, StatusCode::CREATED, "{body}");
        let sid = body["id"].as_str().ok_or("no id")?;
        let s = rig.wait(sid, |s| s.status.is_ended_like()).await?;
        assert_eq!(s.status, status, "{repeat:?}");
        let events = rig.events(&s).await?;
        let started = (events.iter()).filter(|e| matches!(e, SessionEvent::RoundStarted { .. }));
        let ended = (events.iter()).filter(|e| matches!(e, SessionEvent::RoundEnded { .. }));
        assert_eq!((started.count(), ended.count()), (n, n), "{repeat:?}");
        let got = serde_json::to_value(&s.stop)?;
        assert_eq!(
            (&got["cause"], &got["reason"]),
            (&stop["cause"], &stop["reason"])
        );
        // The record of each round, read twice: the same answer, and the session unchanged.
        let uri = format!("/api/sessions/{sid}/rounds");
        let rounds = rig.get(&uri).await?;
        assert_eq!(endings(&rounds), vec![json!("completed"); n], "{rounds}");
        for r in rounds["rounds"].as_array().ok_or("no rounds")? {
            assert!(
                r["ended_at_utc_ms"].as_i64() >= r["started_at_utc_ms"].as_i64(),
                "{r}"
            );
            assert!(r["tokens"]["input_tokens"].as_u64() > Some(0), "{r}");
        }
        assert_eq!(rig.get(&uri).await?, rounds);
        let after: Session =
            serde_json::from_value(rig.get(&format!("/api/sessions/{sid}")).await?)?;
        assert_eq!(after.updated_at_utc_ms, s.updated_at_utc_ms);
        // Each round's first step is handed the input again and `c`'s value of the round before.
        for round in 1..=u32::try_from(n)? {
            let a = rig.value(&s, "a", round).await?;
            assert!(a.contains(&format!("a@{round}+in")), "{a}");
            let before = format!("c@{}", round.saturating_sub(1));
            assert_eq!(a.contains(&before), round > 1, "{a}");
        }
    }
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_start_with_a_repeat_it_cannot_run_is_refused_with_the_field_named() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[]).await?;
    let key = format!("{}{}", "sk-ant-api03-", "a1".repeat(16));
    let rule = json!([{"when": "a.verdict == \"fail\"", "ends": "round", "reason": key}]);
    let cases = [
        (json!({"max_rounds": 2}), "max_rounds"),
        (
            json!({"repeat": {"mode": {"kind": "rounds", "count": 10_001}}}),
            "repeat.mode",
        ),
        (
            json!({"repeat": {"mode": {"kind": "once"}, "rules": rule}}),
            "repeat.rules",
        ),
        (
            json!({"flow_id": "tpl_software_factory", "repeat": {"mode": {"kind": "rounds", "count": 2}}}),
            "repeat",
        ),
    ];
    for (req, field) in cases {
        let (code, body) = rig.start(req.clone()).await?;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{req}: {body}");
        let fields = body["fields"].as_array().cloned().unwrap_or_default();
        let named =
            (fields.iter()).any(|f| f["field"].as_str().is_some_and(|f| f.starts_with(field)));
        assert!(named, "{req}: {body}");
    }
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_start_check_names_the_rounds_and_the_agents_and_a_trigger_keeps_the_repeat()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[]).await?;
    let agents = "Each round runs a (ClaudeCode), b (ClaudeCode), c (ClaudeCode).";
    let until = json!({"mode": {"kind": "until_stopped", "max_rounds": 2}});
    // (the start's repeat, the warning): the flow's 3 rounds, the start's own number, once.
    let cases = [
        (
            Value::Null,
            Some(format!("This session runs up to 3 rounds. {agents}")),
        ),
        (
            until.clone(),
            Some(format!("This session runs up to 2 rounds. {agents}")),
        ),
        (json!({"mode": {"kind": "once"}}), None),
    ];
    for (repeat, expected) in cases {
        let req = json!({"project_id": rig.project["id"], "flow_id": "flw_rounds", "title": "r",
            "brief": "B", "yolo_enabled": false, "turns": [], "repeat": repeat});
        let (code, body) = send(&rig.d, Method::POST, "/api/sessions/preflight", req).await?;
        assert_eq!(code, StatusCode::OK, "{body}");
        let checks = body["report"]["checks"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let warnings: Vec<_> = (checks.iter())
            .filter(|c| c["id"] == "repeat_rounds")
            .collect();
        let summaries: Vec<_> = (warnings.iter()).map(|c| c["summary"].clone()).collect();
        let expected: Vec<Value> = expected.into_iter().map(Value::from).collect();
        assert_eq!(summaries, expected, "{body}");
        for w in warnings {
            assert_eq!(w["status"], "Warn", "{w}");
            assert!(!w.to_string().to_lowercase().contains("paid"), "{w}");
        }
        assert_eq!(body["report"]["can_launch"], true, "{body}");
    }
    // A trigger made from a session that repeats starts the same repeat, with its cap.
    let (code, body) = rig.start(json!({"repeat": until})).await?;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no id")?;
    rig.wait(sid, |s| s.status.is_ended_like()).await?;
    let ask = json!({"kind": {"kind": "local_call"}, "daily_ceiling": 1});
    let uri = format!("/api/sessions/{sid}/to-trigger");
    let (code, made) = send(&rig.d, Method::POST, &uri, ask).await?;
    assert_eq!(code, StatusCode::CREATED, "{made}");
    assert_eq!(made["launch"]["repeat"], until, "{made}");
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn with_go_on_a_failed_step_fails_its_round_and_the_next_round_runs() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[("c", "FAIL_IN_ROUND 2".to_owned())]).await?;
    let repeat = json!({"mode": {"kind": "rounds", "count": 3}, "on_failed_step": "go_on"});
    let (code, body) = rig.start(json!({"repeat": repeat})).await?;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    let s = rig
        .wait(body["id"].as_str().ok_or("no id")?, |s| {
            s.status.is_ended_like()
        })
        .await?;
    assert_eq!(s.status, SessionStatus::Completed);
    let rounds = rig.get(&format!("/api/sessions/{}/rounds", s.id)).await?;
    assert_eq!(
        endings(&rounds),
        [json!("completed"), json!("failed"), json!("completed")]
    );
    assert_eq!(rig.calls("c", 3), 1);
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_restart_in_round_two_pauses_and_the_resume_goes_on_in_round_two() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (hold_a, hold_c) = (root.join("hold_a"), root.join("hold_c"));
    std::fs::write(&hold_a, "")?;
    std::fs::write(&hold_c, "")?;
    let hold = |p: &Path| format!("HOLD_IN_ROUND 2 WHILE {}", p.display());
    let rig = Rig::boot(&root, &[("a", hold(&hold_a)), ("c", hold(&hold_c))]).await?;
    let (code, body) = rig.start(json!({})).await?;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no id")?.to_owned();
    // Round 2 started: the step that ran in round 1 is Pending again, the running one counts its
    // time from its start in round 2.
    wait_for_file(&root.join("hold_a.held")).await?;
    let s = rig.wait(&sid, |s| s.current_round == 2).await?;
    let rounds = rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
    let second = rounds["rounds"][1]["started_at_utc_ms"]
        .as_i64()
        .ok_or("no round 2")?;
    let turn = |title: &str| s.turns.iter().find(|t| t.title == title).ok_or("no turn");
    let (one, two) = (turn("one")?, turn("two")?);
    assert_eq!(
        (one.status, one.started_at_utc_ms >= Some(second)),
        (TurnStatus::Running, true)
    );
    assert_eq!(
        (two.status, two.started_at_utc_ms, two.duration_ms),
        (TurnStatus::Pending, None, 0)
    );
    std::fs::remove_file(&hold_a)?;
    // A restart while `c` works in round 2 pauses the session.
    wait_for_file(&root.join("hold_c.held")).await?;
    let Rig { d, root, project } = rig;
    d.shutdown().await;
    std::fs::remove_file(&hold_c)?;
    let rig = Rig {
        d: daemon(&root).await?,
        root,
        project,
    };
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::Paused)
        .await?;
    assert_eq!(s.pause_reason, Some(PauseReason::Restart));
    let (code, body) = send(
        &rig.d,
        Method::POST,
        &format!("/api/sessions/{sid}/resume"),
        json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
    assert_eq!(s.status, SessionStatus::Completed);
    // Round 2 went on: what had finished was taken from its records, `c` ran again.
    let calls: Vec<usize> = ["a", "b", "c"].iter().map(|n| rig.calls(n, 2)).collect();
    assert_eq!(calls, [1, 1, 2]);
    let rounds = rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
    assert_eq!(endings(&rounds), vec![json!("completed"); 3]);
    rig.d.shutdown().await;
    Ok(())
}

trait EndedLike {
    fn is_ended_like(&self) -> bool;
}

impl EndedLike for SessionStatus {
    /// Ended, or waiting for the person (a test that went wrong stops there).
    fn is_ended_like(&self) -> bool {
        matches!(
            self,
            SessionStatus::Completed
                | SessionStatus::StoppedAtLimit
                | SessionStatus::Stopped
                | SessionStatus::Cancelled
                | SessionStatus::NeedsYou
                | SessionStatus::Failed
        )
    }
}

/// A session of `rig` started with `repeat`; its id.
async fn started(rig: &Rig, repeat: Value) -> TestResult<String> {
    let (code, body) = rig.start(json!({"repeat": repeat})).await?;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    Ok(body["id"].as_str().ok_or("no id")?.to_owned())
}

/// POST `/api/sessions/{sid}/{what}`.
async fn post(rig: &Rig, sid: &str, what: &str, body: Value) -> TestResult<(StatusCode, Value)> {
    send(
        &rig.d,
        Method::POST,
        &format!("/api/sessions/{sid}/{what}"),
        body,
    )
    .await
}

/// When the next round of `s` is due.
fn due(s: &Session) -> Option<i64> {
    s.repeat_state.and_then(|r| r.next_round_at_utc_ms)
}

/// The rounds of `sid` once `n` of them ended (at most 10 s).
async fn ended_rounds(rig: &Rig, sid: &str, n: usize) -> TestResult<Value> {
    let mut rounds = Value::Null;
    for _ in 0..100 {
        rounds = rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
        if endings(&rounds).iter().filter(|e| e.is_string()).count() == n {
            return Ok(rounds);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("{n} rounds never ended: {rounds}").into())
}

/// When round `n` (from 1) of `rounds` started and ended.
fn times(rounds: &Value, n: usize) -> (Option<i64>, Option<i64>) {
    let r = &rounds["rounds"][n.saturating_sub(1)];
    (
        r["started_at_utc_ms"].as_i64(),
        r["ended_at_utc_ms"].as_i64(),
    )
}

#[tokio::test]
async fn the_next_round_waits_its_time_from_the_end_of_the_round_and_a_get_moves_nothing()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[]).await?;
    let repeat = json!({"mode": {"kind": "rounds", "count": 2}, "delay_secs": 2});
    let sid = started(&rig, repeat).await?;
    rig.wait(&sid, |s| s.status == SessionStatus::BetweenRounds)
        .await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let s: Session = serde_json::from_value(rig.get(&format!("/api/sessions/{sid}")).await?)?;
    let at = due(&s).ok_or("no time")?;
    let ended = times(&ended_rounds(&rig, &sid, 1).await?, 1)
        .1
        .ok_or("round 1 open")?;
    assert!((2000..2500).contains(&(at - ended)), "{at} {ended}");
    // Reads while it waits change nothing and start nothing.
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
        let again: Session =
            serde_json::from_value(rig.get(&format!("/api/sessions/{sid}")).await?)?;
        assert_eq!(
            (again.status, again.updated_at_utc_ms),
            (s.status, s.updated_at_utc_ms)
        );
    }
    let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
    assert_eq!((s.status, due(&s)), (SessionStatus::Completed, None));
    let second = times(&ended_rounds(&rig, &sid, 2).await?, 2).0;
    assert!(second >= Some(at), "{second:?} {at}");
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn start_now_starts_the_next_round_and_stop_after_this_round_lets_it_finish() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (hold_a, hold_b) = (root.join("hold_a"), root.join("hold_b"));
    let hold = |n: u32, p: &Path| format!("HOLD_IN_ROUND {n} WHILE {}", p.display());
    let rig = Rig::boot(&root, &[("a", hold(2, &hold_a)), ("b", hold(1, &hold_b))]).await?;
    std::fs::write(&hold_a, "")?;
    let repeat = json!({"mode": {"kind": "rounds", "count": 3}, "delay_secs": 600});
    let sid = started(&rig, repeat).await?;
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::BetweenRounds)
        .await?;
    let at = due(&s).ok_or("no time")?;
    let (code, body) = post(&rig, &sid, "rounds/start-now", Value::Null).await?;
    assert_eq!(
        (code, &body["id"]),
        (StatusCode::ACCEPTED, &json!(sid)),
        "{body}"
    );
    wait_for_file(&root.join("hold_a.held")).await?;
    let rounds = rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
    assert!(times(&rounds, 2).0 < Some(at), "{rounds}");
    // Round 2 runs: it is not between rounds, and a stop after it lets it finish.
    let (code, body) = post(&rig, &sid, "rounds/start-now", Value::Null).await?;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    let after = json!({"when": "after_round"});
    let (code, body) = post(&rig, &sid, "rounds/stop", after.clone()).await?;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["repeat_state"]["stop_after_round"], json!(2), "{body}");
    std::fs::remove_file(&hold_a)?;
    let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
    let stop = serde_json::to_value(s.stop)?;
    let by_you = json!({"cause": "user", "when": "after_round"});
    assert_eq!(
        (s.status, &stop["cause"], &stop["reason"], &stop["round"]),
        (
            SessionStatus::Stopped,
            &by_you,
            &json!("Stopped by you."),
            &json!(2)
        )
    );
    let rounds = ended_rounds(&rig, &sid, 2).await?;
    assert_eq!(endings(&rounds), vec![json!("completed"); 2]);
    assert_eq!((rig.calls("c", 2), rig.calls("a", 3)), (1, 0));
    // An ended session, then one that runs once: both refused.
    std::fs::remove_file(root.join("hold_b.held"))?;
    std::fs::write(&hold_b, "")?;
    let once = started(&rig, json!({"mode": {"kind": "once"}})).await?;
    wait_for_file(&root.join("hold_b.held")).await?;
    let now = json!({"when": "now"});
    let cases = [
        (
            &sid,
            "rounds/start-now",
            Value::Null,
            "This session is not between rounds.",
        ),
        (&sid, "rounds/stop", after.clone(), "The session has ended."),
        (
            &once,
            "rounds/start-now",
            Value::Null,
            "This session is not between rounds.",
        ),
        (&once, "rounds/stop", after, "This session does not repeat."),
        (&once, "rounds/stop", now, "This session does not repeat."),
    ];
    for (id, what, body, why) in cases {
        let (code, body) = post(&rig, id, what, body).await?;
        assert_eq!(code, StatusCode::CONFLICT, "{what}: {body}");
        assert!(body.to_string().contains(why), "{what}: {body}");
    }
    std::fs::remove_file(&hold_b)?;
    rig.wait(&once, |s| s.status.is_ended_like()).await?;
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stop_now_cuts_the_run_skips_the_steps_not_done_and_ends_stopped() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let hold_a = root.join("hold_a");
    std::fs::write(&hold_a, "")?;
    let held = format!("HOLD_IN_ROUND 2 WHILE {}", hold_a.display());
    let rig = Rig::boot(&root, &[("a", held)]).await?;
    let sid = started(&rig, json!({"mode": {"kind": "rounds", "count": 3}})).await?;
    wait_for_file(&root.join("hold_a.held")).await?;
    let (code, body) = post(&rig, &sid, "rounds/stop", json!({"when": "now"})).await?;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let skipped = |s: &Session| s.turns.iter().all(|t| t.status == TurnStatus::Skipped);
    let s = rig
        .wait(&sid, |s| s.status.is_ended_like() && skipped(s))
        .await?;
    // The fake still held when its run ended: it was cut.
    assert!(hold_a.exists());
    let stop = serde_json::to_value(s.stop)?;
    let by_you = json!({"cause": "user", "when": "now"});
    assert_eq!(
        (s.status, &stop["cause"], &stop["round"]),
        (SessionStatus::Stopped, &by_you, &json!(2))
    );
    let rounds = ended_rounds(&rig, &sid, 2).await?;
    assert_eq!(endings(&rounds), [json!("completed"), json!("stopped")]);
    assert_eq!(rig.calls("b", 2), 0);
    std::fs::remove_file(&hold_a)?;
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_pause_or_an_emergency_stop_between_rounds_holds_the_next_round() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[]).await?;
    let repeat = json!({"mode": {"kind": "rounds", "count": 3}, "delay_secs": 2});
    let sid = started(&rig, repeat).await?;
    // Paused and resumed before the time: the round waits the rest.
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::BetweenRounds)
        .await?;
    let at = due(&s).ok_or("no time")?;
    assert_eq!(
        post(&rig, &sid, "pause", json!({})).await?.0,
        StatusCode::ACCEPTED
    );
    rig.wait(&sid, |s| s.status == SessionStatus::Paused)
        .await?;
    assert_eq!(
        post(&rig, &sid, "resume", json!({})).await?.0,
        StatusCode::ACCEPTED
    );
    assert!(now_utc_ms() < at, "the resume came after the time");
    rig.wait(&sid, |s| s.current_round == 2).await?;
    let second = times(&rig.get(&format!("/api/sessions/{sid}/rounds")).await?, 2).0;
    assert!(second >= Some(at), "{second:?} {at}");
    // An emergency stop: no round starts when the time comes; a resume after it starts it.
    let between = |s: &Session| s.status == SessionStatus::BetweenRounds && s.current_round == 2;
    let at = due(&rig.wait(&sid, between).await?).ok_or("no time")?;
    send(&rig.d, Method::POST, "/api/emergency-stop", json!({})).await?;
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::Paused)
        .await?;
    assert_eq!(s.pause_reason, Some(PauseReason::EmergencyStop));
    let past = u64::try_from(at.saturating_sub(now_utc_ms()).max(0))?.saturating_add(300);
    tokio::time::sleep(Duration::from_millis(past)).await;
    let s: Session = serde_json::from_value(rig.get(&format!("/api/sessions/{sid}")).await?)?;
    assert_eq!(
        (s.status, s.current_round, rig.calls("a", 3)),
        (SessionStatus::Paused, 2, 0)
    );
    let resumed = now_utc_ms();
    assert_eq!(
        post(&rig, &sid, "resume", json!({})).await?.0,
        StatusCode::ACCEPTED
    );
    let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
    assert_eq!(s.status, SessionStatus::Completed);
    let third = times(&ended_rounds(&rig, &sid, 3).await?, 3)
        .0
        .ok_or("no round 3")?;
    assert!(third - resumed < 1500, "{third} {resumed}");
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_restart_between_rounds_pauses_and_the_resumed_wait_starts_the_round_when_due()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let rig = Rig::boot(&root, &[]).await?;
    let repeat = json!({"mode": {"kind": "rounds", "count": 2}, "delay_secs": 3});
    let sid = started(&rig, repeat).await?;
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::BetweenRounds)
        .await?;
    let at = due(&s).ok_or("no time")?;
    // The wait ends with the daemon; the next one finds the session paused for the restart.
    let Rig { d, root, project } = rig;
    d.shutdown().await;
    let rig = Rig {
        d: daemon(&root).await?,
        root,
        project,
    };
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::Paused)
        .await?;
    assert_eq!(
        (s.pause_reason.clone(), due(&s)),
        (Some(PauseReason::Restart), Some(at))
    );
    assert!(now_utc_ms() < at, "the restart took longer than the wait");
    assert_eq!(
        post(&rig, &sid, "resume", json!({})).await?.0,
        StatusCode::ACCEPTED
    );
    let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
    assert_eq!(s.status, SessionStatus::Completed);
    let second = times(&ended_rounds(&rig, &sid, 2).await?, 2).0;
    assert!(second >= Some(at), "{second:?} {at}");
    // Only the resumed wait started round 2: the first daemon's left nothing behind.
    assert_eq!(rig.calls("a", 2), 1);
    rig.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stop_here_at_a_gate_says_where_the_session_stopped() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let gate = json!({"kind": "pre_turn_wait_for_me"});
    let rig = Rig::boot_with(&root, &[], gate).await?;
    let sid = started(&rig, json!({"mode": {"kind": "rounds", "count": 2}})).await?;
    rig.wait(&sid, |s| s.status == SessionStatus::NeedsYou)
        .await?;
    let items = rig.get("/api/attention").await?;
    let item = (items["items"].as_array().into_iter().flatten())
        .find(|i| i["session_id"] == json!(sid) && i["gate"].is_object())
        .ok_or("no gate")?;
    let gate_id = item["gate"]["gate_id"].as_str().ok_or("no gate id")?;
    let stop = json!({"expected_version": 1, "decision": {"decision": "stop"}});
    let (code, body) = post(&rig, &sid, &format!("gates/{gate_id}/decide"), stop).await?;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let s = rig
        .wait(&sid, |s| s.status == SessionStatus::Stopped)
        .await?;
    let two = s.turns.iter().find(|t| t.title == "two").ok_or("no turn")?;
    let stop = serde_json::to_value(&s.stop)?;
    assert_eq!(
        (&stop["cause"], &stop["turn_id"], &stop["reason"]),
        (
            &json!({"cause": "gate"}),
            &json!(two.id),
            &json!("Stopped at 'two'.")
        )
    );
    rig.d.shutdown().await;
    Ok(())
}

/// The trading example (ROUND-03C): `analyst`, `risk` (a verdict) and `execution` (data with
/// `stocks` and `fill_price`) in three steps, the execution's answer handed to the next round's
/// analyst (which hands nothing on: a Next round edge may not close a cycle). It sells one of three units a round; risk rejects round 2. `risk_more` adds to risk's
/// prompt.
async fn trading(root: &Path, risk_more: &str) -> TestResult<Rig> {
    let answer = |r: u32, text: &str| format!("ANSWER_IN_ROUND {r} {text}");
    let pass = r#"{"verdict": "pass"}"#;
    let fail = r#"{"verdict": "fail", "findings": ["Price below the floor"]}"#;
    let risk = [(1, pass), (2, fail), (3, pass), (4, pass)].map(|(r, t)| answer(r, t));
    let sold = [(1, 2, 101), (3, 1, 103), (4, 0, 104)].map(|(r, stocks, price)| {
        let fill = json!({"stocks": stocks, "fill_price": price, "note": format!("fill@{price}")});
        answer(r, &fill.to_string())
    });
    let number = |name: &str| json!({"name": name, "field_type": "number"});
    let data = json!({"kind": "data", "json_schema": null, "fields": [number("stocks"), number("fill_price")]});
    let team = [
        ("analyst", "alpha", json!({"kind": "any"}), String::new()),
        (
            "risk",
            "judge",
            json!({"kind": "verdict"}),
            format!("{}\n{risk_more}", risk.join("\n")),
        ),
        ("execution", "order", data, sold.join("\n")),
    ];
    let step =
        |id: &str, n: u32| json!({"id": id, "order_index": n, "title": id, "description": ""});
    let steps = json!([step("alpha", 1), step("judge", 2), step("order", 3)]);
    let links = [
        ("start.out", "analyst.prompt", "OutputHandoff"),
        ("start.out", "risk.prompt", "OutputHandoff"),
        ("risk.text", "execution.prompt", "OutputHandoff"),
        ("execution.text", "analyst.feedback", "NextRound"),
    ];
    let repeat = json!({"mode": {"kind": "until_stopped", "max_rounds": 20}, "rules": [
        {"when": "risk.verdict == \"fail\"", "ends": "round", "reason": "Rejected: {risk.findings}"},
        {"when": "execution.stocks <= 0", "ends": "session", "reason": "Nothing left to sell."}]});
    Rig::boot_flow(root, &team, steps, &links, repeat).await
}

#[tokio::test]
async fn the_trading_rules_end_round_two_and_then_the_session_also_across_a_restart() -> TestResult
{
    // (the daemon stops right after risk's step of round 2 ended, before the rules were read)
    for restart in [false, true] {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let hold = root.join("hold_risk");
        let rig = trading(&root, &format!("HOLD_IN_ROUND 2 WHILE {}", hold.display())).await?;
        if restart {
            std::fs::write(&hold, "")?;
        }
        let sid = started(&rig, Value::Null).await?;
        let rig = if restart {
            wait_for_file(&root.join("hold_risk.held")).await?;
            let (code, body) = post(&rig, &sid, "pause", json!({})).await?;
            assert!(code.is_success(), "{body}");
            std::fs::remove_file(&hold)?;
            rig.wait(&sid, |s| s.status == SessionStatus::Paused)
                .await?;
            let Rig { d, root, project } = rig;
            d.shutdown().await;
            let rig = Rig {
                d: daemon(&root).await?,
                root,
                project,
            };
            rig.wait(&sid, |s| s.status == SessionStatus::Paused)
                .await?;
            let (code, body) = post(&rig, &sid, "resume", json!({})).await?;
            assert_eq!(code, StatusCode::ACCEPTED, "{body}");
            rig
        } else {
            rig
        };
        let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
        assert_eq!(s.status, SessionStatus::Stopped, "restart {restart}");
        let stop = serde_json::to_value(&s.stop)?;
        assert_eq!(
            (&stop["cause"], &stop["round"], &stop["reason"]),
            (
                &json!({"cause": "rule", "index": 1}),
                &json!(4),
                &json!("Nothing left to sell.")
            )
        );
        let rounds = rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
        let (by_rule, done) = (json!("ended_by_rule"), json!("completed"));
        let endings_now = endings(&rounds);
        assert_eq!(
            endings_now,
            [&done, &by_rule, &done, &by_rule].map(Value::clone)
        );
        let reasons: Vec<&Value> = (1..=3).map(|i| &rounds["rounds"][i]["reason"]).collect();
        let rejected = json!("Rejected: Price below the floor");
        assert_eq!(
            reasons,
            [&rejected, &Value::Null, &json!("Nothing left to sell.")]
        );
        // No order in round 2; round 3 is not ended by round 2's verdict (not read in round 3).
        let orders: Vec<usize> = (1..=4).map(|r| rig.calls("execution", r)).collect();
        assert_eq!(orders, [1, 0, 1, 1]);
        // The analyst is handed the fill price of the last round that sold.
        for (round, fill) in [(3, "fill@101"), (4, "fill@103")] {
            let a = rig.value(&s, "analyst", round).await?;
            assert!(a.contains(fill), "round {round}: {a}");
        }
        rig.d.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn a_limit_or_a_rule_after_a_step_ends_the_session_and_its_reason_is_stored_masked()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let hold = root.join("hold_a");
    let extra = [(
        "a",
        format!(
            "HOLD_IN_ROUND 1 WHILE {}\nANSWER_IN_ROUND 1 sold KEY_SHAPED",
            hold.display()
        ),
    )];
    let rig = Rig::boot(&root, &extra).await?;
    let until = json!({"kind": "until_stopped", "max_rounds": 5});
    let rule = json!([{"when": "a.text != \"\"", "ends": "session", "reason": "Rule 1: {a.text}"}]);
    let limit = |kind: &str| json!({"cause": "limit", "kind": kind});
    // (the repeat, `a` ends while the session pauses, the status, the cause, the reason, the
    // round's ending); each answer uses 15 tokens, and every case ends after the step `one`.
    let cases = [
        (
            json!({"mode": until, "max_duration_ms": 2000}),
            true,
            SessionStatus::StoppedAtLimit,
            limit("wall_clock"),
            "Time limit of 2 seconds reached.",
            "stopped",
        ),
        (
            json!({"mode": until, "max_tokens": 10}),
            false,
            SessionStatus::StoppedAtLimit,
            limit("token_budget"),
            "Limit of 10 tokens reached.",
            "stopped",
        ),
        // A rule and a limit both hold after `one`: the rule decides.
        (
            json!({"mode": until, "max_tokens": 10, "rules": rule}),
            false,
            SessionStatus::Stopped,
            json!({"cause": "rule", "index": 0}),
            "Rule 1: sold [secret removed]",
            "ended_by_rule",
        ),
    ];
    for (repeat, paused, status, cause, reason, ending) in cases {
        let _ = std::fs::remove_file(root.join("hold_a.held"));
        if paused {
            std::fs::write(&hold, "")?;
        }
        let sid = started(&rig, repeat.clone()).await?;
        if paused {
            // The time counts from the session's start, the pause included.
            wait_for_file(&root.join("hold_a.held")).await?;
            let (code, body) = post(&rig, &sid, "pause", json!({})).await?;
            assert!(code.is_success(), "{body}");
            std::fs::remove_file(&hold)?;
            rig.wait(&sid, |s| s.status == SessionStatus::Paused)
                .await?;
            tokio::time::sleep(Duration::from_millis(2200)).await;
            let (code, body) = post(&rig, &sid, "resume", json!({})).await?;
            assert_eq!(code, StatusCode::ACCEPTED, "{body}");
        }
        let s = rig.wait(&sid, |s| s.status.is_ended_like()).await?;
        assert_eq!(s.status, status, "{repeat}");
        // No step starts after the one the session ended at.
        assert_eq!((rig.calls("b", 1), rig.calls("c", 1)), (0, 0), "{repeat}");
        // The reason, masked where it quotes a key, in the event, the session and the round's row.
        let stop = serde_json::to_value(&s.stop)?;
        assert_eq!((&stop["cause"], &stop["reason"]), (&cause, &json!(reason)));
        let logged: Vec<_> = (rig.events(&s).await?.into_iter())
            .filter_map(|e| {
                let SessionEvent::RoundEnded { reason, .. } = e else {
                    return None;
                };
                Some(reason)
            })
            .collect();
        assert_eq!(logged, [Some(reason.to_owned())]);
        let rounds = rig.get(&format!("/api/sessions/{sid}/rounds")).await?;
        let row = &rounds["rounds"][0];
        assert_eq!(
            (&row["ending"], &row["reason"]),
            (&json!(ending), &json!(reason))
        );
        let store = rig.store().await?;
        let leaked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_rounds WHERE session_id = ?1
             AND (reason LIKE '%sk-ant-%' OR summary_json LIKE '%sk-ant-%')",
        )
        .bind(sid.as_str())
        .fetch_one(store.db().pool())
        .await?;
        assert_eq!(leaked, 0);
    }
    rig.d.shutdown().await;
    Ok(())
}
