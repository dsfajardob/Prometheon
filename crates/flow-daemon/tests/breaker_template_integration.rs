#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The Breaker in the shipped team (BREAKER-03), over the fake CLI
//! (`tests/fixtures/fake-standard-team.mjs`, behind a wrapper that keeps each prompt) in a temp
//! Git repository. Off by default, the card goes from its developer straight to QA, and the
//! launch checks of the three templates that carry it do not warn of it. Turned on for one
//! session, it runs between them each round and its report reaches QA's prompt: its failing
//! test sends the card back through the loop to the developer, and its passing tests let QA
//! approve. A custom flow that names the Breaker validates, imports and exports, and a key in it
//! is refused.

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
    BoardColumn, CardMoveReason, CliProviderDetector, EventFilter, EventPayload, EventStore as _,
    FlowConfigFile, FlowEngineBackend as _, HarnessDetection, HarnessId, LoginState, NodeRunStatus,
    RunEvent, Session, SessionEvent,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(120);
/// The fake's texts (see its header).
const BREAKER_ONCE: &str = "The Breaker finds a failing test once.";
const BREAKER_FINDING: &str = "BREAKER-FAIL: saving an empty note is accepted.";
const BREAKER_REPORT: &str = "The adversarial tester's report";
const BREAKER_FAILED: &str = "FAILED tests/adversarial/empty-note.test.mjs";
/// What only QA's prompt in the card loop holds.
const DEVELOPER_REPORT: &str = "The developer's report:";
const BREAKER: &str = "agent-breaker";
const LOOP_MEMBERS: [&str; 4] = [
    "agent-backend-dev",
    "agent-frontend-dev",
    BREAKER,
    "agent-qa",
];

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

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .status()?
        .success();
    ok.then_some(())
        .ok_or_else(|| format!("git {args:?} failed").into())
}

fn shipped_team() -> TestResult<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../definitions/flows/tpl_software_factory.json");
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// A daemon over the fake CLIs (each prompt kept in `<root>/prompts`) with a Git workspace.
struct Bench {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    ws: PathBuf,
    d: RunningDaemon,
}

async fn bench() -> TestResult<Bench> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws, prompts) = (root.join("bin"), root.join("ws"), root.join("prompts"));
    for dir in [&bin, &ws, &prompts] {
        std::fs::create_dir_all(dir)?;
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    for binary in ["claude", "codex"] {
        let script = format!(
            "#!/bin/sh\ninput=$(cat)\nf=$(mktemp '{}/p.XXXXXX')\nprintf '%s\\n%s' \"$*\" \"$input\" > \"$f\"\n\
             printf '%s' \"$input\" | exec node '{}' \"$@\"\n",
            prompts.display(),
            fake.display()
        );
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
    let detector = Arc::new(FakeTeam(bin));
    let d = flow_daemon::start_daemon_with_detector(support::accepted(config), detector).await?;
    Ok(Bench {
        _tmp: tmp,
        root,
        ws,
        d,
    })
}

/// What one card's run did: the loop members in the order they started, with their round,
/// and the card's moves (from, to, reason).
type Started = Vec<(String, u32)>;
type Moves = Vec<(BoardColumn, BoardColumn, Option<CardMoveReason>)>;

impl Bench {
    /// A session of the shipped team with `extra` in its request; the person writes one backend
    /// card whose acceptance criteria are `criteria`. Waits until the card passed its checks.
    async fn run_card(
        &self,
        extra: Value,
        criteria: &str,
    ) -> TestResult<(Session, Started, Moves)> {
        let req = json!({"name": "Notes", "description": "", "root_path": self.ws});
        let (_, project) = send(&self.d, Method::POST, "/api/projects", req).await?;
        let mut req = json!({"project_id": project["id"], "flow_id": "tpl_software_factory",
            "title": "Notes", "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user"});
        for (k, v) in extra.as_object().into_iter().flatten() {
            req[k] = v.clone();
        }
        let (status, body) = send(&self.d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
        let card = json!({"code": "K", "title": "Card K", "brief": "Written by the person.",
            "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"], "depends_on_codes": []});
        let uri = format!("/api/sessions/{sid}/cards");
        let (status, body) = send(&self.d, Method::POST, &uri, card).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let start = Instant::now();
        let session = loop {
            let uri = format!("/api/sessions/{sid}");
            let (_, body) = send(&self.d, Method::GET, &uri, Value::Null).await?;
            let s: Session = serde_json::from_value(body)?;
            if s.cards.iter().all(|c| c.column == BoardColumn::HumanReview) {
                break s;
            }
            assert!(
                start.elapsed() < WAIT,
                "the card never passed: {:?}",
                s.cards
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let filter = EventFilter {
            session_id: None,
            run_id: None,
        };
        let log = store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        let (mut started, mut moves) = (Vec::new(), Vec::new());
        for event in log {
            match event.payload {
                EventPayload::Run(RunEvent::NodeStateChanged {
                    node_id,
                    status: NodeRunStatus::Running,
                    iteration,
                    ..
                }) if LOOP_MEMBERS.contains(&node_id.as_str()) => {
                    started.push((node_id.as_str().to_owned(), iteration));
                }
                EventPayload::Session(SessionEvent::CardMoved {
                    from, to, reason, ..
                }) => moves.push((from, to, reason)),
                EventPayload::Run(_) | EventPayload::Session(_) => {}
            }
        }
        Ok((session, started, moves))
    }

    /// The prompts the fake CLIs were given, in no order.
    fn prompts(&self) -> TestResult<Vec<String>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(self.root.join("prompts"))? {
            out.push(std::fs::read_to_string(entry?.path())?);
        }
        Ok(out)
    }
}

fn started(list: &[(&str, u32)]) -> Started {
    list.iter().map(|(n, i)| ((*n).to_owned(), *i)).collect()
}

/// Off by default: the Breaker never starts and the card goes from its developer to QA.
#[tokio::test]
async fn the_default_team_skips_the_breaker_and_hands_from_developer_to_qa() -> TestResult {
    let b = bench().await?;
    let outcome = b.run_card(json!({}), "It works.").await;
    let prompts = b.prompts();
    b.d.shutdown().await;
    let (s, order, moves) = outcome?;
    assert_eq!(order, started(&[("agent-backend-dev", 1), ("agent-qa", 1)]));
    use BoardColumn::{Backlog, HumanReview, InProgress, ToTest};
    use CardMoveReason::{Checking, PassedChecks, Started};
    let want = [
        (Backlog, InProgress, Some(Started)),
        (InProgress, ToTest, Some(Checking)),
        (ToTest, HumanReview, Some(PassedChecks)),
    ];
    assert_eq!(moves, want);
    assert_eq!(s.cards.first().map(|c| c.iteration), Some(1));
    let prompts = prompts?;
    let tester = |p: &String| p.contains("You are the adversarial tester");
    assert!(!prompts.iter().any(tester), "the Breaker was asked");
    // QA's prompt names the Breaker's report; with the Breaker off it shows nothing there.
    let qa: Vec<&String> = prompts
        .iter()
        .filter(|p| p.contains(DEVELOPER_REPORT))
        .collect();
    assert!(!qa.is_empty(), "QA was not asked");
    for p in qa {
        assert!(!p.contains("{{") && !p.contains(BREAKER_REPORT), "{p}");
    }
    Ok(())
}

/// The launch checks of each template that carries the Breaker off in its file do not warn of
/// it: nobody turned it off. A node the project turns off is still warned of.
#[tokio::test]
async fn the_launch_checks_warn_only_of_a_node_someone_turned_off() -> TestResult {
    let b = bench().await?;
    let outcome = async {
        let req = json!({"name": "Notes", "description": "", "root_path": b.ws});
        let (_, project) = send(&b.d, Method::POST, "/api/projects", req).await?;
        let pid = project["id"].as_str().ok_or("no project id")?.to_owned();
        let flows = [
            "tpl_software_factory",
            "tpl_research_then_build",
            "tpl_build_then_release_notes",
        ];
        // The checks that warn, and every check of a turned off node.
        let warned = |checks: &Value| -> Vec<String> {
            (checks.as_array().into_iter().flatten())
                .filter(|c| {
                    c["status"] == "Warn"
                        || c["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("node_turned_off"))
                })
                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                .collect()
        };
        for project_off in [&[][..], &["agent-frontend-dev"][..]] {
            let settings = json!({"settings": {"disabled_node_ids": project_off}});
            let uri = format!("/api/projects/{pid}");
            let (status, body) = send(&b.d, Method::PATCH, &uri, settings).await?;
            assert!(status.is_success(), "{body}");
            for flow in flows {
                let req = json!({"project_id": pid, "flow_id": flow, "title": "Notes",
                    "brief": "A notes app.", "yolo_enabled": false, "turns": []});
                let (status, body) =
                    send(&b.d, Method::POST, "/api/sessions/preflight", req).await?;
                assert_eq!(status, StatusCode::OK, "{body}");
                let checks = &body["report"]["checks"];
                let want: Vec<String> = (project_off.iter())
                    .map(|n| format!("node_turned_off:{n}"))
                    .collect();
                assert_eq!(warned(checks), want, "{flow}: {checks}");
            }
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// Turned on for the session (`node_overrides`), the Breaker runs between the developer and QA
/// each round. Its failing test in round 1 reaches the developer of round 2 through QA and the
/// loop; its passing tests in round 2 let QA approve. Its start never moves the card: the card
/// goes back to work once per send back, when the developer starts (no second `findings_returned`).
#[tokio::test]
async fn a_session_that_turns_the_breaker_on_runs_it_between_developer_and_qa() -> TestResult {
    let b = bench().await?;
    let on = json!({"node_overrides": [{"node_id": BREAKER, "changes": {"enabled": true}}]});
    let outcome = b.run_card(on, BREAKER_ONCE).await;
    let prompts = b.prompts();
    b.d.shutdown().await;
    let (s, order, moves) = outcome?;
    let round = |i| [("agent-backend-dev", i), (BREAKER, i), ("agent-qa", i)];
    let want: Vec<_> = round(1).into_iter().chain(round(2)).collect();
    assert_eq!(order, started(&want));
    use BoardColumn::{Backlog, HumanReview, InProgress, ToTest};
    use CardMoveReason::{Checking, FindingsReturned, PassedChecks, Started};
    let want = [
        (Backlog, InProgress, Some(Started)),
        (InProgress, ToTest, Some(Checking)),
        (ToTest, InProgress, Some(FindingsReturned)),
        (InProgress, ToTest, Some(Checking)),
        (ToTest, HumanReview, Some(PassedChecks)),
    ];
    assert_eq!(moves, want);
    assert_eq!(s.cards.first().map(|c| c.iteration), Some(2));
    // The finding reached a developer's prompt (round 2) through QA's rejection and the loop.
    let prompts = prompts?;
    let developer = |p: &&String| p.contains("You are a backend developer");
    let reworked = prompts
        .iter()
        .filter(developer)
        .any(|p| p.contains(BREAKER_FINDING));
    assert!(
        reworked,
        "no developer prompt carries the Breaker's finding"
    );
    // The Breaker's report reached QA's prompt, after the developer's report.
    let told = (prompts.iter().filter(|p| p.contains(DEVELOPER_REPORT)))
        .filter_map(|p| Some((p.find(DEVELOPER_REPORT)?, p.find(BREAKER_REPORT)?)))
        .filter(|(developer, breaker)| developer < breaker)
        .count();
    assert_eq!(told, 2, "QA is not told the Breaker's report each round");
    let failed = |p: &&String| p.contains(DEVELOPER_REPORT) && p.contains(BREAKER_FAILED);
    assert_eq!(prompts.iter().filter(failed).count(), 1);
    let tester = prompts
        .iter()
        .filter(|p| p.contains("You are the adversarial tester"))
        .count();
    assert_eq!(tester, 2);
    Ok(())
}

/// A custom flow that names the Breaker (on) validates, imports and exports as it is, and the
/// same flow with a key in the Breaker's prompt is refused at import.
#[tokio::test]
async fn a_custom_flow_naming_the_breaker_validates_imports_and_exports() -> TestResult {
    let mut flow = shipped_team()?;
    flow["flow_id"] = json!("flw_breaker_custom");
    flow["name"] = json!("Team with a Breaker");
    flow["is_template"] = json!(false);
    let agents = flow["agents"].as_array_mut().ok_or("no agents")?;
    let breaker = (agents.iter_mut())
        .find(|a| a["node_id"] == BREAKER)
        .ok_or("no Breaker node")?;
    assert_eq!(breaker["agent_id"], "agt_starter_breaker");
    breaker.as_object_mut().ok_or("node")?.remove("enabled");
    let config: FlowConfigFile = serde_json::from_value(flow.clone())?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    flow_engine::validate_flow(&graph).map_err(|e| format!("{e:?}"))?;

    let b = bench().await?;
    let outcome = import_and_export(&b.d, flow).await;
    b.d.shutdown().await;
    outcome
}

async fn import_and_export(d: &RunningDaemon, flow: Value) -> TestResult {
    let mut keyed = flow.clone();
    let key = format!("sk-{}-{}", "ant-api03", "a1".repeat(20));
    for a in keyed["agents"].as_array_mut().into_iter().flatten() {
        if a["node_id"] == BREAKER {
            a["overrides"] = json!({"main_prompt": format!("Use {key} to test.")});
        }
    }
    let (status, body) = send(d, Method::POST, "/api/flows/import", keyed).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(!body.to_string().contains(&key), "{body}");

    let (status, body) = send(d, Method::POST, "/api/flows/import", flow).await?;
    assert!(status.is_success(), "{status} {body}");
    let uri = "/api/flows/flw_breaker_custom/export";
    let (status, exported) = send(d, Method::GET, uri, Value::Null).await?;
    assert!(status.is_success(), "{status} {exported}");
    let node = (exported["agents"].as_array().into_iter().flatten())
        .find(|a| a["node_id"] == BREAKER)
        .ok_or("the export lost the Breaker")?;
    assert_eq!(node["agent_id"], "agt_starter_breaker");
    assert_ne!(node["enabled"], json!(false));
    Ok(())
}
