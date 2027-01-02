#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A card's column follows its work (WORK-02): the shipped Standard product team over the fake
//! CLI (`tests/fixtures/fake-standard-team.mjs`, never a real one) in a temp Git repository.
//! Each card the person writes moves In progress when its unit starts, To test when its checker
//! starts, back In progress in round 2 when the checker sent it back, and a card no agent takes
//! goes to Blocked with the driver's sentence. A card's loop ends as what it was (QA-02): one QA
//! approves goes to Human review as passed, one QA never approves goes there as not passed and
//! is never merged (also after a restart), and one whose checker is off runs once unchecked.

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
    BoardColumn, CardExecutionState, CardMoveReason, CliProviderDetector, EventFilter,
    EventPayload, EventStore, FlowConfigFile, FlowEngineBackend as _, HarnessDetection, HarnessId,
    LoginState, Session, SessionCard, SessionEvent, SessionStatus, TurnStatus, WorkspacePaths,
    card_branch_name, session_branch_name,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, db::WorkspaceDb};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
/// The fake's texts (see its header).
const REJECT_ONCE: &str = "QA sends this card back once.";
const CANNOT_BUILD: &str = "The developer cannot build this card.";
const REJECT_ALWAYS: &str = "QA rejects this card every round.";
const ALREADY_DONE: &str = "An earlier card already did this work.";
const NO_VERDICT: &str = "QA answers this card with no verdict.";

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
    let out = git_out(dir, args)?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(())
}

fn git_out(dir: &Path, args: &[&str]) -> TestResult<std::process::Output> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    Ok(out)
}

/// A temp folder with the fake CLIs and a Git workspace; the daemon starts on its data folder,
/// so a second start finds what the first one left.
struct Bench {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    ws: PathBuf,
}

fn bench() -> TestResult<Bench> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    for binary in ["claude", "codex"] {
        let script = format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display());
        std::fs::write(bin.join(binary), script)?;
        std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
    }
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Notes\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-q", "-m", "init"])?;
    Ok(Bench {
        _tmp: tmp,
        root,
        ws,
    })
}

async fn start(b: &Bench) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: b.root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeTeam(b.root.join("bin")));
    Ok(flow_daemon::start_daemon_with_detector(support::accepted(config), detector).await?)
}

/// A copy of the shipped team (its implementation step holds each card at a review gate),
/// changed by `change`.
fn gated_team(change: impl FnOnce(&mut Value)) -> TestResult<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../definitions/flows/tpl_software_factory.json");
    let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    flow["flow_id"] = json!("flw_team_copy");
    flow["is_template"] = json!(false);
    change(&mut flow);
    Ok(flow)
}

/// The team's earlier shape with a separate Review step
/// (`tests/fixtures/flows/standard-team-v8.json`), copied with no card gate: its Review step is
/// one whole review by the person at a `HumanReview` node.
fn whole_review_team() -> TestResult<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/flows/standard-team-v8.json");
    let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    flow["flow_id"] = json!("flw_team_copy");
    if let Some(review) = flow["turns"][3].as_object_mut() {
        review.remove("step_mode");
        review.remove("gate");
    }
    for a in (flow["agents"].as_array_mut().into_iter().flatten())
        .filter(|a| a["node_id"] == "agent-review-gate")
    {
        a["gate_role"] = json!("HumanReview");
    }
    Ok(flow)
}

/// Launches a session of `flow` (the shipped team when `None`, else the copy, posted first)
/// with `extra` in its request, then the person writes `cards` (code, acceptance criteria).
/// Returns the session's id and the cards as created.
async fn launch(
    d: &RunningDaemon,
    ws: &Path,
    flow: Option<Value>,
    extra: Value,
    cards: &[(&str, &str)],
) -> TestResult<(String, Vec<SessionCard>)> {
    let mut flow_id = json!("tpl_software_factory");
    if let Some(flow) = flow {
        let config: FlowConfigFile = serde_json::from_value(flow)?;
        let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
        let (status, body) =
            send(d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
        assert!(status.is_success(), "{body}");
        flow_id = json!(config.flow_id);
    }
    let req = json!({"name": "Notes", "description": "", "root_path": ws});
    let (_, project) = send(d, Method::POST, "/api/projects", req).await?;
    let mut req = json!({"project_id": project["id"], "flow_id": flow_id, "title": "Notes",
        "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user"});
    for (k, v) in extra.as_object().into_iter().flatten() {
        req[k] = v.clone();
    }
    let (status, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
    let mut created = Vec::new();
    for (code, criteria) in cards {
        let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
            "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"], "depends_on_codes": []});
        let (status, body) =
            send(d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let s: Session = serde_json::from_value(body)?;
        created.extend(s.cards.into_iter().filter(|c| c.code == *code));
    }
    Ok((sid, created))
}

/// The session once `done` holds (bounded).
async fn wait_for(
    d: &RunningDaemon,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let start = Instant::now();
    loop {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let s: Session = serde_json::from_value(body)?;
        if done(&s) {
            return Ok(s);
        }
        assert!(start.elapsed() < WAIT, "never reached: {:?}", s.cards);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The session once its driver did all it could and waits (bounded).
async fn settled(d: &RunningDaemon, ws: &Path, sid: &str) -> TestResult<Session> {
    let s = wait_for(d, sid, |_| true).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("the workspace's store is not open".into());
    };
    let runs = Arc::clone(&d.state().run_manager);
    (d.state().session_drivers)
        .ensure(store, runs, s.id.clone())
        .await;
    wait_for(d, sid, |_| !d.state().session_drivers.driving(&s.id)).await
}

type Move = (
    BoardColumn,
    BoardColumn,
    Option<CardMoveReason>,
    Option<String>,
);

/// Each card's moves in the session's log, in order.
async fn moves_of(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
) -> TestResult<Vec<(String, Vec<Move>)>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("the workspace's store is not open".into());
    };
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let log = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    let of = |card: &SessionCard| {
        (log.iter())
            .filter_map(|e| match &e.payload {
                EventPayload::Session(SessionEvent::CardMoved {
                    card_id,
                    from,
                    to,
                    reason,
                    comment,
                    ..
                }) if card_id == &card.id => Some((*from, *to, *reason, comment.clone())),
                EventPayload::Session(_) | EventPayload::Run(_) => None,
            })
            .collect()
    };
    Ok(s.cards.iter().map(|c| (c.code.clone(), of(c))).collect())
}

fn card<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
    Ok(s.cards
        .iter()
        .find(|c| c.code == code)
        .ok_or(format!("no card {code}"))?)
}

/// Whether the session branch holds the work of the card `code`: no file of its branch is
/// missing there (a card's merge may be squashed, so its head need not be an ancestor).
fn merged(ws: &Path, s: &Session, code: &str) -> TestResult<bool> {
    let branch = card_branch_name(&s.id, code).ok_or("no card branch")?;
    let session = session_branch_name(&s.id);
    let args = [
        "diff",
        "--no-renames",
        "--name-only",
        "--diff-filter=D",
        &branch,
        &session,
    ];
    let out = git_out(ws, &args)?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(out.stdout.is_empty())
}

/// Two cards the person writes (B rejected once by QA) and a frontend card whose owner is off
/// for the session: per card, the moves in order, the stored column after them, its round.
#[tokio::test]
async fn a_cards_column_follows_its_unit_its_rounds_and_its_failure() -> TestResult {
    let b = bench()?;
    let d = start(&b).await?;
    let outcome = run_cards(&d, &b.ws).await;
    d.shutdown().await;
    outcome
}

async fn run_cards(d: &RunningDaemon, ws: &Path) -> TestResult {
    let written = [("A", "It works."), ("B", REJECT_ONCE), ("C", CANNOT_BUILD)];
    let (sid, _) = launch(d, ws, None, json!({}), &written).await?;
    let cards = format!("/api/sessions/{sid}/cards");
    let column =
        |s: &Session, code: &str| s.cards.iter().find(|c| c.code == code).map(|c| c.column);
    // While B runs In progress, the run holds it: a person's edit is refused with its sentence.
    let (start, mut refused) = (Instant::now(), None);
    let s = loop {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let s: Session = serde_json::from_value(body)?;
        let b = s.cards.iter().find(|c| c.code == "B").ok_or("no B")?;
        if refused.is_none() && b.column == InProgress {
            let uri = format!("{cards}/{}", b.id);
            let (_, body) = send(d, Method::PATCH, &uri, json!({"title": "x"})).await?;
            refused = (body["detail"]
                == "The card is in In progress; return it to the Backlog to change it.")
                .then_some(());
        }
        // A and B passed their checks and wait for the later review in Human review.
        let ended = [("A", HumanReview), ("B", HumanReview), ("C", Blocked)];
        if refused.is_some() && ended.iter().all(|(code, at)| column(&s, code) == Some(*at)) {
            break s;
        }
        assert!(start.elapsed() < WAIT, "cards never settled: {:?}", s.cards);
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("the workspace's store is not open".into());
    };
    let all = moves_of(d, ws, &s).await?;
    use BoardColumn::{Backlog, Blocked, HumanReview, InProgress, ToTest};
    use CardMoveReason::{Checking, Failed, FindingsReturned, PassedChecks, Started};
    for (card, (_, moves)) in s.cards.iter().zip(&all) {
        let chain: Vec<_> = moves.iter().map(|m| (m.0, m.1, m.2)).collect();
        // The column after each move is the next move's `from`; after the last, the stored one.
        let tos: Vec<_> = chain.iter().map(|m| m.1).collect();
        let next_froms: Vec<_> = chain
            .iter()
            .skip(1)
            .map(|m| m.0)
            .chain([card.column])
            .collect();
        assert_eq!(tos, next_froms, "{}", card.code);
        let want = match card.code.as_str() {
            "A" => vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, HumanReview, Some(PassedChecks)),
            ],
            "B" => vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, InProgress, Some(FindingsReturned)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, HumanReview, Some(PassedChecks)),
            ],
            _ => vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, Blocked, Some(Failed)),
            ],
        };
        assert_eq!(chain, want, "{}", card.code);
        // The column read after the moves is the last move's; the round is the card's last.
        assert_eq!(Some(card.column), want.last().map(|m| m.1), "{}", card.code);
        let rounds = if card.code == "B" { (2, 3) } else { (1, 3) };
        if card.code == "C" {
            let why = moves.last().and_then(|m| m.3.clone()).unwrap_or_default();
            // The comment is one plain sentence (WORK-06); the failed attempt's error keeps the
            // failed node's own words.
            let cps = store.db().list_checkpoints(&s.id).await?;
            let failed = cps
                .iter()
                .find(|cp| cp.card_id.as_ref() == Some(&card.id) && cp.error.is_some());
            assert_eq!(why, "Its agent's run ended with an error.");
            let error = failed
                .and_then(|cp| cp.error.as_deref())
                .unwrap_or_default();
            assert!(
                error.contains("agent-backend-dev exited with status 1"),
                "{error}"
            );
        } else {
            assert_eq!(
                (card.iteration, card.max_iterations),
                rounds,
                "{}",
                card.code
            );
        }
    }
    Ok(())
}

/// D's work was already done by an earlier card: its developer changes and commits nothing and
/// QA approves the card as it stands (#32). D passes its checks like A, at once and with no
/// repair, instead of ending Blocked for the commit it had no reason to make; the turn and the
/// card's move say why it has no new commit. Once the person
/// approved both and the implementation step is done, its frontend developer, who had no card,
/// reads Skipped with no time of its own, not Done with the step's (#31).
#[tokio::test]
async fn a_card_an_earlier_card_already_did_passes_with_no_commit() -> TestResult {
    let b = bench()?;
    let d = start(&b).await?;
    let cards = [("A", "It works."), ("D", ALREADY_DONE)];
    let outcome = async {
        let (sid, _) = launch(&d, &b.ws, None, json!({}), &cards).await?;
        let ended = |s: &Session| {
            (s.cards.iter())
                .all(|c| matches!(c.column, BoardColumn::HumanReview | BoardColumn::Blocked))
        };
        let s = wait_for(&d, &sid, ended).await?;
        let all = moves_of(&d, &b.ws, &s).await?;
        for code in ["A", "D"] {
            let c = card(&s, code)?;
            let moves = all.iter().find(|(k, _)| k == code).map(|(_, m)| m.clone());
            assert_eq!(c.column, BoardColumn::HumanReview, "{code}: {moves:?}");
            let got = (c.iteration, c.passed_qa_first_try, c.qa_passed);
            assert_eq!(got, (1, true, Some(true)), "{code}");
        }
        let said: Vec<&str> = (s.turns.iter().flat_map(|t| &t.activity))
            .map(|a| a.text.as_str())
            .collect();
        assert!(
            !said.iter().any(|t| t.starts_with("Asked for a repair")),
            "{said:?}"
        );
        assert!(
            said.contains(&"No new commit on D: QA found the work already done"),
            "{said:?}"
        );
        let d_moves = all.iter().find(|(k, _)| k == "D").map(|(_, m)| m.clone());
        let left = d_moves
            .and_then(|m| m.last().cloned())
            .ok_or("D never moved")?;
        assert_eq!(
            left.3.as_deref(),
            Some("No new commit: QA found the work already done."),
            "{left:?}"
        );
        assert!(
            said.iter().all(|t| !t.contains("No new commit on A")),
            "{said:?}"
        );
        // The person approves every card's review until the implementation step is done.
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&b.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let implementation = |s: &Session| {
            (s.turns.iter())
                .find(|t| t.title.ends_with("Implementation"))
                .cloned()
        };
        let begun = Instant::now();
        let turn = loop {
            let (_, body) = send(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
            )
            .await?;
            let s: Session = serde_json::from_value(body)?;
            let turn = implementation(&s).ok_or("no Implementation step")?;
            if turn.status == TurnStatus::Done {
                break turn;
            }
            for (gate, _) in (store.db().list_gates(Some(&s.id)).await?)
                .into_iter()
                .filter(|(_, open)| *open)
            {
                let uri = format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id);
                let approve =
                    json!({"expected_version": gate.version, "decision": {"decision": "approve"}});
                send(&d, Method::POST, &uri, approve).await?;
            }
            let steps: Vec<_> = s.turns.iter().map(|t| (&t.title, t.status)).collect();
            assert!(begun.elapsed() < WAIT, "never done: {steps:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let of = |id: &str| {
            let found = (turn.agents.iter())
                .find(|a| a.agent_id.as_ref().is_some_and(|a| a.as_str() == id));
            found.map(|a| (a.status, a.duration_ms == 0))
        };
        assert_eq!(
            of("agt_starter_frontend"),
            Some((TurnStatus::Skipped, true)),
            "{:?}",
            turn.agents
        );
        assert_eq!(
            of("agt_starter_backend").map(|a| a.0),
            Some(TurnStatus::Done)
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// U's developer changes and commits nothing and QA answers with no verdict word, while the
/// loop's condition (here: any round) is met: the loop passes, but no checker approved in words,
/// so the missing commit is not waived. U is asked for a repair naming it and ends Blocked
/// with a reason, never passed and never silent.
#[tokio::test]
async fn a_card_with_no_commit_and_no_readable_verdict_is_not_waved_through() -> TestResult {
    let b = bench()?;
    let d = start(&b).await?;
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../definitions/flows/tpl_software_factory.json");
    let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    flow["flow_id"] = json!("flw_team_any_round");
    flow["is_template"] = json!(false);
    flow["loops"][0]["policy"]["exit_when"] = json!("iteration >= 1");
    let outcome = async {
        let (sid, _) = launch(&d, &b.ws, Some(flow), json!({}), &[("U", NO_VERDICT)]).await?;
        let ended = |s: &Session| (s.cards.iter()).all(|c| c.column == BoardColumn::Blocked);
        let s = wait_for(&d, &sid, ended).await?;
        let u = card(&s, "U")?;
        assert_ne!(u.qa_passed, Some(true), "{u:?}");
        let said: Vec<&str> = (s.turns.iter().flat_map(|t| &t.activity))
            .map(|a| a.text.as_str())
            .collect();
        assert!(
            said.iter()
                .any(|t| t.starts_with("Asked for a repair") && t.contains("no commit")),
            "{said:?}"
        );
        assert!(
            said.iter().all(|t| !t.starts_with("No new commit")),
            "{said:?}"
        );
        let all = moves_of(&d, &b.ws, &s).await?;
        let moves = all.iter().find(|(k, _)| k == "U").map(|(_, m)| m.clone());
        let last = moves
            .and_then(|m| m.last().cloned())
            .ok_or("U never moved")?;
        assert_eq!(last.1, BoardColumn::Blocked, "{last:?}");
        assert!(
            last.3.is_some_and(|why| !why.trim().is_empty()),
            "no reason"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// QA never approves R: after the loop's 3 rounds it goes to Human review as not passed, with
/// the round limit named, flagged and unmerged; A (approved in round 1) and B (in round 2) go
/// there as passed. A restart rebuilds R's rejection from its stored attempt: still not merged
/// and not Done.
#[tokio::test]
async fn a_card_qa_never_approves_is_not_passed_and_stays_so_after_a_restart() -> TestResult {
    let b = bench()?;
    let d = start(&b).await?;
    let cards = [("A", "It works."), ("B", REJECT_ONCE), ("R", REJECT_ALWAYS)];
    let in_review = |s: &Session| (s.cards.iter()).all(|c| c.column == BoardColumn::HumanReview);
    let outcome = async {
        let flow = gated_team(|_| {})?;
        let (sid, _) = launch(&d, &b.ws, Some(flow), json!({}), &cards).await?;
        let s = wait_for(&d, &sid, in_review).await?;
        use CardMoveReason::{ChecksNotPassed, PassedChecks};
        // (code, leaving move, rounds, passed first try, QA passed, flag)
        for (code, reason, rounds, first, qa, flag) in [
            ("A", PassedChecks, 1, true, Some(true), None),
            ("B", PassedChecks, 2, false, Some(true), None),
            ("R", ChecksNotPassed, 3, false, Some(false), Some(true)),
        ] {
            let c = card(&s, code)?;
            let got = (
                c.iteration,
                c.passed_qa_first_try,
                c.qa_passed,
                c.qa_not_passed_flag,
            );
            assert_eq!(got, (rounds, first, qa, flag), "{code}");
            let all = moves_of(&d, &b.ws, &s).await?;
            let last = (all.iter().find(|(k, _)| k == code)).and_then(|(_, m)| m.last().cloned());
            let (from, to, why, comment) = last.ok_or("no move")?;
            assert_eq!(
                (from, to, why),
                (BoardColumn::ToTest, BoardColumn::HumanReview, Some(reason))
            );
            assert_eq!(comment.is_some(), code == "R", "{code}");
            assert!(
                comment.is_none_or(|t| t.contains("round limit of 3")),
                "{code}"
            );
        }
        assert!(!merged(&b.ws, &s, "R")?);
        Ok::<_, Box<dyn std::error::Error>>(s)
    }
    .await;
    d.shutdown().await;
    let s = outcome?;
    // The stored attempt holds the rejection; the rebuilt driver keeps R out of Done.
    let d = start(&b).await?;
    let outcome = async {
        let again = settled(&d, &b.ws, s.id.as_str()).await?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&b.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let r = card(&s, "R")?.id.clone();
        let cps = store.db().list_checkpoints(&s.id).await?;
        let stored = (cps.iter())
            .filter(|cp| {
                cp.card_id.as_ref() == Some(&r) && cp.state == CardExecutionState::Succeeded
            })
            .map(|cp| cp.verdict_approved)
            .next_back();
        assert_eq!(stored, Some(Some(false)));
        assert_eq!(card(&again, "R")?.column, BoardColumn::HumanReview);
        assert!(!merged(&b.ws, &again, "R")?);
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// A copy of the team whose loop allows 2 rounds, with YOLO approving card reviews: a new card
/// shows 2, R runs 2 rounds and is held flagged, A (approved by QA) is approved.
#[tokio::test]
async fn yolo_approves_what_qa_approved_and_holds_what_it_did_not_in_the_loops_rounds() -> TestResult
{
    let b = bench()?;
    let d = start(&b).await?;
    let outcome = async {
        let flow = gated_team(|f| f["loops"][0]["policy"]["max_iterations"] = json!(2))?;
        let cards = [("A", "It works."), ("R", REJECT_ALWAYS)];
        let (sid, created) = launch(&d, &b.ws, Some(flow), json!({}), &cards).await?;
        assert!(created.iter().all(|c| c.max_iterations == 2), "{created:?}");
        let on = json!({"yolo": {"auto_resolve_gates": ["approve_card"]}});
        let (status, body) =
            send(&d, Method::PATCH, &format!("/api/sessions/{sid}/yolo"), on).await?;
        assert!(status.is_success(), "{body}");
        let decided = |s: &Session| {
            let a = card(s, "A").is_ok_and(|c| c.auto_approved == Some(true));
            a && card(s, "R").is_ok_and(|c| c.qa_not_passed_flag == Some(true))
        };
        let s = wait_for(&d, &sid, decided).await?;
        let r = card(&s, "R")?;
        let got = (r.iteration, r.max_iterations, r.qa_passed, r.auto_approved);
        assert_eq!(got, (2, 2, Some(false), None));
        let all = moves_of(&d, &b.ws, &s).await?;
        let last = (all.iter().find(|(k, _)| k == "R")).and_then(|(_, m)| m.last().cloned());
        let comment = last.and_then(|m| m.3).unwrap_or_default();
        assert!(comment.contains("round limit of 2"), "{comment}");
        assert_eq!(card(&s, "A")?.qa_passed, Some(true));
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// QA off for the session (a copy of the gated team without QA's talk lines, since an agent
/// with a talk line cannot be turned off): the card's writer runs once, it goes on unchecked
/// and unflagged, and YOLO does not approve it.
#[tokio::test]
async fn a_card_whose_checker_is_off_runs_once_unchecked_and_yolo_leaves_it() -> TestResult {
    let b = bench()?;
    let d = start(&b).await?;
    let outcome = async {
        let flow = gated_team(|f| {
            if let Some(lines) = f["talk_lines"].as_array_mut() {
                lines.retain(|l| l["from_node"] != "agent-qa");
            }
        })?;
        let off = json!({"disabled_node_ids": ["agent-qa"]});
        let (sid, _) = launch(&d, &b.ws, Some(flow), off, &[("A", "It works.")]).await?;
        let on = json!({"yolo": {"auto_resolve_gates": ["approve_card"]}});
        let (status, body) =
            send(&d, Method::PATCH, &format!("/api/sessions/{sid}/yolo"), on).await?;
        assert!(status.is_success(), "{body}");
        let in_review = |s: &Session| card(s, "A").is_ok_and(|c| c.column == HumanReview);
        wait_for(&d, &sid, in_review).await?;
        let s = settled(&d, &b.ws, &sid).await?;
        let a = card(&s, "A")?;
        let got = (
            a.iteration,
            a.max_iterations,
            a.qa_passed,
            a.qa_not_passed_flag,
            a.auto_approved,
        );
        assert_eq!(got, (1, 1, None, None, None));
        use BoardColumn::{Backlog, HumanReview, InProgress};
        use CardMoveReason::{PassedChecks, Started};
        let all = moves_of(&d, &b.ws, &s).await?;
        let chain: Vec<_> = (all.iter().find(|(k, _)| k == "A"))
            .map_or_default(|(_, m)| m.iter().map(|m| (m.0, m.1, m.2)).collect());
        let want = [
            (Backlog, InProgress, Some(Started)),
            (InProgress, HumanReview, Some(PassedChecks)),
        ];
        assert_eq!(chain, want);
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// A team with one whole review and no card gate ([`whole_review_team`]): QA never approves R,
/// so after the loop's 3 rounds it goes back to the Backlog as not passed while A waits for the
/// review in Human review and C (its developer cannot build it) holds the review back. After a restart C is returned and the
/// review approved: A ends Done and merged, R (its rejection rebuilt from the store) neither.
#[tokio::test]
async fn at_a_whole_review_a_card_qa_never_approves_is_never_merged_across_a_restart() -> TestResult
{
    let b = bench()?;
    let d = start(&b).await?;
    let cards = [
        ("A", "It works."),
        ("R", REJECT_ALWAYS),
        ("C", CANNOT_BUILD),
    ];
    let left = |s: &Session| {
        let at = |code, column| card(s, code).is_ok_and(|c| c.column == column);
        let r_done = card(s, "R").is_ok_and(|c| c.qa_passed == Some(false));
        at("A", BoardColumn::HumanReview) && at("C", BoardColumn::Blocked) && r_done
    };
    let outcome = async {
        let whole_review = whole_review_team()?;
        let (sid, _) = launch(&d, &b.ws, Some(whole_review), json!({}), &cards).await?;
        let s = wait_for(&d, &sid, left).await?;
        let all = moves_of(&d, &b.ws, &s).await?;
        let last =
            |code: &str| (all.iter().find(|(k, _)| k == code)).and_then(|(_, m)| m.last().cloned());
        let a = last("A").ok_or("no move of A")?;
        assert_eq!(
            (a.0, a.1, a.2),
            (
                BoardColumn::ToTest,
                BoardColumn::HumanReview,
                Some(CardMoveReason::PassedChecks)
            )
        );
        let (from, to, why, comment) = last("R").ok_or("no move of R")?;
        assert_eq!(
            (from, to, why),
            (
                BoardColumn::ToTest,
                BoardColumn::Backlog,
                Some(CardMoveReason::NextRound)
            )
        );
        assert!(comment.is_some_and(|t| t.contains("round limit of 3")));
        let r = card(&s, "R")?;
        assert_eq!((r.iteration, r.qa_not_passed_flag), (3, Some(true)));
        assert!(!merged(&b.ws, &s, "R")?);
        Ok::<_, Box<dyn std::error::Error>>(s)
    }
    .await;
    d.shutdown().await;
    let s = outcome?;
    let d = start(&b).await?;
    let outcome = async {
        let sid = s.id.as_str();
        wait_for(&d, sid, |_| true).await?;
        let c = card(&s, "C")?.id.clone();
        let uri = format!("/api/sessions/{sid}/cards/{c}/return");
        let (status, body) = send(&d, Method::POST, &uri, json!({})).await?;
        assert!(status.is_success(), "{body}");
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&b.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let start = Instant::now();
        let gate = loop {
            let gates = store.db().list_gates(Some(&s.id)).await?;
            if let Some(gate) = gates.into_iter().find_map(|(g, open)| open.then_some(g)) {
                break gate;
            }
            assert!(start.elapsed() < WAIT, "the review's gate never opened");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let uri = format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id);
        let approve =
            json!({"expected_version": gate.version, "decision": {"decision": "approve"}});
        let (status, body) = send(&d, Method::POST, &uri, approve).await?;
        assert!(status.is_success(), "{body}");
        wait_for(&d, sid, |s| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
        })
        .await?;
        let end = settled(&d, &b.ws, sid).await?;
        assert!(merged(&b.ws, &end, "A")?);
        assert_ne!(card(&end, "R")?.column, BoardColumn::Done);
        assert!(!merged(&b.ws, &end, "R")?);
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}

fn install_holds(b: &Bench) -> TestResult<(PathBuf, PathBuf, PathBuf)> {
    let (any, r2_dev, r2_qa) = (
        b.root.join("hold_any"),
        b.root.join("hold_r2_dev"),
        b.root.join("hold_r2_qa"),
    );
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    let script = format!(
        "#!/bin/sh\n\
         while [ -f '{}' ]; do sleep 0.02; done\n\
         if [ -f ../fake-qa-sent-back ]; then\n\
           if [ ! -f ../r2-dev-entered ]; then\n\
             : > ../r2-dev-entered\n\
             while [ -f '{}' ]; do sleep 0.02; done\n\
           else\n\
             while [ -f '{}' ]; do sleep 0.02; done\n\
           fi\n\
         fi\n\
         exec node '{}' \"$@\"\n",
        any.display(),
        r2_dev.display(),
        r2_qa.display(),
        fake.display(),
    );
    for binary in ["claude", "codex"] {
        let path = b.root.join("bin").join(binary);
        std::fs::write(&path, &script)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok((any, r2_dev, r2_qa))
}

/// A stop between a card unit's Failed checkpoint and its failed move leaves the card In
/// progress: a restart makes that move once with its reason and does not hold the session on it,
/// and a second restart adds nothing (WORK-11).
#[tokio::test]
async fn a_failed_checkpoint_whose_card_stayed_in_progress_moves_once_after_a_restart() -> TestResult
{
    let b = bench()?;
    let (hold_any, _, _) = install_holds(&b)?;
    let d = start(&b).await?;
    let outcome = async {
        let flow = gated_team(|_| {})?;
        let (sid, _) = launch(&d, &b.ws, Some(flow), json!({}), &[("A", "It works.")]).await?;
        wait_for(&d, &sid, |s| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::HumanReview)
        })
        .await?;
        settled(&d, &b.ws, &sid).await?;
        std::fs::write(&hold_any, "")?;
        let added = json!({
            "code": "C", "title": "Card C", "brief": "Written by the person.",
            "acceptance_criteria": CANNOT_BUILD, "column": "Backlog",
            "tags": ["backend"], "depends_on_codes": []
        });
        let (status, body) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards"),
            added,
        )
        .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let s = wait_for(&d, &sid, |s| {
            card(s, "C").is_ok_and(|c| c.column == BoardColumn::InProgress)
        })
        .await?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&b.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let c_id = card(&s, "C")?.id.clone();
        let start = Instant::now();
        while !(store.db().list_checkpoints(&s.id).await?)
            .iter()
            .any(|cp| cp.card_id.as_ref() == Some(&c_id))
        {
            assert!(start.elapsed() < WAIT, "no checkpoint for C");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, Box<dyn std::error::Error>>(s)
    }
    .await;
    d.shutdown().await;
    let _ = std::fs::remove_file(&hold_any);
    let s = outcome?;

    let db = WorkspaceDb::connect(&WorkspacePaths::of(&b.ws).store_db).await?;
    let c_id = card(&s, "C")?.id.clone();
    sqlx::query(
        "DELETE FROM session_checkpoints WHERE session_id = ?1 AND card_id = ?2 AND attempt > 1",
    )
    .bind(s.id.as_str())
    .bind(c_id.as_str())
    .execute(db.pool())
    .await?;
    let mut cp = (db.list_checkpoints(&s.id).await?.into_iter())
        .find(|cp| cp.card_id.as_ref() == Some(&c_id))
        .ok_or("no checkpoint for C")?;
    (cp.state, cp.run_id, cp.ended_by) = (CardExecutionState::Failed, None, None);
    cp.error = Some("agent-backend-dev exited with status 1".to_owned());
    db.save_checkpoint(&cp).await?;
    sqlx::query("DELETE FROM recovery_notices WHERE session_id = ?1")
        .bind(s.id.as_str())
        .execute(db.pool())
        .await?;
    let mut stored = db.get_session(&s.id, None).await?.ok_or("no session")?;
    let read = stored.updated_at_utc_ms;
    (
        stored.pause_reason,
        stored.paused_at_utc_ms,
        stored.finishing_runs_count,
    ) = (None, None, None);
    stored.status = SessionStatus::NeedsYou;
    assert_eq!(card(&stored, "C")?.column, BoardColumn::InProgress);
    db.update_session(&stored, read).await?;
    db.pool().close().await;

    let want_c = vec![
        (
            BoardColumn::Backlog,
            BoardColumn::InProgress,
            Some(CardMoveReason::Started),
            None,
        ),
        (
            BoardColumn::InProgress,
            BoardColumn::Blocked,
            Some(CardMoveReason::Failed),
            Some("Its agent's run ended with an error.".to_owned()),
        ),
    ];
    let d = start(&b).await?;
    let outcome: TestResult = async {
        let sid = s.id.as_str();
        d.state().workspaces.open(&b.ws).await?;
        let after = settled(&d, &b.ws, sid).await?;
        assert_eq!(card(&after, "C")?.column, BoardColumn::Blocked);
        let all = moves_of(&d, &b.ws, &after).await?;
        let c_moves = all
            .into_iter()
            .find(|(k, _)| k == "C")
            .map_or_default(|(_, m)| m);
        assert_eq!(c_moves, want_c);

        let on = json!({"yolo": {"auto_resolve_gates": ["approve_card"]}});
        let (status, body) =
            send(&d, Method::PATCH, &format!("/api/sessions/{sid}/yolo"), on).await?;
        assert!(status.is_success(), "{body}");
        wait_for(&d, sid, |s| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
        })
        .await?;
        let done = settled(&d, &b.ws, sid).await?;
        assert!(merged(&b.ws, &done, "A")?);
        assert!(
            done.turns.iter().all(|t| t.status != TurnStatus::Failed),
            "{:?}",
            done.turns
        );
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome?;

    let d = start(&b).await?;
    let outcome = async {
        d.state().workspaces.open(&b.ws).await?;
        let again = settled(&d, &b.ws, s.id.as_str()).await?;
        let all = moves_of(&d, &b.ws, &again).await?;
        let c_moves = all
            .into_iter()
            .find(|(k, _)| k == "C")
            .map_or_default(|(_, m)| m);
        assert_eq!(c_moves, want_c);
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// Rebuilding the driver while a card's run is in its second loop round repeats no move the log
/// already holds, and once the run ends each round's move appears once (WORK-11).
#[tokio::test]
async fn a_rebuild_during_a_cards_second_loop_round_repeats_no_move() -> TestResult {
    let b = bench()?;
    let (_, hold_r2_dev, hold_r2_qa) = install_holds(&b)?;
    std::fs::write(&hold_r2_dev, "")?;
    let d = start(&b).await?;
    let outcome = async {
        let flow = gated_team(|_| {})?;
        let (sid, _) = launch(&d, &b.ws, Some(flow), json!({}), &[("B", REJECT_ONCE)]).await?;
        let s = wait_for(&d, &sid, |s| {
            card(s, "B").is_ok_and(|c| c.iteration == 2 && c.column == InProgress)
        })
        .await?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&b.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let runs = Arc::clone(&d.state().run_manager);
        d.state()
            .session_drivers
            .rebuild(Arc::clone(&store), Arc::clone(&runs), s.id.clone())
            .await;

        use BoardColumn::{Backlog, HumanReview, InProgress, ToTest};
        use CardMoveReason::{Checking, FindingsReturned, PassedChecks, Started};
        let chain_of = |all: Vec<(String, Vec<Move>)>| -> Vec<_> {
            all.into_iter()
                .find(|(k, _)| k == "B")
                .map_or_default(|(_, m)| m.into_iter().map(|m| (m.0, m.1, m.2)).collect())
        };
        assert_eq!(
            chain_of(moves_of(&d, &b.ws, &s).await?),
            vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, InProgress, Some(FindingsReturned)),
            ]
        );

        std::fs::write(&hold_r2_qa, "")?;
        std::fs::remove_file(&hold_r2_dev)?;
        wait_for(&d, &sid, |s| {
            card(s, "B").is_ok_and(|c| c.iteration == 2 && c.column == ToTest)
        })
        .await?;
        d.state()
            .session_drivers
            .rebuild(store, runs, s.id.clone())
            .await;
        assert_eq!(
            chain_of(moves_of(&d, &b.ws, &s).await?),
            vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, InProgress, Some(FindingsReturned)),
                (InProgress, ToTest, Some(Checking)),
            ]
        );

        std::fs::remove_file(&hold_r2_qa)?;
        wait_for(&d, &sid, |s| {
            card(s, "B").is_ok_and(|c| !matches!(c.column, InProgress | ToTest))
        })
        .await?;
        let end = settled(&d, &b.ws, &sid).await?;
        assert_eq!(
            chain_of(moves_of(&d, &b.ws, &end).await?),
            vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, InProgress, Some(FindingsReturned)),
                (InProgress, ToTest, Some(Checking)),
                // The run went on through the rebuild: its start commit was kept, so its work
                // goes on the card branch and the card passes (CHANGES-03B).
                (ToTest, HumanReview, Some(PassedChecks)),
            ]
        );
        Ok(())
    }
    .await;
    let _ = std::fs::remove_file(&hold_r2_dev);
    let _ = std::fs::remove_file(&hold_r2_qa);
    d.shutdown().await;
    outcome
}
