#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The shipped Standard product team (`tpl_software_factory` with its four role agents).
//!
//! In a fresh data directory it is seeded once across restarts, and at a higher shipped version
//! an unedited copy follows it while an edited copy is kept and offered the update (no CLI).
//! Then real sessions run the shipped flow over one fake CLI (`tests/fixtures/fake-standard-
//! team.mjs`, standing in for `claude` and `codex`, never a real one): Spec written once by the
//! PM alone, Planning held to the appetite the PM named and repaired, the selection gate and the
//! round team it leaves, the first card's docs landing on the project's branch once approved,
//! and the two ways a session skips a step (a finished spec, cards the person writes). A checked Spec step (its revision nobody asks for, the documents it locks and
//! questions along talk lines) runs on the team's earlier shape kept as a test fixture
//! (`tests/fixtures/flows/standard-team-v8.json`), since the shipped team no longer checks its
//! spec.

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
    AgentId, AppetiteChoice, CliProviderDetector, DefinitionUpdate, DefinitionUpdates, EventFilter,
    EventPayload, EventStore, HarnessDetection, HarnessId, LoginState, NodeId, RoundTeamRole,
    Session, SessionEvent, SessionId, SessionStatus, StoredEvent, TurnId, TurnStatus,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, RunningDaemon, WorkspaceLookup,
    agent_configs::seed_preconfigured_agents_from_dir,
    definition_updates::definition_updates,
    definitions::{
        build_harness_registry, load_agent_definition_entries_from,
        load_flow_definition_entries_from,
    },
    flow_configs::{FLOW_TEMPLATES_SUBDIR, ensure_flow_templates_seeded_from},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const TEAM: &str = "tpl_software_factory";
const AGENTS: [&str; 4] = [
    "agt_starter_pm",
    "agt_starter_backend",
    "agt_starter_frontend",
    "agt_starter_qa",
];

/// The bound on one HTTP call, and on each wait for a session to reach a point.
const WAIT: Duration = Duration::from_secs(60);

/// One call to the daemon, bounded by [`WAIT`]: its status and its JSON body (`null` if none).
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

async fn get(d: &RunningDaemon, uri: &str) -> TestResult<Value> {
    let (status, body) = send(d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    Ok(body)
}

/// Starts a daemon on `data` (no CLI detected) and checks it lists the team's template and
/// each of its agents exactly once.
async fn listed_once(data: &Path) -> TestResult {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let templates = get(&d, "/api/flow-graph-templates").await;
    let agents = get(&d, "/api/agents").await;
    d.shutdown().await;
    let (templates, agents) = (templates?, agents?);
    let count = |list: &Value, id: &str| {
        (list.as_array().into_iter().flatten())
            .filter(|v| v["id"] == id)
            .count()
    };
    assert_eq!(count(&templates, TEAM), 1, "{templates}");
    for id in AGENTS {
        assert_eq!(count(&agents, id), 1, "{id}");
    }
    Ok(())
}

/// A shipped definitions folder holding every shipped flow and agent, the team's `bump` above
/// their shipped version. Returns the team template's version there.
fn shipped_root(root: &Path, bump: u64) -> TestResult<u64> {
    let mut team_version = 0;
    for (sub, id_key, entries, team) in [
        (
            "flows",
            "flow_id",
            load_flow_definition_entries_from(None),
            &[TEAM][..],
        ),
        (
            "agents",
            "agent_id",
            load_agent_definition_entries_from(None),
            &AGENTS[..],
        ),
    ] {
        std::fs::create_dir_all(root.join(sub))?;
        for (name, text) in entries {
            let mut body: Value = serde_json::from_str(&text)?;
            let id = body[id_key].as_str().unwrap_or_default().to_owned();
            if team.contains(&id.as_str()) {
                let shipped = body["definition_version"].as_u64().ok_or("no version")?;
                body["definition_version"] = json!(shipped + bump);
                if id == TEAM {
                    team_version = shipped + bump;
                }
            }
            std::fs::write(root.join(sub).join(name), body.to_string())?;
        }
    }
    Ok(team_version)
}

fn read_json(path: &Path) -> TestResult<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

fn offer(id: &str, installed: u64, available: u64) -> TestResult<DefinitionUpdate> {
    let offer = json!({"id": id, "installed_version": installed, "available_version": available});
    Ok(serde_json::from_value(offer)?)
}

#[tokio::test]
async fn the_team_is_seeded_once_and_follows_a_newer_shipped_version_unless_edited() -> TestResult {
    let (data, v_next, v_after) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // A fresh data directory, started twice: the team and its agents once, the copy untouched.
    listed_once(data.path()).await?;
    let template = (data.path().join(FLOW_TEMPLATES_SUBDIR)).join(format!("{TEAM}.json"));
    let seeded = std::fs::read_to_string(&template)?;
    listed_once(data.path()).await?;
    assert_eq!(std::fs::read_to_string(&template)?, seeded);

    // The PM gets a user file (an edited copy); the other three agents follow the shipped files.
    let pm = (load_agent_definition_entries_from(None).into_iter())
        .filter_map(|(_, text)| serde_json::from_str::<Value>(&text).ok())
        .find(|v| v["agent_id"] == AGENTS[0])
        .ok_or("no shipped PM")?;
    let installed = pm["definition_version"].as_u64().ok_or("no PM version")?;
    let mut edited = pm;
    edited["name"] = json!("My PM");
    let agent_file = |id: &str| data.path().join(format!("agents/{id}.json"));
    std::fs::create_dir_all(data.path().join("agents"))?;
    std::fs::write(agent_file(AGENTS[0]), edited.to_string())?;
    let pm_text = std::fs::read_to_string(agent_file(AGENTS[0]))?;

    // A higher shipped version: what a daemon start seeds from it.
    let version = shipped_root(v_next.path(), 1)?;
    ensure_flow_templates_seeded_from(data.path(), Some(v_next.path())).await?;
    let db = DaemonDb::connect(data.path()).await?;
    let registry = build_harness_registry(None);
    seed_preconfigured_agents_from_dir(&db, data.path(), Some(v_next.path()), registry.as_ref())
        .await?;
    // The unedited template copy follows it; the edited PM is kept and offered it, the other
    // agents have nothing to offer.
    assert_eq!(read_json(&template)?["definition_version"], json!(version));
    let updates = definition_updates(data.path(), Some(v_next.path())).await;
    let want = DefinitionUpdates {
        flow_templates: Vec::new(),
        agents: vec![offer(AGENTS[0], installed, installed + 1)?],
    };
    assert_eq!(updates, want);
    assert_eq!(std::fs::read_to_string(agent_file(AGENTS[0]))?, pm_text);
    for id in AGENTS {
        let name = db.get_agent(&AgentId::new(id)).await?.ok_or(id)?.name;
        let own = id == AGENTS[0];
        assert_eq!(
            (name == "My PM", agent_file(id).exists()),
            (own, own),
            "{id}: {name}"
        );
    }

    // Edited now, the template copy is left as it is at the next shipped version, and offered.
    let mut mine = read_json(&template)?;
    mine["name"] = json!("Our product team");
    std::fs::write(&template, mine.to_string())?;
    let next = shipped_root(v_after.path(), 2)?;
    ensure_flow_templates_seeded_from(data.path(), Some(v_after.path())).await?;
    let kept = read_json(&template)?;
    assert_eq!(
        (&kept["name"], &kept["definition_version"]),
        (&json!("Our product team"), &json!(version))
    );
    let updates = definition_updates(data.path(), Some(v_after.path())).await;
    assert_eq!(updates.flow_templates, vec![offer(TEAM, version, next)?]);
    Ok(())
}

// Sessions of the shipped flow over the fake CLI. These texts are the fake's (see its header).
const FINDING: &str = "The specification does not say what the user sees when saving fails.";
const MARKER: &str = "When saving fails, the user sees why and can try again.";
const QUESTION: &str = "Which screen shows the saved note first?";
const ANSWER: &str = "The note list shows the saved note first.";
const BRIEF: &str = "A notes app where people save a note and see it in a list.";

/// Reports the fake as both CLIs the team's agents run on (`claude`, `codex`), signed in.
struct FakeTeam(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [("ClaudeCode", "claude"), ("Codex", "codex")]
            .into_iter()
            .map(|(id, binary)| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.0.join(binary)),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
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
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// Boots a daemon over the fake CLI (shims `<root>/bin/claude` and `<root>/bin/codex`) with one
/// project, the Git workspace `<root>/ws` holding one commit. Returns the project's id.
async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value, PathBuf)> {
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    for binary in ["claude", "codex"] {
        let shim = bin.join(binary);
        let script = format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display());
        std::fs::write(&shim, script)?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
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
    let req = json!({"name": "Notes", "description": "", "root_path": ws});
    let (status, project) = send(&d, Method::POST, "/api/projects", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    Ok((d, project["id"].clone(), ws))
}

/// Starts a session of the shipped team on `project` from [`BRIEF`], with `extra` fields (a
/// `flow_id` among them runs another flow).
async fn launch(d: &RunningDaemon, project: &Value, extra: Value) -> TestResult<String> {
    let mut req = json!({"project_id": project, "flow_id": TEAM, "title": "Notes", "brief": BRIEF,
        "yolo_enabled": false, "turns": []});
    for (key, value) in extra.as_object().into_iter().flatten() {
        req[key] = value.clone();
    }
    let (status, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(body["id"].as_str().ok_or("no session id")?.to_owned())
}

async fn session(d: &RunningDaemon, sid: &str) -> TestResult<Session> {
    Ok(serde_json::from_value(
        get(d, &format!("/api/sessions/{sid}")).await?,
    )?)
}

/// What the session asks of the person now: its open attention items.
async fn asks(d: &RunningDaemon, sid: &str) -> TestResult<Vec<Value>> {
    let items = get(d, "/api/attention").await?;
    let ours = items["items"].as_array().into_iter().flatten();
    let ours = ours.filter(|i| i["session_id"] == json!(sid));
    Ok(ours.cloned().collect())
}

fn is_selection(item: &Value) -> bool {
    item["gate"]["kind"] == "select_items"
}

/// Planning waits at the selection gate: the gate is open and, in the same read, the turn too.
fn planning_waits(s: &Session, items: &[Value]) -> bool {
    items.iter().any(is_selection)
        && turn(s, "turn_2_plan").is_ok_and(|t| t.status == TurnStatus::WaitingForYou)
}

fn activity(s: &Session) -> Vec<String> {
    let lines = s.turns.iter().flat_map(|t| {
        let texts = t.activity.iter().map(|a| a.text.clone());
        std::iter::once(format!("{} {:?}", t.title, t.status)).chain(texts)
    });
    lines.collect()
}

/// Polls session `sid` (every 100 ms, for at most [`WAIT`]) until `done` holds for what it asks
/// of the person and the session read just after. Returns the session, with every kind of gate
/// the person was shown on the way.
async fn wait_for(
    d: &RunningDaemon,
    sid: &str,
    what: &str,
    done: impl Fn(&Session, &[Value]) -> bool,
) -> TestResult<(Session, Vec<String>)> {
    let (start, mut shown) = (Instant::now(), Vec::new());
    loop {
        let items = asks(d, sid).await?;
        let s = session(d, sid).await?;
        for item in &items {
            let kind = item["gate"]["kind"]
                .as_str()
                .unwrap_or("not a gate")
                .to_owned();
            if !shown.contains(&kind) {
                shown.push(kind);
            }
        }
        if done(&s, &items) {
            return Ok((s, shown));
        }
        if s.status == SessionStatus::Failed || start.elapsed() > WAIT {
            return Err(format!("never reached {what}: {:?} {:?}", s.status, activity(&s)).into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The session's turn of shipped step `step`.
fn turn<'a>(s: &'a Session, step: &str) -> TestResult<&'a flow_contracts::SessionTurn> {
    let found = s
        .turns
        .iter()
        .find(|t| t.step_id.as_ref().is_some_and(|id| id.to_string() == step));
    Ok(found.ok_or_else(|| format!("no turn of {step}"))?)
}

/// The session's events, read from its workspace's store.
async fn events(d: &RunningDaemon, ws: &Path, sid: &str) -> TestResult<Vec<StoredEvent>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("the workspace's store is not open".into());
    };
    let filter = EventFilter {
        session_id: Some(SessionId::new(sid)),
        run_id: None,
    };
    Ok(store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?)
}

fn session_event(e: &StoredEvent) -> Option<&SessionEvent> {
    if let EventPayload::Session(event) = &e.payload {
        Some(event)
    } else {
        None
    }
}

/// Every gate the session's event log says was opened: its kind, and its turn if it has one.
fn gates_opened(events: &[StoredEvent]) -> TestResult<Vec<(Value, Option<TurnId>)>> {
    let kinds = (events.iter().filter_map(session_event)).filter_map(|e| {
        if let SessionEvent::GateOpened { kind, turn_id, .. } = e {
            Some(serde_json::to_value(kind).map(|k| (k, turn_id.clone())))
        } else {
            None
        }
    });
    Ok(kinds.collect::<Result<_, _>>()?)
}

/// The runs of the step of turn `turn`, in the order they started.
fn step_runs(events: &[StoredEvent], turn: &TurnId) -> Vec<String> {
    let runs = (events.iter().filter_map(session_event)).filter_map(|e| {
        if let SessionEvent::StepRunStarted { turn_id, run_id } = e {
            (turn_id == turn).then(|| run_id.to_string())
        } else {
            None
        }
    });
    runs.collect()
}

/// The nodes the runs `runs` invoked, in order.
async fn invoked(d: &RunningDaemon, runs: &[String]) -> TestResult<Vec<String>> {
    let mut nodes = Vec::new();
    for run in runs {
        let invocations = get(d, &format!("/api/runs/{run}/invocations")).await?;
        let list = invocations.as_array().into_iter().flatten();
        nodes.extend(list.filter_map(|i| i["node_id"].as_str().map(str::to_owned)));
    }
    Ok(nodes)
}

fn stale(status: StatusCode, body: &Value) -> bool {
    status == StatusCode::CONFLICT && body.to_string().contains("stale_version")
}

/// Selects the cards `ids` at the session's open selection gate, reading the gate again when the
/// answer is a 409 `stale_version` (five tries at most).
async fn select_cards(d: &RunningDaemon, sid: &str, ids: &[String]) -> TestResult {
    for _ in 0..5 {
        let items = asks(d, sid).await?;
        let gate = &items
            .iter()
            .find(|i| is_selection(i))
            .ok_or("no selection gate")?["gate"];
        let id = gate["gate_id"].as_str().ok_or("no gate id")?;
        let uri = format!("/api/sessions/{sid}/gates/{id}/select-cards");
        let req = json!({"expected_version": gate["version"], "card_ids": ids});
        let (status, body) = send(d, Method::POST, &uri, req).await?;
        if !stale(status, &body) {
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            return Ok(());
        }
    }
    Err("the selection gate stayed stale".into())
}

/// Adds a card the person writes to the Backlog, trying again on a 409 `stale_version` (five
/// tries at most). Returns its id.
async fn add_card(d: &RunningDaemon, sid: &str, code: &str, deps: &[&str]) -> TestResult<String> {
    let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
        "column": "Backlog", "tags": [], "depends_on_codes": deps});
    for _ in 0..5 {
        let uri = format!("/api/sessions/{sid}/cards");
        let (status, body) = send(d, Method::POST, &uri, card.clone()).await?;
        if stale(status, &body) {
            continue;
        }
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let cards = body["cards"].as_array().into_iter().flatten();
        let added = cards
            .filter(|c| c["code"] == code)
            .find_map(|c| c["id"].as_str());
        return Ok(added.ok_or("the card is not on the board")?.to_owned());
    }
    Err("adding the card stayed stale".into())
}

/// The waves of the session's plan, as card codes.
async fn waves(d: &RunningDaemon, sid: &str) -> TestResult<(Value, Vec<Vec<String>>)> {
    let plan = get(d, &format!("/api/sessions/{sid}/plan")).await?;
    let waves = plan["waves"].as_array().into_iter().flatten().map(|w| {
        let codes = w["card_codes"].as_array().into_iter().flatten();
        codes
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect()
    });
    let waves = waves.collect();
    Ok((plan, waves))
}

/// Parts b and c on one session of the shipped flow from a brief, to the selection gate and into
/// the first round, with nobody asked anything before the selection.
///
/// Owners, as the product defines them at each moment: when the plan's cards are written, a card
/// gets the tag of the first owner route its tags reach (`route_cards`, `draft_owner`): the PM's
/// `backend` tag reaches no tagged route, so the card falls to the default route (no tag), which
/// `GET .../routes` resolves to the backend developer, and `frontend` to the frontend developer.
/// When the per-card step starts on the selection, the round team names who works on which card.
///
/// Spec is one run of the PM, with no check, nothing locked and nobody consulted. K-1, the first
/// card, carries the docs line that creates README.md's "How to run"; approved, it lands on main.
#[tokio::test]
async fn the_team_specs_plans_to_the_named_size_and_starts_the_round_the_person_selects()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project, ws) = boot(&root).await?;
    let outcome = spec_plan_and_select(&d, &project, &ws).await;
    d.shutdown().await;
    outcome
}

async fn spec_plan_and_select(d: &RunningDaemon, project: &Value, ws: &Path) -> TestResult {
    let sid = launch(d, project, json!({})).await?;
    let (s, shown) = wait_for(d, &sid, "the selection gate", |s, items| {
        planning_waits(s, items)
    })
    .await?;
    let log = events(d, ws, &sid).await?;
    // Nobody was asked anything before the selection: the revision went on without a person.
    assert_eq!(shown, ["select_items"], "{:?}", activity(&s));

    // Spec: the PM alone wrote it in one run; nothing checked it and nothing is locked.
    let spec = turn(&s, "turn_1_spec")?;
    assert_eq!(spec.status, TurnStatus::Done);
    let wrote = invoked(d, &step_runs(&log, &spec.id)).await?;
    assert_eq!(wrote, ["agent-pm-spec"]);
    assert!(spec.spec_checks.as_ref().is_none_or(Vec::is_empty));
    assert!(s.protected_documents.iter().flatten().next().is_none());
    let branch = git(
        ws,
        &[
            "branch",
            "--list",
            "--format=%(refname:short)",
            "prometheon/session-*",
        ],
    )?;
    let product_spec = git(ws, &["show", &format!("{branch}:docs/product-spec.md")])?;
    assert!(product_spec.starts_with("Size: Small\n"), "{product_spec}");
    // The session's size is the one the PM's `Size:` line named; the person chose none.
    assert_eq!(
        (s.appetite, s.resolved_appetite),
        (Some(AppetiteChoice::Auto), Some(AppetiteChoice::Small))
    );

    // Planning: the first plan is refused for the size, the repaired one passes and waits.
    let planning = turn(&s, "turn_2_plan")?;
    let asked_turns = [spec.id.clone(), planning.id.clone()];
    let repairs = (planning.activity.iter()).filter(|a| {
        a.text.starts_with("Asked for a repair") && a.text.contains("too big for the appetite")
    });
    assert_eq!(repairs.count(), 1, "{:?}", activity(&s));
    let cards: Vec<(&str, bool)> = (s.cards.iter())
        .map(|c| (c.code.as_str(), c.later == Some(true)))
        .collect();
    assert_eq!(cards, [("K-1", false), ("K-2", false), ("K-3", true)]);
    // The estimate is stored and its event logged.
    let estimated: Vec<_> = (log.iter().filter_map(session_event))
        .filter_map(|e| {
            if let SessionEvent::PlanEstimated { estimate } = e {
                Some(estimate)
            } else {
                None
            }
        })
        .collect();
    assert!(s.first_estimate.is_some() && s.first_estimate.as_ref() == estimated.first().copied());
    // Two waves in dependency order; the card put off is in neither.
    let (plan, in_waves) = waves(d, &sid).await?;
    assert_eq!(in_waves, [vec!["K-1".to_owned()], vec!["K-2".to_owned()]]);
    assert_eq!(
        (&plan["later_codes"], &plan["preselected_codes"]),
        (&json!(["K-3"]), &json!(["K-1"]))
    );

    // Owners at the gate: the card's tag, and the route that tag resolves to.
    let routes = get(d, &format!("/api/sessions/{sid}/routes")).await?;
    let route_of = |tag: Option<&str>| {
        (routes["routes"].as_array().into_iter().flatten())
            .find(|r| r["tag"].as_str() == tag)
            .and_then(|r| r["node_id"].as_str())
            .unwrap_or("no route")
    };
    let owners: Vec<(&str, &[String], Option<&str>, &str)> = (s.cards.iter())
        .filter(|c| c.later != Some(true))
        .map(|c| {
            (
                c.code.as_str(),
                c.tags.as_slice(),
                c.owner_tag.as_deref(),
                route_of(c.owner_tag.as_deref()),
            )
        })
        .collect();
    let (backend, frontend) = (["backend".to_owned()], ["frontend".to_owned()]);
    assert_eq!(
        owners,
        [
            ("K-1", &backend[..], None, "agent-backend-dev"),
            ("K-2", &frontend[..], Some("frontend"), "agent-frontend-dev"),
        ]
    );

    // The person selects only the backend developer's card; the round team leaves out the
    // frontend developer, and the step runs only the backend developer and its checker.
    let k1 = (s
        .cards
        .iter()
        .find(|c| c.code == "K-1")
        .map(|c| c.id.to_string()))
    .ok_or("no K-1")?;
    select_cards(d, &sid, std::slice::from_ref(&k1)).await?;
    let (s, _) = wait_for(d, &sid, "the round team", |s, _| {
        s.round_team.as_ref().is_some_and(|t| !t.members.is_empty())
    })
    .await?;
    let team = s.round_team.ok_or("no round team")?;
    let members: Vec<(String, RoundTeamRole, Vec<String>)> = (team.members.iter())
        .map(|m| {
            (
                m.node_id.to_string(),
                m.role,
                m.card_ids.iter().map(ToString::to_string).collect(),
            )
        })
        .collect();
    assert_eq!(
        members,
        [
            (
                "agent-backend-dev".to_owned(),
                RoundTeamRole::Owner,
                vec![k1.clone()]
            ),
            ("agent-qa".to_owned(), RoundTeamRole::Verifier, vec![k1]),
        ]
    );
    assert_eq!(team.off_round_node_ids, [NodeId::new("agent-frontend-dev")]);
    // K-1 is built and checked, then waits for the person at its own gate in Implementation.
    let (s, _) = wait_for(d, &sid, "K-1's card gate", |s, _| {
        turn(s, "turn_3_impl").is_ok_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    let log = events(d, ws, &sid).await?;
    let implementation = turn(&s, "turn_3_impl")?;
    let worked: Vec<&str> = (implementation.outputs.iter())
        .filter_map(|o| o.card_code.as_deref())
        .collect();
    assert_eq!(worked, ["K-1"]);
    let runs = step_runs(&log, &implementation.id);
    let built = invoked(d, &runs).await?;
    assert_eq!(
        (runs.len(), built),
        (
            1,
            vec!["agent-backend-dev".to_owned(), "agent-qa".to_owned()]
        )
    );
    // The selection is the only gate Spec and Planning opened, and the first of the session.
    let gates = gates_opened(&log)?;
    let before: Vec<&Value> = (gates.iter())
        .filter(|(_, t)| t.as_ref().is_some_and(|t| asked_turns.contains(t)))
        .map(|(k, _)| k)
        .collect();
    assert_eq!(before, [&json!("select_items")], "{gates:?}");
    assert_eq!(gates.first().map(|(k, _)| k), Some(&json!("select_items")));

    // Nobody was consulted: no agent of this run asked another anything.
    let talks = get(d, &format!("/api/conversations?session_id={sid}")).await?;
    assert_eq!(talks["conversations"], json!([]));

    // Docs come with the cards: K-1, the first card, creates README.md's "How to run", and the
    // card the person approves lands on the project's branch with it.
    let criteria = (s.cards.iter())
        .find(|c| c.code == "K-1")
        .and_then(|c| c.acceptance_criteria.clone())
        .unwrap_or_default();
    assert!(
        criteria.contains("Docs: creates README.md with \"How to run\""),
        "{criteria}"
    );
    let items = asks(d, &sid).await?;
    let gate = (items.iter())
        .map(|i| &i["gate"])
        .find(|g| g["kind"] == "approve_card")
        .ok_or("no card gate")?;
    let gate_id = gate["gate_id"].as_str().ok_or("no gate id")?;
    let approve = json!({"expected_version": gate["version"], "decision": {"decision": "approve"}});
    let uri = format!("/api/sessions/{sid}/gates/{gate_id}/decide");
    let (status, body) = send(d, Method::POST, &uri, approve).await?;
    assert!(status.is_success(), "{body}");
    wait_for(d, &sid, "K-1 on main with its docs", |_, _| {
        git(ws, &["show", "main:README.md"]).is_ok_and(|r| r.contains("## How to run"))
    })
    .await?;
    Ok(())
}

/// A checked Spec step, on the team's earlier shape (`tests/fixtures/flows/standard-team-v8.json`)
/// up to the selection gate: the PM and then the architect write, the checker rejects, they
/// revise without asking the person, and the passing check locks both documents. Talk lines
/// across both peers of the step and to a cross-step answer-only peer: the architect's question
/// to the PM (`talk-sf-architect-pm`, both in Spec) and to the backend developer
/// (`talk-sf-architect-backend`, answered outside the Spec graph) are both answered and recorded,
/// while the Spec run's node list holds no backend developer node.
#[tokio::test]
async fn a_checked_spec_revises_on_its_own_locks_its_documents_and_asks_across_steps() -> TestResult
{
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project, ws) = boot(&root).await?;
    let outcome = checked_spec(&d, &project, &ws).await;
    d.shutdown().await;
    outcome
}

async fn checked_spec(d: &RunningDaemon, project: &Value, ws: &Path) -> TestResult {
    post_team_v8(d).await?;
    let sid = launch(d, project, json!({"flow_id": TEAM_V8})).await?;
    let (s, shown) = wait_for(d, &sid, "the selection gate", |s, items| {
        planning_waits(s, items)
    })
    .await?;
    // Nobody was asked anything before the selection: the revision went on without a person.
    assert_eq!(shown, ["select_items"], "{:?}", activity(&s));
    let log = events(d, ws, &sid).await?;
    // The PM and then the architect wrote, the checker rejected, they revised (the PM
    // first again), it approved. In each of the two runs the PM and the backend developer are
    // invoked while the architect works: to answer the architect's questions.
    let spec = turn(&s, "turn_1_spec")?;
    assert_eq!(spec.status, TurnStatus::Done);
    let run = [
        "agent-pm-spec",
        "agent-architect",
        "agent-pm-spec",
        "agent-backend-dev",
    ];
    let wrote = invoked(d, &step_runs(&log, &spec.id)).await?;
    assert_eq!(wrote, [run, run].concat());
    let checks = spec.spec_checks.clone().unwrap_or_default();
    let verdicts: Vec<(bool, String)> = (checks.iter())
        .map(|c| (c.passed, c.checker_node_id.to_string()))
        .collect();
    let checker = "agent-qa-spec".to_owned();
    assert_eq!(verdicts, [(false, checker.clone()), (true, checker)]);
    let findings = checks
        .first()
        .map(|c| &c.findings)
        .ok_or("no first check")?;
    assert!(
        findings.iter().any(|f| f.message.contains(FINDING)),
        "{findings:?}"
    );
    let branch = git(
        ws,
        &[
            "branch",
            "--list",
            "--format=%(refname:short)",
            "prometheon/session-*",
        ],
    )?;
    let product_spec = git(ws, &["show", &format!("{branch}:docs/product-spec.md")])?;
    let architecture = git(ws, &["show", &format!("{branch}:docs/architecture.md")])?;
    assert!(product_spec.starts_with("Size: Small\n"), "{product_spec}");
    assert!(product_spec.contains(MARKER) && architecture.contains(MARKER));
    // Both documents are locked by the passing check, and each check is in the event log.
    let locked: Vec<(String, String)> = (s.protected_documents.iter().flatten())
        .map(|p| (p.path.clone(), p.step_id.to_string()))
        .collect();
    let in_spec = |path: &str| (path.to_owned(), "turn_1_spec".to_owned());
    assert_eq!(
        locked,
        [
            in_spec("docs/product-spec.md"),
            in_spec("docs/architecture.md")
        ]
    );
    let checked: Vec<(bool, usize)> = (log.iter().filter_map(session_event))
        .filter_map(|e| {
            if let SessionEvent::SpecChecked {
                attempt, locked, ..
            } = e
            {
                Some((attempt.passed, locked.as_ref().map_or(0, Vec::len)))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(checked, [(false, 0), (true, 2)]);

    // Both the in-step question and the cross-step answer-only question are answered and
    // recorded (once per architect run: it wrote, then revised), without scheduling the backend
    // developer as a node of the Spec run.
    let talks = get(d, &format!("/api/conversations?session_id={sid}")).await?;
    let mut lines: Vec<[&str; 4]> = (talks["conversations"].as_array().into_iter().flatten())
        .map(|c| {
            ["talk_line_id", "step_id", "from_node", "to_node"].map(|k| c[k].as_str().unwrap_or(""))
        })
        .collect();
    lines.sort_unstable();
    let in_spec = [
        "talk-sf-architect-pm",
        "turn_1_spec",
        "agent-architect",
        "agent-pm-spec",
    ];
    let cross_dev = [
        "talk-sf-architect-backend",
        "turn_1_spec",
        "agent-architect",
        "agent-backend-dev",
    ];
    assert_eq!(lines, [cross_dev, cross_dev, in_spec, in_spec]);
    let said: Vec<(&str, &str)> = (talks["messages"].as_array().into_iter().flatten())
        .map(|m| {
            (
                m["kind"].as_str().unwrap_or(""),
                m["content"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            ("question", QUESTION),
            ("answer", ANSWER),
            ("question", QUESTION),
            ("answer", ANSWER),
            ("question", QUESTION),
            ("answer", ANSWER),
            ("question", QUESTION),
            ("answer", ANSWER),
        ]
    );
    let run = talks["conversations"][0]["run_id"]
        .as_str()
        .ok_or("no run id")?;
    let details = get(d, &format!("/api/runs/{run}")).await?;
    let spec_nodes: Vec<&str> = (details["nodes"].as_array().into_iter().flatten())
        .filter_map(|n| n["node_id"].as_str())
        .collect();
    assert!(
        !spec_nodes.contains(&"agent-backend-dev"),
        "answer-only peer must not be in Spec run nodes: {spec_nodes:?}"
    );
    let architect = (details["nodes"].as_array().into_iter().flatten())
        .find(|n| n["node_id"] == "agent-architect")
        .and_then(|n| n["outputs"]["result"]["Json"]["result"].as_str())
        .ok_or("no answer from the architect")?;
    let reported: Vec<&str> = architect.lines().skip(1).collect();
    assert_eq!(
        reported,
        [
            format!("Answered by agent-pm-spec: {ANSWER}"),
            format!("Answered by agent-backend-dev: {ANSWER}"),
        ]
    );
    Ok(())
}

/// Part d, a finished spec: the session skips Spec (no writer, no check, nothing locked), takes
/// its size from the spec's `Size:` line, and the PM plans from it, up to the selection gate.
#[tokio::test]
async fn a_finished_spec_skips_the_spec_step_and_planning_starts_from_it() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project, ws) = boot(&root).await?;
    let outcome = plan_from_a_finished_spec(&d, &project, &ws).await;
    d.shutdown().await;
    outcome
}

async fn plan_from_a_finished_spec(d: &RunningDaemon, project: &Value, ws: &Path) -> TestResult {
    let line = "People save a note and see it again at the top of their list.";
    let spec = format!("Size: Small\n# Product specification\n\n{line}\n");
    let sid = launch(d, project, json!({"input_is_spec": true, "brief": spec})).await?;
    let (s, _) = wait_for(d, &sid, "the selection gate", |s, items| {
        planning_waits(s, items)
    })
    .await?;
    let skipped = turn(&s, "turn_1_spec")?;
    assert_eq!(
        (skipped.status, skipped.spec_checks.as_ref()),
        (TurnStatus::Skipped, None)
    );
    assert!(s.protected_documents.iter().flatten().next().is_none());
    assert_eq!(s.resolved_appetite, Some(AppetiteChoice::Small));
    let talks = get(d, &format!("/api/conversations?session_id={sid}")).await?;
    assert_eq!(talks["conversations"], json!([]));
    let log = events(d, ws, &sid).await?;
    let checked = log.iter().any(|e| {
        matches!(
            e.payload,
            EventPayload::Session(SessionEvent::SpecChecked { .. })
        )
    });
    assert!(!checked);
    // Only the planner ran, and it planned from the spec (the fake quotes its brief's prose).
    let mut runs: Vec<String> = (log.iter())
        .filter_map(|e| e.run_id.as_ref().map(ToString::to_string))
        .collect();
    runs.dedup();
    let mut ran = invoked(d, &runs).await?;
    ran.dedup();
    assert_eq!(ran, ["agent-pm"]);
    let first = s.cards.first().ok_or("no card")?;
    assert_eq!(
        first.brief,
        format!("Save a note, end to end. From the brief: {line}")
    );
    let codes: Vec<&str> = s.cards.iter().map(|c| c.code.as_str()).collect();
    assert_eq!(codes, ["K-1", "K-2", "K-3"]);
    Ok(())
}

/// Part d, cards the person writes: Spec runs, Planning is skipped, no selection gate opens and
/// Implementation starts wave one with the person's cards (the rule the engine test
/// `user_written_cards_skip_the_cards_step_and_start_wave_one` pins). The cards are added right
/// after the launch, while Spec is still being written (the step that takes the cards holds
/// until there are some).
#[tokio::test]
async fn cards_the_person_writes_skip_planning_and_start_wave_one_with_no_gate() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project, ws) = boot(&root).await?;
    let outcome = build_the_persons_cards(&d, &project, &ws).await;
    d.shutdown().await;
    outcome
}

async fn build_the_persons_cards(d: &RunningDaemon, project: &Value, ws: &Path) -> TestResult {
    let sid = launch(d, project, json!({"cards_by": "user"})).await?;
    let a = add_card(d, &sid, "A", &[]).await?;
    let b = add_card(d, &sid, "B", &["A"]).await?;
    let (s, shown) = wait_for(d, &sid, "wave one to wait at its card gate", |s, _| {
        turn(s, "turn_3_impl").is_ok_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    assert_eq!(turn(&s, "turn_1_spec")?.status, TurnStatus::Done);
    assert_eq!(turn(&s, "turn_2_plan")?.status, TurnStatus::Skipped);
    let codes: Vec<&str> = s.cards.iter().map(|c| c.code.as_str()).collect();
    assert_eq!(codes, ["A", "B"], "no agent wrote a card");
    // No selection gate: none was shown while waiting, and none is in the event log.
    let log = events(d, ws, &sid).await?;
    assert!(!shown.iter().any(|k| k == "select_items"), "{shown:?}");
    let opened = gates_opened(&log)?;
    assert!(
        !opened.iter().any(|(k, _)| k == "select_items"),
        "{opened:?}"
    );
    // Wave one is A, then B; the round works on the person's cards, both selected at once.
    let (_, in_waves) = waves(d, &sid).await?;
    assert_eq!(in_waves, [vec!["A".to_owned()], vec!["B".to_owned()]]);
    let team = s.round_team.as_ref().ok_or("no round team")?;
    let owner = (team.members.iter().find(|m| m.role == RoundTeamRole::Owner)).ok_or("no owner")?;
    let cards: Vec<String> = owner.card_ids.iter().map(ToString::to_string).collect();
    let both = vec![a.clone(), b.clone()];
    assert_eq!(
        (owner.node_id.to_string(), cards),
        ("agent-backend-dev".to_owned(), both)
    );
    // Wave one starts: the Implementation run works on A alone, by its owner and its checker.
    let implementation = turn(&s, "turn_3_impl")?;
    let worked: Vec<&str> = (implementation.outputs.iter())
        .filter_map(|o| o.card_code.as_deref())
        .collect();
    assert_eq!(worked, ["A"]);
    let runs = step_runs(&log, &implementation.id);
    let ran = invoked(d, &runs).await?;
    assert_eq!(
        (runs.len(), ran),
        (
            1,
            vec!["agent-backend-dev".to_owned(), "agent-qa".to_owned()]
        )
    );
    Ok(())
}
