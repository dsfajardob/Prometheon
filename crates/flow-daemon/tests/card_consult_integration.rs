#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Cross-step consultations in a card's run (WORK-05) over the fake CLI
//! (`tests/fixtures/fake-standard-team.mjs`) in a temp Git repository. On the shipped Standard
//! product team a card's backend developer asks the PM (another step's agent) along their talk
//! line, gets its answer in its own output while the PM answers read-only in the developer's
//! working folder, and the run's node list has no PM node. A peer the session turns off grants
//! nothing: the shipped team cannot launch without its planner, so this runs on the team's
//! earlier shape (`tests/fixtures/flows/standard-team-v8.json`) with its Architect turned off.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    BoardColumn, CliProviderDetector, EventFilter, EventPayload, EventStore, HarnessDetection,
    HarnessId, LoginState, Session, SessionEvent, SessionId, SessionStatus,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
const ASK_PM: &str = "Ask the PM before building.";
const ASK_ARCHITECT: &str = "Ask the architect before building.";
const ANSWER: &str = "The note list shows the saved note first.";
const QUESTION: &str = "Which screen shows the saved note first?";

struct FakeTeam(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |(id, binary): (&str, &str)| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.join(binary)),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        [("ClaudeCode", "claude"), ("Codex", "codex")]
            .into_iter()
            .map(found)
            .collect()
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
    let resp = tokio::time::timeout(WAIT, d.router().oneshot(req)).await??;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// The Standard product team's earlier shape, kept as a fixture
/// (`tests/fixtures/flows/standard-team-v8.json`): Spec with an Architect and a checker, a Review
/// step and a round Integration, for the engine features the shipped team no longer uses.
const TEAM_V8: &str = "flw_team_v8";

/// Saves [`TEAM_V8`] on `d` as a created flow, compiled from its fixture file.
async fn post_team_v8(d: &RunningDaemon) -> TestResult {
    use flow_contracts::{FlowConfigFile, FlowEngineBackend as _};
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/flows/standard-team-v8.json");
    let config: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let body = serde_json::to_value(graph)?;
    let (status, answer) = send(d, Method::POST, "/api/flows", body).await?;
    if !status.is_success() {
        return Err(format!("saving {TEAM_V8}: {status} {answer}").into());
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(())
}

async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value, PathBuf, PathBuf)> {
    let (bin, ws, claude_log) = (root.join("bin"), root.join("ws"), root.join("claude.log"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    let log_claude = format!(
        "printf 'PWD=%s ARGS=%s\\n' \"$PWD\" \"$*\" >> '{}'\n",
        claude_log.display()
    );
    for (binary, before) in [("claude", log_claude.as_str()), ("codex", "")] {
        let script = format!("#!/bin/sh\n{before}exec node '{}' \"$@\"\n", fake.display());
        std::fs::write(bin.join(binary), script)?;
        std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
    }
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Notes\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-q", "-m", "init"])?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        flow_daemon::start_daemon_with_detector(support::accepted(config), Arc::new(FakeTeam(bin)))
            .await?;
    let req = json!({"name": "Notes", "description": "", "root_path": ws});
    let (status, project) = send(&d, Method::POST, "/api/projects", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    Ok((d, project["id"].clone(), ws, claude_log))
}

/// Runs one backend card whose acceptance criteria are `criteria` in a session of `flow`, with
/// the nodes `disabled` turned off, until it leaves its loop. Returns the session's id, the card
/// run's id and that run's details.
async fn run_backend_card(
    d: &RunningDaemon,
    project: &Value,
    ws: &Path,
    flow: &str,
    criteria: &str,
    disabled: &[&str],
) -> TestResult<(String, String, Value)> {
    let mut req = json!({
        "project_id": project,
        "flow_id": flow,
        "title": "Notes",
        "brief": "Size: Small\n# Spec\nA notes app.",
        "yolo_enabled": false,
        "turns": [],
        "input_is_spec": true,
        "cards_by": "user",
    });
    if !disabled.is_empty() {
        req["disabled_node_ids"] = json!(disabled);
    }
    let (status, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
    let card = json!({
        "code": "B-1",
        "title": "Save a note",
        "brief": "Written by the person.",
        "acceptance_criteria": criteria,
        "column": "Backlog",
        "tags": ["backend"],
        "depends_on_codes": [],
    });
    let (status, body) = send(d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let start = Instant::now();
    let session = loop {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let s: Session = serde_json::from_value(body)?;
        if s.cards.iter().any(|c| {
            c.code == "B-1" && matches!(c.column, BoardColumn::HumanReview | BoardColumn::Done)
        }) {
            break s;
        }
        if s.status == SessionStatus::Failed || start.elapsed() > WAIT {
            return Err(format!("card B-1 never finished: {:?} {:?}", s.status, s.cards).into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let impl_turn_id = session
        .turns
        .iter()
        .find(|t| {
            t.step_id
                .as_ref()
                .is_some_and(|id| id.as_str() == "turn_3_impl")
        })
        .map(|t| t.id.clone())
        .ok_or("no turn_3_impl")?;

    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace store not open".into());
    };
    let events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: Some(SessionId::new(&sid)),
                run_id: None,
            },
            0,
            u32::MAX,
        )
        .await?;
    let run_id = events
        .iter()
        .find_map(|e| {
            if let EventPayload::Session(SessionEvent::StepRunStarted { turn_id, run_id }) =
                &e.payload
                && turn_id == &impl_turn_id
            {
                Some(run_id.to_string())
            } else {
                None
            }
        })
        .ok_or("no card run started")?;
    let (_, details) = send(d, Method::GET, &format!("/api/runs/{run_id}"), Value::Null).await?;
    Ok((sid, run_id, details))
}

/// In a card's run, the backend developer asks the PM (from Planning, another step) and
/// receives the PM's answer in its own output; the PM answers read-only in the
/// developer's working folder and never appears as a node in the run's node list. Turning a
/// peer (the earlier team's Architect) off for the session drops its talk line so asking it is
/// refused and leaves no conversation.
#[tokio::test]
async fn card_developer_consults_cross_step_pm_and_disabled_peer_grants_nothing() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project, ws, claude_log) = boot(&root).await?;
    let outcome = async {
        // 1. PM enabled: backend developer asks it and gets its answer.
        let (sid, _run_id, details) =
            run_backend_card(&d, &project, &ws, "tpl_software_factory", ASK_PM, &[]).await?;
        let nodes: Vec<&str> = details["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["node_id"].as_str())
            .collect();
        assert!(
            nodes.contains(&"agent-backend-dev"),
            "backend dev missing: {nodes:?}"
        );
        assert!(
            !nodes.contains(&"agent-pm"),
            "answer-only peer must not be in run nodes: {nodes:?}"
        );
        let dev_node = details["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|n| n["node_id"] == "agent-backend-dev")
            .ok_or("no agent-backend-dev node")?;
        let dev_out = dev_node["outputs"]["text"]["Text"]
            .as_str()
            .ok_or_else(|| format!("no text output from agent-backend-dev: {dev_node}"))?;
        assert!(
            dev_out.contains(&format!("Answered by agent-pm: {ANSWER}")),
            "developer output missing PM's answer: {dev_out}"
        );

        let (_, talks) = send(
            &d,
            Method::GET,
            &format!("/api/conversations?session_id={sid}"),
            Value::Null,
        )
        .await?;
        let convs = talks["conversations"]
            .as_array()
            .ok_or("no conversations")?;
        assert!(
            convs.iter().any(|c| {
                c["talk_line_id"] == "talk-sf-pm-backend"
                    && c["from_node"] == "agent-backend-dev"
                    && c["to_node"] == "agent-pm"
            }),
            "missing PM consultation conversation: {talks}"
        );
        let msgs = talks["messages"].as_array().ok_or("no messages")?;
        assert!(
            msgs.iter()
                .any(|m| m["kind"] == "question" && m["content"] == QUESTION)
                && msgs
                    .iter()
                    .any(|m| m["kind"] == "answer" && m["content"] == ANSWER),
            "missing Q/A messages: {talks}"
        );

        // The PM answered read-only in the backend developer's worktree (no worktree of
        // its own, no edit/bash tools granted).
        let claude_calls = std::fs::read_to_string(&claude_log)?;
        let consult_call = claude_calls
            .lines()
            .find(|line| {
                line.contains("/agent-backend-dev ") && line.contains("You are the product manager")
            })
            .ok_or_else(|| format!("no PM consult in asker worktree: {claude_calls}"))?;
        assert!(
            !consult_call.contains("--dangerously-skip-permissions"),
            "consult must be read-only: {consult_call}"
        );

        // 2. A peer turned off for the session: line dropped, question refused, no conversation.
        post_team_v8(&d).await?;
        let off = ["agent-architect"];
        let (sid_off, _run_off, details_off) =
            run_backend_card(&d, &project, &ws, TEAM_V8, ASK_ARCHITECT, &off).await?;
        let dev_node_off = details_off["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|n| n["node_id"] == "agent-backend-dev")
            .ok_or("no agent-backend-dev node when the Architect is off")?;
        let dev_out_off = dev_node_off["outputs"]["text"]["Text"]
            .as_str()
            .ok_or_else(|| format!("no text output when the Architect is off: {dev_node_off}"))?;
        assert!(
            dev_out_off
                .contains("Refused for agent-architect: You cannot consult agent-architect."),
            "disabled Architect should be refused: {dev_out_off}"
        );
        let (_, talks_off) = send(
            &d,
            Method::GET,
            &format!("/api/conversations?session_id={sid_off}"),
            Value::Null,
        )
        .await?;
        assert_eq!(talks_off["conversations"], json!([]));
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}
