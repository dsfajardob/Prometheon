#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A mixed flow end to end (MIXED-03B), over the fake CLI `tests/fixtures/fake-mixed-team.mjs`
//! in a temp Git repository on `main`. Research runs once before the cards and hands its finding
//! to Spec and Planning; Planning makes K-1 (Card A) and K-2 (Card B); Build commits one file a
//! card and QA sends K-2 back in round 1. Notes runs after each round's delivery, told that
//! round's Done card, its file and its delivery to `main`, and in round 2 its own note of round 1
//! (a "Next round" edge to itself); Wrap runs once at the session's end, told both cards. A
//! restart while Notes works in round 2 runs Notes again and nothing else; a session stopped at
//! its round limit never runs Wrap; delivered only at the session's end, Wrap is told so.

mod support;

use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, PauseReason, Session, SessionId, SessionStatus,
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

async fn start(root: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeTeam(root.join("claude")));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

fn git(ws: &Path, args: &[&str]) -> TestResult {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(ws)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?}: {out:?}").into())
    }
}

/// The fake CLI, `root/ws` as a Git repository on `main`, the daemon, its project and the flow
/// `flw_mixed`: each step's agent plays `MIXED_ROLE <role>` and logs its calls to
/// `root/calls.jsonl`; Notes holds in round 2 while `root/hold` exists.
async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value)> {
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fake.join("fake-mixed-team.mjs"))?;
    let cli = root.join("claude");
    let shim = format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display());
    std::fs::write(&cli, shim)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "init"])?;
    let d = start(root).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
    let hold = format!("HOLD_IN_ROUND 2 WHILE {}\n", root.join("hold").display());
    let roles = [
        ("research", "s_research", "{{prompt}}".to_owned()),
        ("spec", "s_spec", "{{prompt}}".to_owned()),
        ("plan", "s_plan", "{{prompt}}\n{{feedback}}".to_owned()),
        (
            "build",
            "s_build",
            "CARD {{card.code}}\n{{prompt}}".to_owned(),
        ),
        (
            "qa",
            "s_qa",
            "CARD {{card.code}} {{card.brief}}\n{{prompt}}".to_owned(),
        ),
        ("notes", "s_notes", hold + "{{prompt}}\n{{feedback}}"),
        ("wrap", "s_wrap", "{{prompt}}".to_owned()),
    ];
    let mut agents = Vec::new();
    for (i, (role, step, rest)) in roles.into_iter().enumerate() {
        let id = role_agent(&d, root, role, &format!("Mixed {role}"), &rest).await?;
        let mut agent = json!({"node_id": format!("n_{role}"), "label": role, "agent_id": id, "turn_id": step, "position": {"x": i + 1, "y": 0}});
        if role == "qa" {
            agent["output_kind"] = json!("Verdict");
        }
        agents.push(agent);
    }
    let link = |from: &str, fp: &str, to: &str, tp: &str, how: &str| json!({"id": format!("{from}-{to}-{tp}"), "from_node": from, "from_port": fp, "to_node": to, "to_port": tp, "kind": "Forward", "interaction": how});
    let hand = |from: &str, to: &str, tp: &str| link(from, "text", to, tp, "OutputHandoff");
    let step = |id: &str, i: u32, title: &str, more: Value| {
        let mut step = json!({"id": id, "order_index": i, "title": title, "description": "", "output_kind": "Text"});
        if let (Some(step), Some(more)) = (step.as_object_mut(), more.as_object()) {
            step.extend(more.clone());
        }
        step
    };
    let card_step = |kind: &str| json!({"output_kind": kind, "step_mode": "per_card_loop"});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_mixed", "name": "mixed", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [step("s_research", 1, "Research", json!({"segment": "before"})),
            step("s_spec", 2, "Spec", json!({})),
            step("s_plan", 3, "Planning", json!({"output_kind": "Cards"})),
            step("s_build", 4, "Build", card_step("Any")),
            step("s_qa", 5, "QA", card_step("Verdict")),
            step("s_notes", 6, "Notes", json!({"segment": "after"})),
            step("s_wrap", 7, "Wrap", json!({"segment": "after", "after_cadence": "session_end"}))],
        "agents": agents, "inputs": [], "loops": [],
        "connections": [link("start", "out", "n_research", "prompt", "OutputHandoff"),
            hand("n_research", "n_spec", "prompt"), hand("n_spec", "n_plan", "prompt"),
            hand("n_research", "n_plan", "feedback"), hand("n_plan", "n_build", "prompt"),
            hand("n_build", "n_qa", "prompt"), hand("n_qa", "n_notes", "prompt"),
            link("n_notes", "text", "n_notes", "feedback", "NextRound"),
            hand("n_notes", "n_wrap", "prompt")],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok((d, project))
}

/// A global agent named `name` on the fake that plays `role`, logs its calls to
/// `root/calls.jsonl` and then reads `rest`; its id.
async fn role_agent(
    d: &RunningDaemon,
    root: &Path,
    role: &str,
    name: &str,
    rest: &str,
) -> TestResult<Value> {
    let log = root.join("calls.jsonl");
    let prompt = format!("MIXED_ROLE {role} LOG_CALLS {}\n{rest}", log.display());
    let tools =
        json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
    let profile = json!({"project_id": null, "name": name, "role": "Worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-opus-4-6", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 90, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
    let (status, body) = send(d, Method::POST, "/api/agents", profile).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(body["id"].clone())
}

async fn launch(
    d: &RunningDaemon,
    project: &Value,
    rounds: u32,
    delivery: &str,
) -> TestResult<SessionId> {
    launch_flow(d, project, "flw_mixed", rounds, delivery).await
}

async fn launch_flow(
    d: &RunningDaemon,
    project: &Value,
    flow_id: &str,
    rounds: u32,
    delivery: &str,
) -> TestResult<SessionId> {
    let yolo = json!({"auto_resolve_gates": ["approve_output", "select_items", "approve_card", "approve_fix",
        "confirm_delivery", "limit_decision", "pre_turn_wait_for_me", "node_human_review"],
        "auto_answer_questions": true});
    let req = json!({"project_id": project["id"], "flow_id": flow_id, "title": "mixed", "brief": "Ship short notes",
        "yolo_enabled": true, "yolo": yolo, "turns": [], "max_rounds": rounds,
        "delivery_policy": delivery});
    let (status, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(SessionId::new(body["id"].as_str().ok_or("no id")?))
}

async fn session(d: &RunningDaemon, sid: &SessionId) -> TestResult<Session> {
    let uri = format!("/api/sessions/{sid}");
    Ok(serde_json::from_value(
        send(d, Method::GET, &uri, Value::Null).await?.1,
    )?)
}

/// The session once its driver is gone, as the driver left it (at most 90 s). Its status alone
/// does not say that it ended: between two steps its turns can read `Paused` for a moment.
async fn driven_out(d: &RunningDaemon, sid: &SessionId) -> TestResult<Session> {
    for _ in 0..4500 {
        // Read before the session: with no driver left, the read holds the driver's last write.
        let driving = d.state().session_drivers.driving(sid);
        let s = session(d, sid).await?;
        if !driving {
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err("the session was still driven after 90 s".into())
}

async fn wait_for_file(path: &Path) -> TestResult {
    for _ in 0..900 {
        if path.exists() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("{} never appeared", path.display()).into())
}

async fn store(d: &RunningDaemon, root: &Path) -> TestResult<Arc<WorkspaceStore>> {
    match d.state().workspaces.lookup(&root.join("ws")).await? {
        WorkspaceLookup::Open(store) => Ok(store),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => Err("the workspace is not open".into()),
    }
}

/// The fake's calls for the session `sid`, in call order: `{role, session, round, card, prompt}`.
fn calls_of(root: &Path, sid: &SessionId) -> TestResult<Vec<Value>> {
    let text = std::fs::read_to_string(root.join("calls.jsonl")).unwrap_or_default();
    let mut out = Vec::new();
    for line in text.lines() {
        let call: Value = serde_json::from_str(line)?;
        if call["session"] == sid.as_str() {
            out.push(call);
        }
    }
    Ok(out)
}

/// How many calls each `<role> r<round>[ <card>]` got.
fn tally(calls: &[Value]) -> BTreeMap<String, usize> {
    let mut seen = BTreeMap::new();
    for c in calls {
        let card = c["card"].as_str().map(|c| format!(" {c}"));
        let role = c["role"].as_str().unwrap_or("?");
        let at = format!("{role} r{}{}", c["round"], card.unwrap_or_default());
        *seen.entry(at).or_default() += 1;
    }
    seen
}

fn prompts<'a>(calls: &'a [Value], role: &str, round: u64) -> Vec<&'a str> {
    (calls.iter())
        .filter(|c| c["role"] == role && c["round"].as_u64() == Some(round))
        .filter_map(|c| c["prompt"].as_str())
        .collect()
}

#[tokio::test]
async fn before_runs_once_after_steps_follow_each_delivered_round_and_the_session_end() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root).await?;
    std::fs::write(root.join("hold"), "")?;
    let sid = launch(&d, &project, 2, "AfterEachRoundIntegration").await?;
    // The daemon stops while Notes works in round 2; started again, the session resumes.
    wait_for_file(&root.join("hold.held")).await?;
    d.shutdown().await;
    std::fs::remove_file(root.join("hold"))?;
    let d = start(&root).await?;
    let paused = driven_out(&d, &sid).await?;
    assert_eq!(
        (paused.status, paused.pause_reason),
        (SessionStatus::Paused, Some(PauseReason::Restart))
    );
    let uri = format!("/api/sessions/{sid}/resume");
    let (status, body) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let s = driven_out(&d, &sid).await?;
    assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);

    // Research once in round 1; K-1, Done in round 1, never again; Notes cut and run again in
    // round 2; Wrap once, after round 2.
    let calls = calls_of(&root, &sid)?;
    let want = [
        ("research r1", 1),
        ("spec r1", 1),
        ("plan r1", 1),
        ("build r1 K-1", 1),
        ("build r1 K-2", 1),
        ("qa r1 K-1", 1),
        ("qa r1 K-2", 1),
        ("notes r1", 1),
        ("spec r2", 1),
        ("build r2 K-2", 1),
        ("qa r2 K-2", 1),
        ("notes r2", 2),
        ("wrap r2", 1),
    ];
    let want: BTreeMap<String, usize> = want.map(|(at, n)| (at.to_owned(), n)).into();
    assert_eq!(tally(&calls), want);
    // What each step is told: Research's finding by Spec in both rounds and by Planning; each
    // round's Done card, its file and its delivery by Notes, with round 1's note in round 2; both
    // cards and both deliveries by Wrap.
    let delivered = "Delivered to main";
    let table: [(&str, u64, Vec<&str>, Vec<&str>); 6] = [
        ("spec", 1, vec!["RESEARCH-FINDING"], vec![]),
        ("spec", 2, vec!["RESEARCH-FINDING"], vec![]),
        ("plan", 1, vec!["RESEARCH-FINDING", "SPEC-TEXT"], vec![]),
        (
            "notes",
            1,
            vec![
                "## The finished work in round 1",
                "Card K-1 (round 1): Card A",
                "  Summary: approved: K-1 passes QA",
                "    card-K-1.txt",
                delivered,
            ],
            vec!["Card K-2", "NOTES-OF-ROUND"],
        ),
        (
            "notes",
            2,
            vec![
                "## The finished work in round 2",
                "Card K-2 (round 2): Card B",
                "  Summary: approved: K-2 passes QA",
                "    card-K-2.txt",
                delivered,
                "NOTES-OF-ROUND-1",
            ],
            vec!["Card K-1"],
        ),
        (
            "wrap",
            2,
            vec![
                "## The finished work in this session",
                "Card K-1 (round 1): Card A",
                "Card K-2 (round 2): Card B",
                "    card-K-1.txt",
                "    card-K-2.txt",
            ],
            vec!["Nothing was delivered"],
        ),
    ];
    for (role, round, told, not_told) in table {
        for prompt in prompts(&calls, role, round) {
            for line in &told {
                assert!(
                    prompt.contains(line),
                    "{role} r{round}: {line:?} missing: {prompt}"
                );
            }
            for line in &not_told {
                assert!(
                    !prompt.contains(line),
                    "{role} r{round}: {line:?} in: {prompt}"
                );
            }
        }
    }
    let wrap = prompts(&calls, "wrap", 2).concat();
    assert_eq!(wrap.matches(delivered).count(), 2, "{wrap}");
    let deliveries = store(&d, &root)
        .await?
        .db()
        .list_session_deliveries(&sid)
        .await?;
    assert_eq!(deliveries.len(), 2, "{deliveries:?}");
    // Notes finished round 2 once, Wrap the session once.
    let outputs = |title: &str, summary: &str| {
        (s.turns.iter().filter(|t| t.title == title))
            .flat_map(|t| &t.outputs)
            .filter(|o| o.summary == summary)
            .count()
    };
    assert_eq!(
        (
            outputs("Notes", "NOTES-OF-ROUND-2"),
            outputs("Wrap", "WRAPPED")
        ),
        (1, 1)
    );

    // Stopped at its round limit (K-2 still open), a session runs Notes and never Wrap.
    let limit = launch(&d, &project, 1, "AfterEachRoundIntegration").await?;
    let s = driven_out(&d, &limit).await?;
    assert_eq!(s.status, SessionStatus::StoppedAtLimit, "{:?}", s.turns);
    let ran = tally(&calls_of(&root, &limit)?);
    assert_eq!(
        (
            ran.get("notes r1"),
            ran.keys().find(|k| k.starts_with("wrap"))
        ),
        (Some(&1), None),
        "{ran:?}"
    );
    // Delivered only once the session finishes, Wrap is told that the delivery follows it.
    let last = launch(&d, &project, 2, "AfterFinalTurn").await?;
    let s = driven_out(&d, &last).await?;
    assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);
    let wrap = prompts(&calls_of(&root, &last)?, "wrap", 2).concat();
    let follows = "Delivery happens after this step.";
    assert!(
        wrap.contains(follows) && !wrap.contains(delivered),
        "{wrap}"
    );
    let deliveries = store(&d, &root)
        .await?
        .db()
        .list_session_deliveries(&last)
        .await?;
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    d.shutdown().await;
    Ok(())
}

/// An after step's own work reaches the target too: in the session's last round Notes commits a
/// file once the round's cards were delivered, and the session's end delivers that change set.
#[tokio::test]
async fn the_last_rounds_after_step_has_its_own_file_delivered() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root).await?;
    let plan = role_agent(&d, &root, "plan", "Files plan", "{{prompt}}").await?;
    let build = role_agent(
        &d,
        &root,
        "build",
        "Files build",
        "CARD {{card.code}}\n{{prompt}}",
    );
    let build = build.await?;
    let notes = role_agent(
        &d,
        &root,
        "notes",
        "Files notes",
        "COMMIT_NOTES\n{{prompt}}",
    );
    let notes = notes.await?;
    let node = |id: &str, agent: &Value, step: &str| json!({"node_id": id, "label": id, "agent_id": agent, "turn_id": step, "position": {"x": 1, "y": 0}});
    let hand = |from: &str, to: &str| json!({"id": format!("{from}-{to}"), "from_node": from, "from_port": if from == "start" { "out" } else { "text" }, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_after_files", "name": "after files", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "s_plan", "order_index": 1, "title": "Planning", "description": "", "output_kind": "Cards"},
            {"id": "s_build", "order_index": 2, "title": "Build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"},
            {"id": "s_notes", "order_index": 3, "title": "Notes", "description": "", "output_kind": "Text", "segment": "after"}],
        "agents": [node("n_plan", &plan, "s_plan"), node("n_build", &build, "s_build"), node("n_notes", &notes, "s_notes")],
        "inputs": [], "loops": [],
        "connections": [hand("start", "n_plan"), hand("n_plan", "n_build"), hand("n_build", "n_notes")],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let sid = launch_flow(
        &d,
        &project,
        "flw_after_files",
        1,
        "AfterEachRoundIntegration",
    )
    .await?;
    let s = driven_out(&d, &sid).await?;
    assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);
    // The cards went before Notes ran; Notes' own file went at the session's end.
    let deliveries = store(&d, &root)
        .await?
        .db()
        .list_session_deliveries(&sid)
        .await?;
    let brought: Vec<_> = (deliveries.iter())
        .map(|r| {
            (
                r.cards.as_ref().map_or(0, Vec::len),
                r.change_sets.as_ref().map_or(0, Vec::len),
            )
        })
        .collect();
    assert_eq!(brought, [(2, 0), (0, 1)], "{deliveries:?}");
    let ws = root.join("ws");
    for file in ["card-K-1.txt", "card-K-2.txt", "notes-r1.txt"] {
        git(&ws, &["cat-file", "-e", &format!("main:{file}")])?;
    }
    d.shutdown().await;
    Ok(())
}
