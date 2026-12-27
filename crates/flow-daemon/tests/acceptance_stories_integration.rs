#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The acceptance stories (QUALITY-02), each against a daemon on 127.0.0.1:0 with its own
//! data folder and workspace, over the fake CLI of `tests/acceptance/fixtures/acceptance-flow.json`
//! (never a real CLI, no network). Every agent, flow, session request and expected number
//! comes from that fixture. Expectations follow the specs: AGENTS.md (sessions, Steps, Board,
//! Git isolation and result branches), `docs/api-reference.md`, the wire contracts in
//! `crates/flow-contracts` and, for delivery, D-057 with EPC-009 R1/R5 (only a session's
//! Delivery writes the person's branch, under its `DeliveryPolicy`; `AfterEachCard` is the
//! default).
//! Every wait polls a state with a bounded deadline; none sleeps a fixed time.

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
    AgentProfile, BoardColumn, CardExecutionState, CliProviderDetector, DeliverResponse,
    DeliveryOutcome, DeliveryRecord, EventFilter, EventPayload, EventStore, FlowConfigFile,
    FlowEngineBackend, HarnessDetection, HarnessId, LoginState, RunDetailsResponse, RunStatus,
    Session, SessionEvent, SessionStatus, SessionSummaryResponse, SessionUsageReport, TurnStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FIXTURE: &str = include_str!("../../../tests/acceptance/fixtures/acceptance-flow.json");
/// The longest any wait polls before the story fails.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);

/// The fixture's CLI, installed at the bench's script.
struct FakeCli {
    harness: String,
    path: PathBuf,
}

#[async_trait]
impl CliProviderDetector for FakeCli {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new(self.harness.as_str()),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.path.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

/// One story's folders (app data, workspace, the fake CLI's state) and its fixture entry.
/// The shared setup of every story.
struct Bench {
    _root: TempDir,
    data: PathBuf,
    ws: PathBuf,
    state: PathBuf,
    fixture: Value,
    story: Value,
    project: Option<Value>,
}

impl Bench {
    /// Makes the folders and the fake CLI; with `git`, the workspace is a repository with one
    /// commit on `main`.
    fn new(story: &str, git: bool) -> TestResult<Self> {
        let root = TempDir::new()?;
        let base = std::fs::canonicalize(root.path())?;
        let (data, ws, state) = (base.join("data"), base.join("ws"), base.join("cli"));
        for dir in [&data, &ws, &state] {
            std::fs::create_dir_all(dir)?;
        }
        let fixture: Value = serde_json::from_str(FIXTURE)?;
        let lines = fixture["fake_cli"].as_array().ok_or("no fake_cli")?;
        let script: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        let script = script
            .join("\n")
            .replace("@STATE@", &state.display().to_string())
            .replace(
                "@CARDS@",
                &serde_json::to_string(&fixture["planner_cards"])?,
            );
        let cli = state.join("cli");
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        if git {
            std::fs::write(ws.join("README.md"), "hello\n")?;
            git_out(&ws, &["init", "-q", "-b", "main"])?;
            git_out(&ws, &["add", "README.md"])?;
            git_out(&ws, &["commit", "-q", "-m", "base"])?;
            // The repository's own identity, so no commit in it needs the developer's config.
            git_out(&ws, &["config", "user.name", "Acceptance"])?;
            git_out(
                &ws,
                &["config", "user.email", "acceptance@prometheon.invalid"],
            )?;
            git_out(&ws, &["config", "commit.gpgsign", "false"])?;
        }
        let story = fixture["stories"][story].clone();
        if !story.is_object() {
            return Err("no such story in the fixture".into());
        }
        Ok(Self {
            _root: root,
            data,
            ws,
            state,
            fixture,
            story,
            project: None,
        })
    }

    fn expect(&self) -> &Value {
        &self.story["expect"]
    }

    /// Starts a daemon on this bench's data folder (again, after a restart).
    async fn boot(&self) -> TestResult<RunningDaemon> {
        let config = DaemonConfig {
            data_dir: self.data.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let harness = self.fixture["cli"]["harness_id"]
            .as_str()
            .ok_or("no harness")?;
        let cli = FakeCli {
            harness: harness.to_owned(),
            path: self.state.join("cli"),
        };
        Ok(start_daemon_with_detector(support::accepted(config), Arc::new(cli)).await?)
    }

    /// Boots, saves the fixture's agents and this story's flow, makes the workspace's project
    /// and launches the story's session.
    async fn launch(&mut self) -> TestResult<(RunningDaemon, Session)> {
        let d = self.boot().await?;
        self.save_agents_and_flow(&d).await?;
        let body = json!({"name": "Acceptance", "description": "", "root_path": self.ws});
        let (st, project) = api(&d, Method::POST, "/api/projects", body).await?;
        assert_eq!(st, StatusCode::CREATED, "{project}");
        let mut req = self.story["session"].clone();
        req["project_id"] = project["id"].clone();
        req["flow_id"] = self.story["flow_id"].clone();
        req["turns"] = json!([]);
        self.project = Some(project);
        let (st, body) = api(&d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");
        Ok((d, serde_json::from_value(body)?))
    }

    async fn save_agents_and_flow(&self, d: &RunningDaemon) -> TestResult {
        let cli = &self.fixture["cli"];
        let tools = json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
        for agent in self.fixture["agents"].as_array().ok_or("no agents")? {
            let profile: AgentProfile = serde_json::from_value(json!({
                "id": agent["id"], "project_id": null, "name": agent["name"], "role": "worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": cli["harness_id"], "model": cli["model"], "effort": null,
                    "system_prompt": "", "main_prompt": agent["prompt"], "tools": tools},
                "output_contract": agent["contract"], "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
                "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
            }))?;
            let registry = d.state().harness_registry.as_ref();
            persist_global_agent_profile_file_first(
                &d.state().db,
                &self.data,
                &profile,
                registry,
                false,
                None,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        }
        let steps: Vec<Value> = (self.story["steps"].as_array().ok_or("no steps")?.iter())
            .enumerate()
            .map(|(i, step)| {
                let mut step = step.clone();
                step["order_index"] = json!(i + 1);
                step["description"] = json!("");
                step
            })
            .collect();
        let nodes: Vec<Value> = (self.story["nodes"].as_array().ok_or("no nodes")?.iter())
            .enumerate()
            .map(|(i, node)| {
                let mut node = node.clone();
                node["label"] = node["node_id"].clone();
                node["position"] = json!({"x": i + 1, "y": 0});
                node
            })
            .collect();
        let links: Vec<Value> = (self.story["links"].as_array().ok_or("no links")?.iter())
            .enumerate()
            .map(|(i, l)| {
                json!({"id": format!("e{i}"), "from_node": l[0], "from_port": l[1], "to_node": l[2],
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
            })
            .collect();
        let id = &self.story["flow_id"];
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": steps, "inputs": [], "loops": [], "agents": nodes, "connections": links,
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        let (st, body) = api(d, Method::POST, "/api/flows", graph).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");
        Ok(())
    }

    /// How many times the fake CLI ran with `marker`.
    fn calls(&self, marker: &str) -> usize {
        let log = std::fs::read_to_string(self.state.join("calls")).unwrap_or_default();
        log.lines().filter(|l| *l == marker).count()
    }

    /// The fixture's `expect.calls`, checked against the CLI's log.
    fn check_calls(&self) -> TestResult {
        for (marker, want) in self.expect()["calls"].as_object().ok_or("no calls")? {
            assert_eq!(Some(self.calls(marker) as u64), want.as_u64(), "{marker}");
        }
        Ok(())
    }

    /// Polls `what` until it answers `Some`, failing after [`DEADLINE`].
    async fn until<T, F, Fut>(&self, label: &str, mut what: F) -> TestResult<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = TestResult<Option<T>>>,
    {
        let end = tokio::time::Instant::now() + DEADLINE;
        while tokio::time::Instant::now() < end {
            if let Some(found) = what().await? {
                return Ok(found);
            }
            tokio::time::sleep(POLL).await;
        }
        Err(format!("timed out waiting for {label}").into())
    }

    /// Reads the session until `done` holds for it.
    async fn wait(
        &self,
        d: &RunningDaemon,
        s: &Session,
        label: &str,
        done: impl Fn(&Session) -> bool,
    ) -> TestResult<Session> {
        let uri = format!("/api/sessions/{}", s.id);
        self.until(label, || async {
            let read: Session = serde_json::from_value(ok(d, Method::GET, &uri).await?)?;
            Ok(done(&read).then_some(read))
        })
        .await
    }

    /// The session's stored events, oldest first.
    async fn events(&self, d: &RunningDaemon, s: &Session) -> TestResult<Vec<SessionEvent>> {
        let store = d.state().workspaces.open(&self.ws).await?;
        let filter = EventFilter {
            session_id: Some(s.id.clone()),
            run_id: None,
        };
        let log = store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        Ok(log
            .into_iter()
            .filter_map(|e| match e.payload {
                EventPayload::Session(event) => Some(event),
                EventPayload::Run(_) => None,
            })
            .collect())
    }
}

async fn api(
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
    let bytes = to_bytes(resp.into_body(), 8 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A GET or an empty POST that must succeed.
async fn ok(d: &RunningDaemon, method: Method, uri: &str) -> TestResult<Value> {
    match api(d, method, uri, json!({})).await? {
        (status, body) if status.is_success() => Ok(body),
        (status, body) => Err(format!("{uri}: {status} {body}").into()),
    }
}

fn git_out(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@prometheon.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn titles(s: &Session) -> Vec<&str> {
    s.turns.iter().map(|t| t.title.as_str()).collect()
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Session launch: the launch answers the new session with one turn per step, in the flow's
/// order, a frozen launch snapshot, and it runs to Completed with every turn Done, each
/// step's agent once; the log opens with the session's start.
#[tokio::test]
async fn story_session_launch() -> TestResult {
    let mut b = Bench::new("session_launch", false)?;
    let (d, s) = b.launch().await?;
    assert_eq!(titles(&s), strings(&b.expect()["turn_titles"]));
    assert!(s.launch_snapshot.is_some(), "the launch is frozen");
    let done = b
        .wait(&d, &s, "Completed", |s| {
            s.status == SessionStatus::Completed
        })
        .await?;
    assert!(
        done.turns.iter().all(|t| t.status == TurnStatus::Done),
        "{:?}",
        done.turns
    );
    b.check_calls()?;
    let log = b.events(&d, &s).await?;
    assert!(
        matches!(log.first(), Some(SessionEvent::SessionStarted { .. })),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|e| matches!(e, SessionEvent::SessionFinished { .. }))
    );
    d.shutdown().await;
    Ok(())
}

/// Checked spec retry: the step's checker rejects the first spec, the writer runs again with
/// the finding in its prompt, the second check passes and the session goes on to Completed.
#[tokio::test]
async fn story_checked_spec_retry() -> TestResult {
    let mut b = Bench::new("checked_spec_retry", false)?;
    let (d, s) = b.launch().await?;
    let done = b
        .wait(&d, &s, "Completed", |s| {
            s.status == SessionStatus::Completed
        })
        .await?;
    let step = b.expect()["checked_step"].as_str().ok_or("no step")?;
    let turn = (done.turns.iter().find(|t| t.title == step)).ok_or("no checked turn")?;
    let results: Vec<Value> = (turn.spec_checks.iter().flatten())
        .map(|c| json!(c.passed))
        .collect();
    assert_eq!(Some(&results), b.expect()["check_results"].as_array());
    b.check_calls()?;
    let finding = b.expect()["finding"].as_str().ok_or("no finding")?;
    let log = b.events(&d, &s).await?;
    let checks = log
        .iter()
        .filter(|e| matches!(e, SessionEvent::SpecChecked { .. }));
    assert_eq!(checks.count(), results.len(), "each check is logged");
    // The revision saw what the check found: the writer's second prompt carries it.
    let prompts = std::fs::read_to_string(b.state.join("spec.prompts"))?;
    let revised: Vec<bool> = prompts.lines().map(|p| p.contains(finding)).collect();
    assert_eq!(revised, [false, true], "{prompts}");
    d.shutdown().await;
    Ok(())
}

/// Card routing and completion: the plan step's cards land on the Board, each card is routed
/// to the per-card step's agent once (its own prompt names it, and no other card), each moves
/// Backlog, In progress, Done, and the session completes.
#[tokio::test]
async fn story_card_routing_and_completion() -> TestResult {
    let mut b = Bench::new("card_routing", false)?;
    let (d, s) = b.launch().await?;
    let done = b
        .wait(&d, &s, "Completed", |s| {
            s.status == SessionStatus::Completed
        })
        .await?;
    let expected = b.expect()["cards"].as_array().ok_or("no cards")?;
    let mut got: Vec<(String, String)> = (done.cards.iter())
        .map(|c| (c.code.clone(), c.title.clone()))
        .collect();
    got.sort();
    let want: Vec<(String, String)> = (expected.iter())
        .map(|c| {
            (
                c[0].as_str().unwrap_or_default().to_owned(),
                c[1].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(got, want);
    assert!(
        done.cards.iter().all(|c| c.column == BoardColumn::Done),
        "{:?}",
        done.cards
    );
    b.check_calls()?;
    // Each card's build prompt names that card and no other, once the plan step's whole
    // output (it lists every card and is handed on to the next step) is set aside.
    let prompts = std::fs::read_to_string(b.state.join("card.prompts"))?;
    let handoff = serde_json::to_string(&b.fixture["planner_cards"])?;
    let named: Vec<Vec<&str>> = (prompts.lines())
        .map(|p| p.replace(&handoff, ""))
        .map(|p| {
            (want.iter().map(|(_, t)| t.as_str()))
                .filter(|t| p.contains(t))
                .collect()
        })
        .collect();
    let mut once: Vec<&str> = named.iter().filter_map(|n| n.first().copied()).collect();
    once.sort_unstable();
    let mut titles: Vec<&str> = want.iter().map(|(_, t)| t.as_str()).collect();
    titles.sort_unstable();
    assert!(named.iter().all(|n| n.len() == 1), "{prompts}");
    assert_eq!(once, titles, "{prompts}");
    // Each card ran once in the per-card step, as its own unit of work.
    let store = d.state().workspaces.open(&b.ws).await?;
    let build = &done.turns.last().ok_or("no per-card turn")?.id;
    let units = store.db().list_checkpoints(&s.id).await?;
    for card in &done.cards {
        let ran = (units.iter())
            .filter(|u| &u.turn_id == build && u.card_id.as_ref() == Some(&card.id))
            .map(|u| u.state)
            .collect::<Vec<_>>();
        assert_eq!(ran, [CardExecutionState::Succeeded], "{}", card.code);
    }
    let log = b.events(&d, &s).await?;
    for card in &done.cards {
        let moves: Vec<(BoardColumn, BoardColumn)> = (log.iter())
            .filter_map(|e| {
                let SessionEvent::CardMoved {
                    card_id, from, to, ..
                } = e
                else {
                    return None;
                };
                (*card_id == card.id).then_some((*from, *to))
            })
            .collect();
        assert_eq!(
            moves,
            [
                (BoardColumn::Backlog, BoardColumn::InProgress),
                (BoardColumn::InProgress, BoardColumn::Done)
            ],
            "{}",
            card.code
        );
    }
    d.shutdown().await;
    Ok(())
}

/// A human gate answered: before the gated step the session waits in Needs you with the gate's
/// prompt and the gated agent has not run; an approval is taken once (a repeat is 409), the
/// gated step runs and the session completes with nothing left waiting.
#[tokio::test]
async fn story_human_gate_answered() -> TestResult {
    let mut b = Bench::new("human_gate", false)?;
    let (d, s) = b.launch().await?;
    let sid = json!(s.id);
    let item = b
        .until("an open gate in Needs you", || async {
            let items = ok(&d, Method::GET, "/api/attention").await?;
            let found = (items["items"].as_array().into_iter().flatten())
                .find(|i| i["session_id"] == sid && i["gate"].is_object());
            Ok(found.cloned())
        })
        .await?;
    let expect = b.expect();
    assert_eq!(item["kind"], expect["attention_kind"]);
    let gate = &item["gate"];
    assert_eq!(gate["prompt"], expect["gate_prompt"]);
    let waiting = b
        .wait(&d, &s, "Needs you", |s| s.status == SessionStatus::NeedsYou)
        .await?;
    let marker = expect["gated_marker"].as_str().ok_or("no marker")?;
    assert_eq!(
        b.calls(marker),
        0,
        "the gated step waits: {:?}",
        waiting.turns
    );
    let uri = format!(
        "/api/sessions/{}/gates/{}/decide",
        s.id,
        gate["gate_id"].as_str().ok_or("no gate id")?
    );
    let approve = json!({"expected_version": gate["version"], "decision": {"decision": "approve"}});
    let (st, body) = api(&d, Method::POST, &uri, approve.clone()).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let (st, _) = api(&d, Method::POST, &uri, approve).await?;
    assert_eq!(st, StatusCode::CONFLICT, "a gate is decided once");
    b.wait(&d, &s, "Completed", |s| {
        s.status == SessionStatus::Completed
    })
    .await?;
    assert_eq!(b.calls(marker), 1);
    let items = ok(&d, Method::GET, "/api/attention").await?;
    let left = (items["items"].as_array().into_iter().flatten()).any(|i| i["session_id"] == sid);
    assert!(!left, "nothing of the session waits: {items}");
    d.shutdown().await;
    Ok(())
}

/// Pause and resume across a daemon restart: a pause lets the running step finish and starts
/// no next one; the session is still Paused after the daemon stops and starts again on the same
/// data folder and workspace, no step reran, and a resume runs the rest to Completed.
#[tokio::test]
async fn story_pause_and_resume_across_a_restart() -> TestResult {
    let mut b = Bench::new("pause_resume_restart", false)?;
    std::fs::write(b.state.join("hold"), "")?;
    let (d, s) = b.launch().await?;
    let holding = b.state.join("holding");
    b.until("the long step running", || async {
        Ok(holding.exists().then_some(()))
    })
    .await?;
    let pause = format!("/api/sessions/{}/pause", s.id);
    let (st, body) = api(&d, Method::POST, &pause, json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["status"], json!(SessionStatus::Pausing));
    std::fs::remove_file(b.state.join("hold"))?;
    let paused = b
        .wait(&d, &s, "Paused", |s| s.status == SessionStatus::Paused)
        .await?;
    let statuses: Vec<_> = paused.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Done, TurnStatus::Pending]);
    d.shutdown().await;

    let d = b.boot().await?;
    let uri = format!("/api/sessions/{}", s.id);
    let again: Session = serde_json::from_value(ok(&d, Method::GET, &uri).await?)?;
    assert_eq!(
        again.status,
        SessionStatus::Paused,
        "a pause outlives a restart"
    );
    let statuses: Vec<_> = again.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Done, TurnStatus::Pending]);
    let resume = format!("/api/sessions/{}/resume", s.id);
    let (st, body) = api(&d, Method::POST, &resume, json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    b.wait(&d, &s, "Completed", |s| {
        s.status == SessionStatus::Completed
    })
    .await?;
    b.check_calls()?;
    let log = b.events(&d, &s).await?;
    assert!(
        log.iter()
            .any(|e| matches!(e, SessionEvent::SessionResumed { .. }))
    );
    d.shutdown().await;
    Ok(())
}

/// What the person's repository shows: HEAD, its commit, the index, the working tree and their
/// own branches (not the app's `prometheon/` ones).
fn person_view(ws: &Path, prefix: &str) -> TestResult<Vec<String>> {
    let refs = git_out(ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
    let app = format!("refs/heads/{prefix}");
    let own: Vec<&str> = (refs.lines())
        .filter(|l| !l.starts_with(&app) && !l.starts_with("refs/flows/"))
        .collect();
    Ok(vec![
        git_out(ws, &["symbolic-ref", "HEAD"])?,
        git_out(ws, &["rev-parse", "HEAD"])?,
        git_out(ws, &["ls-files", "--stage"])?,
        git_out(ws, &["status", "--porcelain", "--untracked-files=all"])?,
        own.join("\n"),
    ])
}

/// The fixture's text field `k` of the story's `expect`.
fn text(expect: &Value, k: &str) -> String {
    expect[k].as_str().unwrap_or_default().to_owned()
}

/// The person's branch carries the delivered work: it points at `delivered`, holds the file,
/// HEAD still names it, the checkout is clean and no remote was added.
fn assert_delivered(ws: &Path, expect: &Value, delivered: &str) -> TestResult {
    let branch = text(expect, "user_branch");
    assert_eq!(git_out(ws, &["rev-parse", &branch])?, delivered);
    let shown = git_out(ws, &["show", &format!("{branch}:{}", text(expect, "file"))])?;
    assert_eq!(shown, text(expect, "content"));
    assert_eq!(
        git_out(ws, &["symbolic-ref", "HEAD"])?,
        text(expect, "user_head_ref")
    );
    let status = git_out(ws, &["status", "--porcelain", "--untracked-files=all"])?;
    assert_eq!(status, "", "the checkout is clean");
    assert_eq!(git_out(ws, &["remote"])?, "");
    Ok(())
}

/// The session's delivery records.
async fn deliveries(d: &RunningDaemon, s: &Session) -> TestResult<Vec<DeliveryRecord>> {
    let uri = format!("/api/sessions/{}/deliveries", s.id);
    Ok(serde_json::from_value(ok(d, Method::GET, &uri).await?)?)
}

/// Local Git delivery on request: under `Manual` a session's committed work waits on an app
/// branch under `prometheon/` and the person's repository is untouched; asking for the delivery
/// moves their branch, and only it, onto the work, with one record. Before that, a plain run
/// publishes its own commit of the work as `prometheon/run-<8 hex>`, listed in its
/// `result_branches`, and changes nothing of theirs.
#[tokio::test]
async fn story_local_git_delivery() -> TestResult {
    let mut b = Bench::new("git_delivery", true)?;
    b.story["session"]["delivery_policy"] = b.story["manual_policy"].clone();
    let expect = b.expect().clone();
    let field = |k: &str| text(&expect, k);
    let (prefix, file, content) = (field("branch_prefix"), field("file"), field("content"));
    let before = person_view(&b.ws, &prefix)?;
    let user_head = git_out(&b.ws, &["rev-parse", &field("user_branch")])?;
    let (d, s) = b.launch().await?;
    let outcome = async {
        let done = b
            .wait(&d, &s, "ended", |s| {
                matches!(s.status, SessionStatus::Completed | SessionStatus::Failed)
            })
            .await?;
        assert_eq!(done.status, SessionStatus::Completed, "{:?}", done.turns);
        let app_refs = format!("refs/heads/{prefix}");
        let listed = git_out(
            &b.ws,
            &["for-each-ref", "--format=%(refname:short)", &app_refs],
        )?;
        let carrying: Vec<&str> = (listed.lines())
            .filter(|branch| {
                git_out(&b.ws, &["show", &format!("{branch}:{file}")]).is_ok_and(|c| c == content)
            })
            .collect();
        assert!(!carrying.is_empty(), "a branch carries the work: {listed}");
        assert_eq!(
            person_view(&b.ws, &prefix)?,
            before,
            "nothing moves until the delivery is asked for"
        );
        assert!(deliveries(&d, &s).await?.is_empty());

        let project = b.project.as_ref().ok_or("no project")?;
        let uri = format!(
            "/api/flows/{}/runs",
            b.story["flow_id"].as_str().unwrap_or_default()
        );
        let (st, run) = api(&d, Method::POST, &uri, json!({"project_id": project["id"]})).await?;
        assert!(st.is_success(), "{run}");
        let run_uri = format!("/api/runs/{}", run["run_id"].as_str().ok_or("no run id")?);
        let details: RunDetailsResponse = b
            .until("the run's end", || async {
                let read: RunDetailsResponse =
                    serde_json::from_value(ok(&d, Method::GET, &run_uri).await?)?;
                let ended = matches!(
                    read.summary.status,
                    RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
                );
                Ok(ended.then_some(read))
            })
            .await?;
        assert_eq!(details.summary.status, RunStatus::Succeeded);
        let branches = details.result_branches.unwrap_or_default();
        let [published] = branches.as_slice() else {
            return Err(format!("one result branch: {branches:?}").into());
        };
        let suffix = (published.branch)
            .strip_prefix(&field("run_branch_prefix"))
            .ok_or("not a run branch")?;
        assert!(
            suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_hexdigit()),
            "{}",
            published.branch
        );
        assert_eq!(
            git_out(&b.ws, &["rev-parse", &published.branch])?,
            published.commit
        );
        let shown = git_out(&b.ws, &["show", &format!("{}:{file}", published.branch)])?;
        assert_eq!(shown, content);
        let brought = git_out(
            &b.ws,
            &["diff", "--name-only", &user_head, &published.commit],
        )?;
        assert_eq!(brought, file, "the run's own commit brings the file");
        assert_eq!(
            person_view(&b.ws, &prefix)?,
            before,
            "a plain run leaves the person's repository as it was"
        );

        let uri = format!("/api/sessions/{}/deliver", s.id);
        let (st, body) = api(&d, Method::POST, &uri, json!({})).await?;
        assert_eq!(st, StatusCode::OK, "{body}");
        let results = body["results"].as_array().ok_or("no results")?;
        let outcomes: Vec<&Value> = results.iter().map(|r| &r["outcome"]["outcome"]).collect();
        assert_eq!(outcomes, [&expect["outcome"]], "{body}");
        let answer: DeliverResponse = serde_json::from_value(body)?;
        let delivered = match answer.results.first().map(|r| &r.outcome) {
            Some(DeliveryOutcome::Delivered {
                previous_head,
                delivered_head,
            }) => {
                assert_eq!(previous_head, &user_head, "the delivery can be taken back");
                delivered_head.clone()
            }
            other => return Err(format!("not delivered: {other:?}").into()),
        };
        assert_delivered(&b.ws, &expect, &delivered)?;
        let records = deliveries(&d, &s).await?;
        assert_eq!(Some(records.len() as u64), expect["deliveries"].as_u64());
        let heads: Vec<(&str, &str, &str)> = (records.iter())
            .map(|r| {
                let (t, p, h) = (&r.target_branch, &r.previous_head, &r.delivered_head);
                (t.as_str(), p.as_str(), h.as_str())
            })
            .collect();
        let user_branch = field("user_branch");
        let want = (user_branch.as_str(), user_head.as_str(), delivered.as_str());
        assert_eq!(heads, [want]);
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// Local Git delivery at the default timing (`AfterEachCard`): with no delivery policy and no
/// request, the round's end delivers the work onto the person's branch, with one record.
#[tokio::test]
async fn story_local_git_delivery_at_the_default_timing() -> TestResult {
    let mut b = Bench::new("git_delivery", true)?;
    let expect = b.expect().clone();
    let user_head = git_out(&b.ws, &["rev-parse", &text(&expect, "user_branch")])?;
    let (d, s) = b.launch().await?;
    let outcome = async {
        let done = b
            .wait(&d, &s, "ended", |s| {
                matches!(s.status, SessionStatus::Completed | SessionStatus::Failed)
            })
            .await?;
        assert_eq!(done.status, SessionStatus::Completed, "{:?}", done.turns);
        let records = b
            .until("the delivery's record", || async {
                let read = deliveries(&d, &s).await?;
                Ok((!read.is_empty()).then_some(read))
            })
            .await?;
        assert_eq!(Some(records.len() as u64), expect["deliveries"].as_u64());
        let [record] = records.as_slice() else {
            return Err(format!("one delivery: {records:?}").into());
        };
        assert_eq!(record.target_branch, text(&expect, "user_branch"));
        assert_eq!(record.previous_head, user_head);
        assert_delivered(&b.ws, &expect, &record.delivered_head)?;
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// Summary and Usage numbers: the session's usage totals are the sum of what each run
/// reported (no count missing), one row per turn, and the Summary's per-agent runs and tokens
/// agree with the same records.
#[tokio::test]
async fn story_summary_and_usage_numbers() -> TestResult {
    let mut b = Bench::new("summary_usage", false)?;
    let (d, s) = b.launch().await?;
    b.wait(&d, &s, "Completed", |s| {
        s.status == SessionStatus::Completed
    })
    .await?;
    let expect = b.expect().clone();
    let want = |k: &str| expect[k].as_u64();
    let uri = format!("/api/sessions/{}/usage", s.id);
    let usage: SessionUsageReport = b
        .until("every run's usage", || async {
            let read: SessionUsageReport =
                serde_json::from_value(ok(&d, Method::GET, &uri).await?)?;
            let all = Some(u64::from(read.totals.invocations)) == want("invocations");
            Ok(all.then_some(read))
        })
        .await?;
    let t = &usage.totals;
    assert_eq!(
        (t.tokens.input_tokens, t.tokens.output_tokens),
        (want("input_tokens"), want("output_tokens"))
    );
    assert_eq!((t.input_not_reported, t.output_not_reported), (0, 0));
    assert!(
        usage.incomplete_agents.is_empty(),
        "{:?}",
        usage.incomplete_agents
    );
    assert_eq!(usage.by_turn.len(), s.turns.len());
    let turn_tokens: u64 = (usage.by_turn.iter())
        .map(|r| r.tokens.input_tokens.unwrap_or(0) + r.tokens.output_tokens.unwrap_or(0))
        .sum();
    assert_eq!(
        Some(turn_tokens),
        want("input_tokens")
            .zip(want("output_tokens"))
            .map(|(i, o)| i + o)
    );

    let uri = format!("/api/sessions/{}/summary", s.id);
    let summary: SessionSummaryResponse = serde_json::from_value(ok(&d, Method::GET, &uri).await?)?;
    let report = &summary.report;
    assert_eq!(
        (report.status, report.title.as_str()),
        (SessionStatus::Completed, s.title.as_str())
    );
    let mut agents: Vec<(String, u64, u64)> = (report.agents.iter())
        .map(|a| (a.agent_name.clone(), u64::from(a.runs), a.tokens))
        .collect();
    agents.sort();
    let expected: Vec<(String, u64, u64)> = (expect["agents"].as_array().into_iter().flatten())
        .map(|a| {
            (
                a[0].as_str().unwrap_or_default().to_owned(),
                a[1].as_u64().unwrap_or(0),
                a[2].as_u64().unwrap_or(0),
            )
        })
        .collect();
    assert_eq!(agents, expected);
    d.shutdown().await;
    Ok(())
}
