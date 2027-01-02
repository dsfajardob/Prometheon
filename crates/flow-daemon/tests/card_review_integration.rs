#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A card waits at its own review gate (REVIEW-02): a copy of the Standard team's earlier,
//! larger shape (`tests/fixtures/flows/standard-team-v8.json`, with its separate Review step that
//! these tests reshape) whose implementation step declares `gate: approve_card`, over the fake CLI
//! (`tests/fixtures/fake-standard-team.mjs`, behind a wrapper that keeps each prompt) in a temp
//! Git repository with an invented identity. An approval merges the card, logs the merge and
//! delivers it; a send back reaches the next prompts with the person's note and counts; a
//! verdict of the gated step only advises.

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
    BoardColumn, CardMoveReason, CardReviewEntry, CliProviderDetector, DeliveryOutcome,
    EventFilter, EventPayload, EventStore, FlowConfigFile, FlowEngineBackend as _, GateDecision,
    GateKind, HarnessDetection, HarnessId, LoginState, MergeOutcome, RetestOutcome, Session,
    SessionCard, SessionEvent, SessionStatus, TurnStatus, card_branch_name, session_branch_name,
    session_runtime::OpenGate,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
/// What a test waits for in the session and its open gates.
type Until<'a> = Box<dyn FnMut(&Session, &[OpenGate]) -> bool + 'a>;

const WAIT: Duration = Duration::from_secs(90);
/// The fake's texts (see its header).
const REJECT_ONCE: &str = "QA sends this card back once.";
const REJECT_ALWAYS: &str = "QA rejects this card every round.";
const KEEP_CONFLICT: &str = "Never resolve a merge conflict.";
const QA_FINDING: &str = "The saved note is not shown after a reload.";
const NOTE: &str = "NOTE-4417: the empty state needs a sentence.";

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

async fn send_raw(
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
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, body))
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, body) = send_raw(d, m, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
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

/// A daemon over the fake CLIs, each prompt kept in `<root>/prompts`, with a Git workspace;
/// a session of the gated team (changed by `change`) whose person writes `cards`.
struct Bench {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    ws: PathBuf,
    d: RunningDaemon,
    sid: String,
}

async fn bench(change: impl FnOnce(&mut Value), cards: &[(&str, &str)]) -> TestResult<Bench> {
    bench_with(change, |_| {}, cards).await
}

async fn bench_with(
    change: impl FnOnce(&mut Value),
    session_opts: impl FnOnce(&mut Value),
    cards: &[(&str, &str)],
) -> TestResult<Bench> {
    bench_checked(change, session_opts, None, cards).await
}

/// [`bench_with`], the workspace folder running `check` as its check command.
async fn bench_checked(
    change: impl FnOnce(&mut Value),
    session_opts: impl FnOnce(&mut Value),
    check: Option<&str>,
    cards: &[(&str, &str)],
) -> TestResult<Bench> {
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
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/flows/standard-team-v8.json");
    let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    flow["flow_id"] = json!("flw_team_copy");
    flow["is_template"] = json!(false);
    flow["turns"][2]["gate"] = json!({"kind": "approve_card"});
    change(&mut flow);
    let config: FlowConfigFile = serde_json::from_value(flow)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    let req = json!({"name": "Notes", "description": "", "root_path": ws});
    let project = send(&d, Method::POST, "/api/projects", req).await?;
    if let Some(check) = check {
        let folder = &project["linked_folders"][0];
        let body = json!({"id": folder["id"], "path": folder["path"], "label": folder["label"],
            "is_primary_output": true, "access": "ReadWrite", "description": "", "check_command": check});
        let uri = format!(
            "/api/projects/{}/folders/{}",
            project["id"].as_str().ok_or("no id")?,
            folder["id"].as_str().ok_or("no folder id")?
        );
        send(&d, Method::PUT, &uri, body).await?;
    }
    let mut req = json!({"project_id": project["id"], "flow_id": "flw_team_copy", "title": "Notes",
        "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user",
        "delivery_policy": "AfterEachCard"});
    session_opts(&mut req);
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    for (code, criteria) in cards {
        let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
            "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"], "depends_on_codes": []});
        send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards"),
            card,
        )
        .await?;
    }
    Ok(Bench {
        _tmp: tmp,
        root,
        ws,
        d,
        sid,
    })
}

impl Bench {
    /// The session and its open gates once `done` holds (bounded; `fast` polls every 10 ms).
    async fn wait(
        &self,
        fast: bool,
        mut done: impl FnMut(&Session, &[OpenGate]) -> bool,
    ) -> TestResult<(Session, Vec<OpenGate>)> {
        let start = Instant::now();
        loop {
            let uri = format!("/api/sessions/{}", self.sid);
            let s: Session =
                serde_json::from_value(send(&self.d, Method::GET, &uri, Value::Null).await?)?;
            let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await?
            else {
                return Err("the workspace's store is not open".into());
            };
            let gates = store.db().list_gates(Some(&s.id)).await?;
            let open: Vec<_> = gates
                .into_iter()
                .filter_map(|(g, o)| o.then_some(g))
                .collect();
            if done(&s, &open) {
                return Ok((s, open));
            }
            assert!(start.elapsed() < WAIT, "never reached: {:?}", s.cards);
            tokio::time::sleep(Duration::from_millis(if fast { 10 } else { 50 })).await;
        }
    }

    async fn events(&self) -> TestResult<Vec<SessionEvent>> {
        let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let filter = EventFilter {
            session_id: Some(flow_contracts::SessionId::new(self.sid.as_str())),
            run_id: None,
        };
        let log = store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        Ok((log.into_iter())
            .filter_map(|e| match e.payload {
                EventPayload::Session(event) => Some(event),
                EventPayload::Run(_) => None,
            })
            .collect())
    }

    async fn decide(&self, gate: &OpenGate, decision: GateDecision) -> TestResult {
        let uri = format!("/api/sessions/{}/gates/{}/decide", self.sid, gate.gate_id);
        let body = json!({"expected_version": gate.version, "decision": decision});
        send(&self.d, Method::POST, &uri, body).await.map(drop)
    }
}

fn card<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
    Ok(s.cards
        .iter()
        .find(|c| c.code == code)
        .ok_or(format!("no card {code}"))?)
}

fn gate_of<'a>(gates: &'a [OpenGate], c: &SessionCard) -> Option<&'a OpenGate> {
    gates.iter().find(|g| g.card_id.as_ref() == Some(&c.id))
}

/// Each `CardMoved` of the card: (from, to, reason, comment).
type Move = (
    BoardColumn,
    BoardColumn,
    Option<CardMoveReason>,
    Option<String>,
);
fn moves(log: &[SessionEvent], c: &SessionCard) -> Vec<Move> {
    (log.iter())
        .filter_map(|e| {
            let SessionEvent::CardMoved {
                card_id,
                from,
                to,
                reason,
                comment,
                ..
            } = e
            else {
                return None;
            };
            (card_id == &c.id).then(|| (*from, *to, *reason, comment.clone()))
        })
        .collect()
}

/// Two cards pass and wait at their gates, each opened once with the card in Human review.
/// A is approved: merged with its `CardMerged` commit, Done, delivered, its history shows the
/// commit; B still waits. B is sent back with a note: it moves back counted once, its loop
/// starts at round 1, the developer's and the checker's prompts hold the note, and it waits at a
/// new gate.
#[tokio::test]
async fn an_approval_merges_and_delivers_and_a_send_back_carries_the_note() -> TestResult {
    let b = bench(no_review, &[("A", "It works."), ("B", REJECT_ONCE)]).await?;
    let outcome = approve_then_send_back(&b).await;
    b.d.shutdown().await;
    outcome
}

async fn approve_then_send_back(b: &Bench) -> TestResult {
    let both = |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
    let (s, gates) = b.wait(false, both).await?;
    let log = b.events().await?;
    for c in &s.cards {
        assert_eq!(c.column, BoardColumn::HumanReview, "{}", c.code);
        let opened = |e: &SessionEvent| matches!(e, SessionEvent::GateOpened { card_id: Some(id), .. } if id == &c.id);
        assert_eq!(log.iter().filter(|e| opened(e)).count(), 1, "{}", c.code);
        let at = log.iter().position(opened).ok_or("no GateOpened")?;
        let before = moves(&log[..at], c);
        let last = before.last().map(|m| (m.1, m.2));
        assert_eq!(
            last,
            Some((BoardColumn::HumanReview, Some(CardMoveReason::PassedChecks)))
        );
    }
    let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
    b.decide(gate_of(&gates, &a).ok_or("no gate")?, GateDecision::Approve)
        .await?;
    let done =
        |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
    let (s, gates) = b.wait(false, done).await?;
    let delivered = |log: &[SessionEvent]| {
        log.iter().any(|e| {
            matches!(
                e,
                SessionEvent::DeliveryFinished {
                    outcome: DeliveryOutcome::Delivered { .. },
                    ..
                }
            )
        })
    };
    let start = Instant::now();
    let log = loop {
        let log = b.events().await?;
        if delivered(&log) {
            break log;
        }
        assert!(start.elapsed() < WAIT, "A was never delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let last = moves(&log, &a).last().map(|m| (m.0, m.1, m.2));
    let finished = (
        BoardColumn::HumanReview,
        BoardColumn::Done,
        Some(CardMoveReason::Finished),
    );
    assert_eq!(last, Some(finished));
    let commit = (log.iter())
        .find_map(|e| {
            let SessionEvent::CardMerged {
                card_id,
                outcome: MergeOutcome::Merged { commit },
            } = e
            else {
                return None;
            };
            (card_id == &a.id).then(|| commit.clone())
        })
        .ok_or("no CardMerged of A")?;
    git(
        &b.ws,
        &[
            "merge-base",
            "--is-ancestor",
            &commit,
            &session_branch_name(&s.id),
        ],
    )?;
    let uri = format!("/api/sessions/{}/cards/{}/reviews", b.sid, a.id);
    let history: Vec<CardReviewEntry> =
        serde_json::from_value(send(&b.d, Method::GET, &uri, Value::Null).await?)?;
    let got: Vec<_> = history
        .iter()
        .map(|h| (h.decision.clone(), h.merge_commit.clone()))
        .collect();
    assert_eq!(got, [(GateDecision::Approve, Some(commit))]);
    assert_eq!(card(&s, "B")?.column, BoardColumn::HumanReview);
    let first = gate_of(&gates, &bc).ok_or("B's gate closed")?.clone();

    let note = GateDecision::SendBack {
        note: NOTE.to_owned(),
    };
    b.decide(&first, note).await?;
    let counted = |s: &Session, _: &[OpenGate]| card(s, "B").is_ok_and(|c| c.sent_back_count == 1);
    let (s, _) = b.wait(true, counted).await?;
    let c = card(&s, "B")?;
    assert_eq!((c.iteration, c.max_iterations), (1, 3));
    let again = |s: &Session, g: &[OpenGate]| {
        card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != first.gate_id))
    };
    let (s, _) = b.wait(false, again).await?;
    let c = card(&s, "B")?;
    assert_eq!((c.column, c.sent_back_count), (BoardColumn::HumanReview, 1));
    let sent = moves(&b.events().await?, c)
        .into_iter()
        .find(|m| m.2 == Some(CardMoveReason::SentBack));
    assert_eq!(
        sent.map(|m| (m.0, m.1, m.3)),
        Some((
            BoardColumn::HumanReview,
            BoardColumn::InProgress,
            Some(NOTE.to_owned())
        ))
    );
    assert_eq!(card(&s, "A")?.sent_back_count, 0);
    // The developer's rework and the checker's rounds of it.
    let noted = noted(&b.root)?;
    assert!(noted.contains(&false) && noted.contains(&true), "{noted:?}");
    Ok(())
}

/// What a card asks changes while it waits at its review, after its work read it: the approval
/// does not make it Done (nothing merged, nothing delivered). It runs again with what it asks
/// now, the card says why, its builder's prompt holds the new criteria and the reason, and it
/// waits at a new gate, its one retry after a conflict unused; approved then, it is Done.
#[tokio::test]
async fn a_card_whose_criteria_changed_at_its_review_runs_again_before_done() -> TestResult {
    let b = bench(no_review, &[("A", "It works.")]).await?;
    let outcome = criteria_changed_at_review(&b).await;
    b.d.shutdown().await;
    outcome
}

async fn criteria_changed_at_review(b: &Bench) -> TestResult {
    const FAST: &str = "It opens in under a second.";
    let waits = |s: &Session, g: &[OpenGate]| card(s, "A").is_ok_and(|c| gate_of(g, c).is_some());
    let (s, gates) = b.wait(false, waits).await?;
    let a = card(&s, "A")?.clone();
    assert_eq!((a.column, a.asks_changed), (BoardColumn::HumanReview, None));
    let first = gate_of(&gates, &a).ok_or("no gate")?.clone();
    let uri = format!("/api/sessions/{}/cards/{}", b.sid, a.id);
    let ask = json!({"acceptance_criteria": format!("It works.\n{FAST}")});
    let edited: Session = serde_json::from_value(send(&b.d, Method::PATCH, &uri, ask).await?)?;
    assert_eq!(
        card(&edited, "A")?.asks_changed,
        Some(true),
        "its work read less"
    );
    b.decide(&first, GateDecision::Approve).await?;
    let again = |s: &Session, g: &[OpenGate]| {
        card(s, "A").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != first.gate_id))
    };
    let (s, gates) = b.wait(false, again).await?;
    let c = card(&s, "A")?;
    assert_eq!((c.column, c.asks_changed), (BoardColumn::HumanReview, None));
    assert_eq!(c.conflict_retry_used, None);
    let log = b.events().await?;
    let merged = |e: &SessionEvent| matches!(e, SessionEvent::CardMerged { card_id, .. } if card_id == &a.id);
    assert!(
        !log.iter().any(merged),
        "the work that read less was not merged"
    );
    let delivered = |e: &SessionEvent| matches!(e, SessionEvent::DeliveryFinished { .. });
    assert!(!log.iter().any(delivered), "nor delivered");
    let reasons: Vec<&str> = (log.iter())
        .filter_map(|e| {
            if let SessionEvent::CardRunsAgain {
                card_id, reason, ..
            } = e
                && card_id == &a.id
            {
                Some(reason.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        reasons,
        ["Criteria changed after its work was done — running again to meet them"],
        "changed at its review, not while it ran"
    );
    let back = moves(&log, c)
        .into_iter()
        .find(|m| m.2 == Some(CardMoveReason::SentBackToFix));
    assert_eq!(
        back.map(|m| (m.0, m.1)),
        Some((BoardColumn::HumanReview, BoardColumn::InProgress))
    );
    let mut told = false;
    for entry in std::fs::read_dir(b.root.join("prompts"))? {
        let text = std::fs::read_to_string(entry?.path())?;
        told |= text.contains(FAST) && text.contains("changed after you read them");
    }
    assert!(
        told,
        "the rerun reads what the card asks now, and why it runs"
    );
    b.decide(gate_of(&gates, c).ok_or("no gate")?, GateDecision::Approve)
        .await?;
    let done =
        |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
    b.wait(false, done).await?;
    Ok(())
}

/// For each prompt given that holds the note, whether it was QA's.
fn noted(root: &Path) -> TestResult<Vec<bool>> {
    let mut noted = Vec::new();
    for entry in std::fs::read_dir(root.join("prompts"))? {
        let text = std::fs::read_to_string(entry?.path())?;
        if text.contains(NOTE) {
            noted.push(text.contains("You are the QA reviewer"));
        }
    }
    Ok(noted)
}

/// A per-card step after the build hands in a verdict and holds each card at its gate (the
/// build's own gate taken off): its checker rejects A, which the build's QA approved. A waits at
/// the gate with the build's QA result as it was and no send back counted. Sent back there,
/// the build's developer runs again with the note, and A waits at a new gate.
#[tokio::test]
async fn a_verdict_of_the_gated_step_only_advises_and_a_send_back_reaches_the_build() -> TestResult
{
    let gated_check = |f: &mut Value| {
        if let Some(build) = f["turns"][2].as_object_mut() {
            build.remove("gate");
        }
        for (i, turn) in (f["turns"].as_array_mut().into_iter().flatten())
            .enumerate()
            .skip(3)
        {
            turn["order_index"] = json!(i + 2);
        }
        let check = json!({"id": "turn_3b_check", "order_index": 4, "title": "3b Card check",
            "description": "QA checks each card once more", "output_name": "card_check",
            "output_kind": "Verdict", "step_mode": "per_card_loop", "gate": {"kind": "approve_card"}});
        let prompt = format!(
            "Check the card once more. {REJECT_ALWAYS} Start with the bare word approved or rejected."
        );
        let checker = json!({"node_id": "agent-qa-card", "label": "QA", "agent_id": "agt_starter_qa",
            "output_kind": "Verdict", "overrides": {"main_prompt": prompt}, "turn_id": "turn_3b_check",
            "round_id": null, "parent_loop_id": null, "gate_role": null, "output_globs": [],
            "position": {"x": 1540, "y": 520}});
        if let Some(turns) = f["turns"].as_array_mut() {
            turns.insert(3, check);
        }
        if let Some(agents) = f["agents"].as_array_mut() {
            agents.push(checker);
        }
    };
    let b = bench(gated_check, &[("A", "It works.")]).await?;
    let outcome = async {
        let waits = |s: &Session, g: &[OpenGate]| {
            card(s, "A")
                .is_ok_and(|c| c.column == BoardColumn::HumanReview && gate_of(g, c).is_some())
        };
        let (s, gates) = b.wait(false, waits).await?;
        let r = card(&s, "A")?;
        let got = (
            r.column,
            r.qa_passed,
            r.qa_not_passed_flag,
            r.sent_back_count,
        );
        assert_eq!(got, (BoardColumn::HumanReview, Some(true), None, 0));
        let first = gate_of(&gates, r).ok_or("no gate")?.clone();
        let note = GateDecision::SendBack {
            note: NOTE.to_owned(),
        };
        b.decide(&first, note).await?;
        let again = |s: &Session, g: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != first.gate_id))
        };
        let (s, _) = b.wait(false, again).await?;
        assert_eq!(card(&s, "A")?.sent_back_count, 1);
        // The build's developer, a step before the gate, and the checker at the gate.
        let noted = noted(&b.root)?;
        assert!(noted.contains(&false) && noted.contains(&true), "{noted:?}");
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// A card whose checks did not pass waits flagged at its gate; sent back, its rework starts
/// with neither its old QA result nor its flag, so no read shows the flag without the result.
#[tokio::test]
async fn a_send_back_clears_the_checks_not_passed_flag_with_the_qa_result() -> TestResult {
    let b = bench(|_| {}, &[("R", REJECT_ALWAYS)]).await?;
    let outcome = async {
        let flagged = |s: &Session, g: &[OpenGate]| {
            card(s, "R")
                .is_ok_and(|c| c.qa_not_passed_flag == Some(true) && gate_of(g, c).is_some())
        };
        let (s, gates) = b.wait(false, flagged).await?;
        let first = gate_of(&gates, card(&s, "R")?).ok_or("no gate")?.clone();
        let note = GateDecision::SendBack {
            note: NOTE.to_owned(),
        };
        b.decide(&first, note).await?;
        let (mut stale, mut cleared) = (Vec::new(), false);
        let again = |s: &Session, g: &[OpenGate]| {
            let Ok(r) = card(s, "R") else { return false };
            if r.qa_passed.is_none() && r.qa_not_passed_flag == Some(true) {
                stale.push(r.column);
            }
            cleared |= (r.qa_passed, r.qa_not_passed_flag) == (None, None);
            gate_of(g, r).is_some_and(|g| g.gate_id != first.gate_id)
        };
        let (s, _) = b.wait(true, again).await?;
        assert!(cleared, "the rework never started without its old result");
        assert_eq!(
            stale,
            Vec::<BoardColumn>::new(),
            "the flag outlived the QA result"
        );
        assert_eq!(card(&s, "R")?.sent_back_count, 1);
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

fn conflict_events(log: &[SessionEvent], c: &SessionCard) -> Vec<Vec<String>> {
    (log.iter())
        .filter_map(|e| {
            let SessionEvent::CardMerged {
                card_id,
                outcome: MergeOutcome::Conflict { files },
            } = e
            else {
                return None;
            };
            (card_id == &c.id).then(|| files.clone())
        })
        .collect()
}

/// No second review step after Implementation: an approved card goes Done at once.
fn no_review(f: &mut Value) {
    if let Some(review) = f["turns"][3].as_object_mut() {
        review.insert("output_kind".to_owned(), json!("Any"));
        review.remove("step_mode");
        review.remove("gate");
    }
}

/// Starts a gated team with cards A and B writing `shared.txt`, approves A to Done, and
/// returns the bench, B, and B's open gate.
async fn conflict_bench(b_criteria: &str) -> TestResult<(Bench, SessionCard, OpenGate)> {
    let cards = [("A", "Write shared.txt with: from A."), ("B", b_criteria)];
    // The whole Review step keeps a person's gate at its node, as the team had before each
    // card got its own review: a Blocked card must not keep the session from reaching it.
    let whole_review = |f: &mut Value| {
        no_review(f);
        let nodes = f["agents"].as_array_mut().into_iter().flatten();
        for node in nodes.filter(|a| a["node_id"] == "agent-review-gate") {
            node["gate_role"] = json!("HumanReview");
        }
    };
    let b = bench(whole_review, &cards).await?;
    let both = |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
    let (s, gates) = b.wait(false, both).await?;
    let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
    b.decide(
        gate_of(&gates, &a).ok_or("no gate A")?,
        GateDecision::Approve,
    )
    .await?;
    let a_done =
        |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
    let (_, gates) = b.wait(false, a_done).await?;
    let g1 = gate_of(&gates, &bc).ok_or("no gate B")?.clone();
    Ok((b, bc, g1))
}

/// First conflict at approval moves the card back to In progress (`sent_back_to_fix`) with
/// `conflict_retry_used` set and a single Conflict event, gives its builder the session branch
/// and conflicting file, waits at a new gate once resolved, and merges on the second approval.
#[tokio::test]
async fn a_conflict_at_approval_retries_once_and_merges_on_second_approval() -> TestResult {
    let (b, _, g1) = conflict_bench("Write shared.txt with: from B.").await?;
    let outcome = async {
        b.decide(&g1, GateDecision::Approve).await?;
        let g2_open = |s: &Session, g: &[OpenGate]| {
            card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != g1.gate_id))
        };
        let (s, gates) = b.wait(false, g2_open).await?;
        let bc = card(&s, "B")?.clone();
        assert_eq!(
            (bc.column, bc.conflict_retry_used, bc.sent_back_count),
            (BoardColumn::HumanReview, Some(true), 0)
        );
        let log = b.events().await?;
        assert_eq!(conflict_events(&log, &bc), [vec!["shared.txt".to_owned()]]);
        let fix = (
            BoardColumn::HumanReview,
            BoardColumn::InProgress,
            Some(CardMoveReason::SentBackToFix),
        );
        assert!(
            moves(&log, &bc).iter().any(|m| (m.0, m.1, m.2) == fix),
            "{:?}",
            moves(&log, &bc)
        );
        let branch = session_branch_name(&s.id);
        let briefed = std::fs::read_dir(b.root.join("prompts"))?.any(|entry| {
            entry.is_ok_and(|e| {
                std::fs::read_to_string(e.path()).is_ok_and(|t| {
                    !t.contains("You are the QA reviewer")
                        && t.contains(&branch)
                        && t.contains("shared.txt")
                })
            })
        });
        assert!(
            briefed,
            "builder prompt never named {branch} and shared.txt"
        );
        let g2 = gate_of(&gates, &bc).ok_or("no second gate B")?.clone();
        b.decide(&g2, GateDecision::Approve).await?;
        let b_done =
            |s: &Session, _: &[OpenGate]| card(s, "B").is_ok_and(|c| c.column == BoardColumn::Done);
        let (s, _) = b.wait(false, b_done).await?;
        let log = b.events().await?;
        assert_eq!(conflict_events(&log, &bc).len(), 1);
        let commit = (log.iter())
            .find_map(|e| {
                let SessionEvent::CardMerged {
                    card_id,
                    outcome: MergeOutcome::Merged { commit },
                } = e
                else {
                    return None;
                };
                (card_id == &bc.id).then(|| commit.clone())
            })
            .ok_or("no CardMerged of B")?;
        git(&b.ws, &["merge-base", "--is-ancestor", &commit, &branch])?;
        assert_eq!(card(&s, "B")?.column, BoardColumn::Done);
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// W7-RETEST, right before a reviewed card lands: A and B are built at once and both wait for
/// review; A is approved and lands. B passed its own check, but the folder's check fails once
/// A's work is there too: approving B re-tests it on the combined code, which fails, so B goes
/// back to its builder, told that A landed and that its branch now holds A's work. Its fix
/// passes, B waits for review again, and a second approval lands it, not re-tested again.
#[tokio::test]
async fn an_approved_card_is_retested_with_what_landed_and_a_failure_goes_back_to_its_builder()
-> TestResult {
    let check = "test \"$(ls work | wc -l)\" -lt 2 -o -f ok.txt";
    let cards = [("A", "Any."), ("B", "Any.")];
    let b = bench_checked(no_review, |_| {}, Some(check), &cards).await?;
    let outcome = async {
        let both = |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
        let (s, gates) = b.wait(false, both).await?;
        let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
        b.decide(gate_of(&gates, &a).ok_or("no gate A")?, GateDecision::Approve)
            .await?;
        let a_done =
            |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
        let (_, gates) = b.wait(false, a_done).await?;
        let g1 = gate_of(&gates, &bc).ok_or("no gate B")?.clone();
        b.decide(&g1, GateDecision::Approve).await?;
        let again = |s: &Session, g: &[OpenGate]| {
            card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != g1.gate_id))
        };
        let (_, gates) = b.wait(false, again).await?;
        let log = b.events().await?;
        let failed: Vec<&flow_contracts::CheckCommandEvidence> = (log.iter())
            .filter_map(|e| {
                let SessionEvent::CardRetestFinished {
                    card_id,
                    with_cards,
                    outcome: RetestOutcome::Failed { evidence, .. },
                    ..
                } = e
                else {
                    return None;
                };
                (card_id == &bc.id && with_cards == &["A".to_owned()]).then_some(evidence)
            })
            .collect();
        assert_eq!(failed.len(), 1, "{log:?}");
        assert_eq!(failed.first().map(|e| e.exit_code), Some(Some(1)));
        let retested = |e: &SessionEvent| {
            matches!(e, SessionEvent::CardRetestStarted { card_id, .. } if card_id == &a.id)
        };
        assert!(!log.iter().any(retested), "A is never re-tested");
        let briefed = std::fs::read_dir(b.root.join("prompts"))?.any(|entry| {
            entry.is_ok_and(|e| {
                std::fs::read_to_string(e.path()).is_ok_and(|t| {
                    t.contains("B passed its own checks, but not together with the work that \
                                landed while it was built: A \"Card A\"")
                        && t.contains("Do not undo the merge")
                })
            })
        });
        assert!(briefed, "B's builder was never told A landed");
        // The re-test is B's next served check run, after its own: it failed, with the
        // command's exit code; the fix's own check passed after it.
        let uri = format!("/api/sessions/{}/cards/{}/test-results", b.sid, bc.id);
        let served: flow_contracts::TestResultsResponse =
            serde_json::from_value(send(&b.d, Method::GET, &uri, Value::Null).await?)?;
        let mut runs: Vec<(u32, bool, Option<i32>)> = (served.runs.iter())
            .map(|r| (r.iteration, r.passed, r.exit_code))
            .collect();
        runs.sort_unstable();
        assert_eq!(
            runs,
            [(1, true, Some(0)), (2, false, Some(1)), (3, true, Some(0))],
            "{:?}",
            served.runs
        );
        let g2 = gate_of(&gates, &bc).ok_or("no second gate B")?.clone();
        b.decide(&g2, GateDecision::Approve).await?;
        let b_done =
            |s: &Session, _: &[OpenGate]| card(s, "B").is_ok_and(|c| c.column == BoardColumn::Done);
        let (s, _) = b.wait(false, b_done).await?;
        let log = b.events().await?;
        let runs = (log.iter())
            .filter(|e| matches!(e, SessionEvent::CardRetestStarted { card_id, .. } if card_id == &bc.id))
            .count();
        assert_eq!(runs, 1, "its fix was tested by its own check");
        let branch = session_branch_name(&s.id);
        assert_eq!(git(&b.ws, &["show", &format!("{branch}:ok.txt")])?, "ok");
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// Card `code` is Done.
fn done(code: &str) -> impl FnMut(&Session, &[OpenGate]) -> bool + '_ {
    move |s, _| card(s, code).is_ok_and(|c| c.column == BoardColumn::Done)
}

/// How card `c`'s finished re-tests ended, in order: the cards each ran with, and whether it
/// passed.
fn retests_of<'a>(log: &'a [SessionEvent], c: &SessionCard) -> Vec<(&'a [String], bool)> {
    (log.iter())
        .filter_map(|e| {
            let SessionEvent::CardRetestFinished {
                card_id,
                with_cards,
                outcome,
                ..
            } = e
            else {
                return None;
            };
            let passed = matches!(outcome, RetestOutcome::Passed);
            (card_id == &c.id).then_some((with_cards.as_slice(), passed))
        })
        .collect()
}

/// How many re-tests of card `c` started.
fn retests_started(log: &[SessionEvent], c: &SessionCard) -> usize {
    (log.iter())
        .filter(
            |e| matches!(e, SessionEvent::CardRetestStarted { card_id, .. } if card_id == &c.id),
        )
        .count()
}

/// The checkout of `branch` among `repo`'s worktrees.
fn worktree_of(repo: &Path, branch: &str) -> TestResult<PathBuf> {
    let listed = git(repo, &["worktree", "list", "--porcelain"])?;
    let wanted = format!("branch refs/heads/{branch}");
    let found = (listed.split("\n\n"))
        .find(|block| block.lines().any(|l| l == wanted))
        .and_then(|block| block.lines().next())
        .and_then(|l| l.strip_prefix("worktree "));
    Ok(PathBuf::from(
        found.ok_or(format!("no worktree of {branch}"))?,
    ))
}

/// W7-RETEST at a reviewer's verdict, where the gated team's line ends (QA's Verdict holds each
/// card at its gate; YOLO approves the gates here, so A lands while B is still being built):
/// QA approves B, whose check then fails with A's work in. B goes back to its builder with the
/// brief before any gate opens for it, no review counted; its fix passes and B lands, re-tested
/// once.
#[tokio::test]
async fn a_failed_retest_at_the_reviewers_verdict_sends_the_card_back_before_its_gate() -> TestResult
{
    retest_at_a_verdict(true).await
}

/// W7-RETEST where an ungated line ends at QA's Verdict: QA approves B in To test, its check
/// fails with A's work in, and B moves from To test back to its builder with the brief on the
/// move (kept in the log for a restart), its one retry spent; its fix passes and B lands.
#[tokio::test]
async fn a_failed_retest_at_the_end_of_an_ungated_line_sends_the_card_back_from_to_test()
-> TestResult {
    retest_at_a_verdict(false).await
}

async fn retest_at_a_verdict(gated: bool) -> TestResult {
    let go_dir = tempfile::TempDir::new()?;
    let go = std::fs::canonicalize(go_dir.path())?.join("go");
    let wait_for_go = format!("Build once {} exists.", go.display());
    let check = "test \"$(ls work | wc -l)\" -lt 2 -o -f ok.txt";
    let cards = [("A", "Any."), ("B", wait_for_go.as_str())];
    // Only the review step may hold a card at a gate.
    let review_gates = |f: &mut Value| {
        if let Some(build) = f["turns"][2].as_object_mut() {
            build.remove("gate");
        }
        if !gated && let Some(review) = f["turns"][3].as_object_mut() {
            review.remove("gate");
        }
    };
    let yolo = |req: &mut Value| {
        if gated {
            req["yolo_enabled"] = json!(true);
            req["yolo"] = json!({"auto_resolve_gates": ["approve_card"]});
        }
    };
    let b = bench_checked(review_gates, yolo, Some(check), &cards).await?;
    let outcome = async {
        b.wait(false, done("A")).await?;
        std::fs::write(&go, "")?;
        let (s, _) = b.wait(false, done("B")).await?;
        let bc = card(&s, "B")?.clone();
        let log = b.events().await?;
        let with_a: &[String] = &["A".to_owned()];
        assert_eq!(retests_of(&log, &bc), [(with_a, false)], "{log:?}");
        let sent_back = |e: &SessionEvent| {
            matches!(e, SessionEvent::CardMoved { card_id, reason: Some(CardMoveReason::SentBackToFix), .. } if card_id == &bc.id)
        };
        let gate = |e: &SessionEvent| {
            matches!(e, SessionEvent::GateOpened { kind: GateKind::ApproveCard, card_id: Some(id), .. } if id == &bc.id)
        };
        let back = log.iter().position(sent_back).ok_or("B was never sent back")?;
        assert!(
            log.iter().position(gate).is_none_or(|g| g > back),
            "B's gate opened before its fix: {log:?}"
        );
        if !gated {
            assert!(log.iter().position(gate).is_none(), "no gate: {log:?}");
        }
        let back: Vec<Move> = (moves(&log, &bc).into_iter())
            .filter(|m| m.2 == Some(CardMoveReason::SentBackToFix))
            .collect();
        assert_eq!(back.len(), 1, "{:?}", moves(&log, &bc));
        if !gated {
            assert_eq!(back.first().map(|m| m.0), Some(BoardColumn::ToTest), "{back:?}");
        }
        let brief = back.first().and_then(|m| m.3.clone()).unwrap_or_default();
        assert!(
            brief.contains("not together with the work that landed while it was built: A"),
            "{brief}"
        );
        // QA approved it: no review is counted, and its one retry is spent.
        assert_eq!(bc.sent_back_count, 0);
        assert_eq!(bc.conflict_retry_used, Some(true));
        let branch = session_branch_name(&s.id);
        assert_eq!(git(&b.ws, &["show", &format!("{branch}:ok.txt")])?, "ok");
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// How many runs of an agent started for card `c`.
fn invocations_of(log: &[SessionEvent], c: &SessionCard) -> usize {
    (log.iter())
        .filter(|e| {
            matches!(e, SessionEvent::InvocationStarted { card_id: Some(id), .. } if id == &c.id)
        })
        .count()
}

/// W7-RETEST across a restart at a card's merge: A lands; B, approved at its gate, is re-tested
/// with A, and the daemon stops while the check runs on the combined code. Started again, B's
/// builder does not run again and B is not landed untested: the re-test the log owes runs once
/// more, named for A, passes, and only then is B merged.
#[tokio::test]
async fn a_retest_cut_by_a_restart_at_the_merge_runs_again_before_the_card_lands() -> TestResult {
    let marks = tempfile::TempDir::new()?;
    let marks = std::fs::canonicalize(marks.path())?;
    let (slept, runs) = (marks.join("slept"), marks.join("runs.log"));
    // On the combined code the check notes each run; the first one hangs past the stop.
    let check = format!(
        "if test -f a.txt -a -f b.txt; then echo ran >> '{}'; if test ! -f '{}'; then touch '{}'; sleep 30; fi; fi; true",
        runs.display(),
        slept.display(),
        slept.display()
    );
    let cards = [("A", "Also write a.txt."), ("B", "Also write b.txt.")];
    let b = bench_checked(no_review, |_| {}, Some(&check), &cards).await?;
    let before = async {
        let all = |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
        let (s, gates) = b.wait(false, all).await?;
        let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
        b.decide(
            gate_of(&gates, &a).ok_or("no gate A")?,
            GateDecision::Approve,
        )
        .await?;
        let (_, gates) = b.wait(false, done("A")).await?;
        b.decide(
            gate_of(&gates, &bc).ok_or("no gate B")?,
            GateDecision::Approve,
        )
        .await?;
        let start = Instant::now();
        while !slept.exists() {
            assert!(
                start.elapsed() < WAIT,
                "the check never ran on the combined code"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let log = b.events().await?;
        assert_eq!(retests_started(&log, &bc), 1, "{log:?}");
        assert_eq!(retests_of(&log, &bc), [], "cut before it ended: {log:?}");
        Ok::<_, Box<dyn std::error::Error>>((bc.clone(), invocations_of(&log, &bc)))
    }
    .await;
    let Bench {
        _tmp,
        root,
        ws,
        d,
        sid,
    } = b;
    d.shutdown().await;
    let (bc, ran_before) = before?;
    std::fs::write(
        root.join("data").join("settings.json"),
        r#"{"after_restart":"auto_resume"}"#,
    )?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeTeam(root.join("bin")));
    let d = flow_daemon::start_daemon_with_detector(support::accepted(config), detector).await?;
    let b = Bench {
        _tmp,
        root,
        ws,
        d,
        sid,
    };
    let outcome = async {
        let start = Instant::now();
        let s = loop {
            let (s, _) = b.wait(true, |_, _| true).await?;
            if card(&s, "B")?.column == BoardColumn::Done {
                break s;
            }
            if start.elapsed() > WAIT {
                let log = b.events().await?;
                let status = (s.status, &s.pause_reason);
                return Err(format!("B never landed: {status:?} {:?} {log:?}", card(&s, "B")?).into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let log = b.events().await?;
        assert_eq!(retests_started(&log, &bc), 2, "{log:?}");
        let with_a: &[String] = &["A".to_owned()];
        assert_eq!(retests_of(&log, &bc), [(with_a, true)], "{log:?}");
        assert_eq!(invocations_of(&log, &bc), ran_before, "B's builder never ran again");
        assert_eq!(std::fs::read_to_string(&runs)?.lines().count(), 2);
        let passed = (log.iter()).position(|e| {
            matches!(e, SessionEvent::CardRetestFinished { card_id, outcome: RetestOutcome::Passed, .. } if card_id == &bc.id)
        });
        let merged: Vec<usize> = (log.iter().enumerate())
            .filter(|(_, e)| {
                matches!(e, SessionEvent::CardMerged { card_id, outcome: MergeOutcome::Merged { .. } } if card_id == &bc.id)
            })
            .map(|(i, _)| i)
            .collect();
        let passed = passed.ok_or("no pass")?;
        assert!(!merged.is_empty() && merged.iter().all(|m| *m > passed), "{log:?}");
        assert_eq!(card(&s, "B")?.retest, None);
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// W7-RETEST's one retry: A lands; B's re-test with A fails, B goes back to its builder and its
/// fix passes; C lands meanwhile. B's second approval re-tests it with C, which fails again, so
/// B waits in Blocked with the failure's sentence. A commit made by hand on B's branch there is
/// re-tested on the next pass, with no "try again" asked: it passes and B lands.
#[tokio::test]
async fn a_second_failed_retest_blocks_the_card_and_a_commit_by_hand_is_retested() -> TestResult {
    let check = "if test -f a.txt -a -f b.txt -a ! -f ok.txt || test -f b.txt -a -f c.txt -a ! -f hand.txt; then exit 1; fi";
    let cards = [
        ("A", "Also write a.txt."),
        ("B", "Also write b.txt."),
        ("C", "Also write c.txt."),
    ];
    let b = bench_checked(no_review, |_| {}, Some(check), &cards).await?;
    let outcome = async {
        let all = |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
        let (s, gates) = b.wait(false, all).await?;
        let (a, bc, c) = (
            card(&s, "A")?.clone(),
            card(&s, "B")?.clone(),
            card(&s, "C")?.clone(),
        );
        b.decide(
            gate_of(&gates, &a).ok_or("no gate A")?,
            GateDecision::Approve,
        )
        .await?;
        let (_, gates) = b.wait(false, done("A")).await?;
        let g1 = gate_of(&gates, &bc).ok_or("no gate B")?.clone();
        b.decide(&g1, GateDecision::Approve).await?;
        let again = |s: &Session, g: &[OpenGate]| {
            card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != g1.gate_id))
        };
        let (_, gates) = b.wait(false, again).await?;
        let g2 = gate_of(&gates, &bc).ok_or("no second gate B")?.clone();
        b.decide(
            gate_of(&gates, &c).ok_or("no gate C")?,
            GateDecision::Approve,
        )
        .await?;
        b.wait(false, done("C")).await?;
        b.decide(&g2, GateDecision::Approve).await?;
        let blocked = |s: &Session, _: &[OpenGate]| {
            card(s, "B").is_ok_and(|c| c.column == BoardColumn::Blocked)
        };
        let (s, _) = b.wait(false, blocked).await?;
        let log = b.events().await?;
        let (with_a, with_c): (&[String], &[String]) = (&["A".to_owned()], &["C".to_owned()]);
        assert_eq!(
            retests_of(&log, &bc),
            [(with_a, false), (with_c, false)],
            "{log:?}"
        );
        let last = moves(&log, &bc).pop().ok_or("no CardMoved")?;
        assert_eq!(last.2, Some(CardMoveReason::MergeBlocked), "{last:?}");
        let sentence = last.3.unwrap_or_default();
        assert!(sentence.contains('C'), "{sentence}");
        let shown = card(&s, "B")?.retest.as_ref().map(|r| r.state);
        assert_eq!(shown, Some(flow_contracts::CardRetestState::Failed));
        // A commit made by hand on B's branch, then a pass with nothing asked.
        let branch = card_branch_name(&s.id, "B").ok_or("no branch")?;
        let wt = worktree_of(&b.ws, &branch)?;
        std::fs::write(wt.join("hand.txt"), "hand\n")?;
        git(&wt, &["add", "-A"])?;
        git(&wt, &["commit", "-q", "-m", "By hand"])?;
        let WorkspaceLookup::Open(store) = b.d.state().workspaces.lookup(&b.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let runs = Arc::clone(&b.d.state().run_manager);
        let sid = flow_contracts::SessionId::new(b.sid.as_str());
        b.d.state().session_drivers.rebuild(store, runs, sid).await;
        let (s, _) = b.wait(false, done("B")).await?;
        let log = b.events().await?;
        assert_eq!(retests_started(&log, &bc), 3, "{log:?}");
        assert_eq!(retests_of(&log, &bc).last().map(|r| r.1), Some(true));
        let session = session_branch_name(&s.id);
        assert_eq!(
            git(&b.ws, &["show", &format!("{session}:hand.txt")])?,
            "hand"
        );
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// W7-RETEST with two cards approved in one batch (one review of the whole step): B is
/// re-tested with A, which landed just before it in the same merge; A, already in the session
/// branch when it then goes Done, has nothing left to land and is never re-tested nor brought
/// anything.
#[tokio::test]
async fn two_cards_approved_at_once_retest_only_the_one_that_lands_second() -> TestResult {
    let whole_review = |f: &mut Value| {
        if let Some(build) = f["turns"][2].as_object_mut() {
            build.remove("gate");
        }
        if let Some(review) = f["turns"][3].as_object_mut() {
            review.remove("step_mode");
            review.remove("gate");
        }
    };
    let cards = [("A", "Any."), ("B", "Any.")];
    let b = bench_checked(whole_review, |_| {}, Some("true"), &cards).await?;
    let outcome = async {
        let both =
            |s: &Session, _: &[OpenGate]| s.cards.iter().all(|c| c.column == BoardColumn::Done);
        let (s, _) = b.wait(false, both).await?;
        let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
        let log = b.events().await?;
        assert_eq!(retests_started(&log, &a), 0, "{log:?}");
        let with_a: &[String] = &["A".to_owned()];
        assert_eq!(retests_of(&log, &bc), [(with_a, true)], "{log:?}");
        let a_branch = card_branch_name(&s.id, "A").ok_or("no branch")?;
        assert_eq!(
            git(&b.ws, &["rev-list", "--merges", &a_branch])?,
            "",
            "nothing brought into A"
        );
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// A second conflict after the retry moves the card to Blocked (`merge_blocked`) with one
/// sentence naming the file and next steps; two more passes add no event; a person's send back
/// clears `conflict_retry_used` so a later conflict gets its retry again.
#[tokio::test]
async fn a_second_conflict_blocks_without_repeat_events_and_send_back_clears_retry() -> TestResult {
    let keep = format!("Write shared.txt with: from B. {KEEP_CONFLICT}");
    let (b, bc, g1) = conflict_bench(&keep).await?;
    let outcome = async {
        let after = |id: &flow_contracts::GateId| {
            let id = id.clone();
            move |s: &Session, g: &[OpenGate]| {
                card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != id))
            }
        };
        // 1st conflict -> retry -> g2 (mark set); person send back -> g3 (mark cleared).
        b.decide(&g1, GateDecision::Approve).await?;
        let (s, gates) = b.wait(false, after(&g1.gate_id)).await?;
        assert_eq!(card(&s, "B")?.conflict_retry_used, Some(true));
        let g2 = gate_of(&gates, &bc).ok_or("no g2")?.clone();
        b.decide(
            &g2,
            GateDecision::SendBack {
                note: NOTE.to_owned(),
            },
        )
        .await?;
        let (s, gates) = b.wait(false, after(&g2.gate_id)).await?;
        assert_eq!(card(&s, "B")?.conflict_retry_used, None);
        // Approving g3 gets its one retry again (g4); approving g4 conflicts again -> Blocked.
        let g3 = gate_of(&gates, &bc).ok_or("no g3")?.clone();
        b.decide(&g3, GateDecision::Approve).await?;
        let (s, gates) = b.wait(false, after(&g3.gate_id)).await?;
        assert_eq!(card(&s, "B")?.conflict_retry_used, Some(true));
        let g4 = gate_of(&gates, &bc).ok_or("no g4")?.clone();
        b.decide(&g4, GateDecision::Approve).await?;
        let blocked = |s: &Session, g: &[OpenGate]| {
            card(s, "B").is_ok_and(|c| c.column == BoardColumn::Blocked)
                && g.iter().any(|g| g.kind == GateKind::NodeHumanReview)
        };
        let (s, _) = b.wait(false, blocked).await?;
        let log = b.events().await?;
        let last_move = moves(&log, &bc).pop().ok_or("no CardMoved")?;
        assert_eq!(
            (last_move.0, last_move.1, last_move.2),
            (
                BoardColumn::HumanReview,
                BoardColumn::Blocked,
                Some(CardMoveReason::MergeBlocked),
            )
        );
        let sentence = last_move.3.ok_or("no merge_blocked sentence")?;
        assert!(
            sentence.contains("shared.txt")
                && sentence.contains("Backlog")
                && sentence.contains("try the merge again"),
            "{sentence}"
        );
        let (conflicts_before, events_before) = (conflict_events(&log, &bc).len(), log.len());
        assert_eq!(conflicts_before, 3);
        // Two more passes finding the same conflict add no event.
        let retry = format!("/api/sessions/{}/cards/{}/retry-merge", b.sid, bc.id);
        for _ in 0..2 {
            let after: Session =
                serde_json::from_value(send(&b.d, Method::POST, &retry, json!({})).await?)?;
            assert_eq!(card(&after, "B")?.column, BoardColumn::Blocked);
        }
        let log_after = b.events().await?;
        assert_eq!(conflict_events(&log_after, &bc).len(), conflicts_before);
        assert_eq!(log_after.len(), events_before);
        // Once the branch is fixed, the same retry-merge action merges it and moves it to Done.
        let branch = session_branch_name(&s.id);
        let card_branch = card_branch_name(&s.id, "B").ok_or("no card branch")?;
        let wt = git(&b.ws, &["worktree", "list", "--porcelain"])?
            .split("\n\n")
            .find(|blk| blk.contains(&card_branch))
            .and_then(|blk| blk.lines().find_map(|l| l.strip_prefix("worktree ")))
            .ok_or("no card worktree")?
            .to_owned();
        let wt = Path::new(&wt);
        let _ = git(wt, &["merge", "--no-commit", "--no-ff", &branch]);
        std::fs::write(wt.join("shared.txt"), "resolved by user\n")?;
        git(wt, &["add", "-A"])?;
        git(wt, &["commit", "-q", "-m", "resolve"])?;
        // The card is merged by this retry, or by a pass of the driver that came first (a held
        // merge is tried on every pass); the retry is then refused: nothing is blocked any more.
        match send(&b.d, Method::POST, &retry, json!({})).await {
            Err(e) if e.to_string().contains("not_blocked_by_merge") => {}
            retried => {
                let after: Session = serde_json::from_value(retried?)?;
                assert_eq!(card(&after, "B")?.column, BoardColumn::Done);
            }
        }
        let done =
            |s: &Session, _: &[OpenGate]| card(s, "B").is_ok_and(|c| c.column == BoardColumn::Done);
        b.wait(false, done).await?;
        let merged = (b.events().await?.iter())
            .filter(|e| matches!(e, SessionEvent::CardMerged { card_id, outcome: MergeOutcome::Merged { .. }, .. } if card_id == &bc.id))
            .count();
        assert_eq!(merged, 1);
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// Whole Review step keeps a person's gate at its review node (`NodeHumanReview`).
fn whole_review_node(f: &mut Value) {
    no_review(f);
    let nodes = f["agents"].as_array_mut().into_iter().flatten();
    for node in nodes.filter(|a| a["node_id"] == "agent-review-gate") {
        node["gate_role"] = json!("HumanReview");
    }
}

/// (a) Once every card feeding a whole review is already Done, sending back at that review
/// gate reaches no builder: the gate reports `sends_back: false`, the decision answers 409
/// with one plain sentence saying so, the review turn records that sentence, and the gate
/// stays open until approved.
#[tokio::test]
async fn a_send_back_at_a_whole_review_with_all_cards_done_says_so_and_stays_open() -> TestResult {
    let b = bench(whole_review_node, &[("A", "It works.")]).await?;
    let outcome = async {
        let waits = |s: &Session, g: &[OpenGate]| {
            card(s, "A")
                .is_ok_and(|c| c.column == BoardColumn::HumanReview && gate_of(g, c).is_some())
        };
        let (s, gates) = b.wait(false, waits).await?;
        let a = card(&s, "A")?.clone();
        b.decide(
            gate_of(&gates, &a).ok_or("no gate A")?,
            GateDecision::Approve,
        )
        .await?;
        let review_open = |s: &Session, g: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
                && g.iter().any(|g| g.kind == GateKind::NodeHumanReview)
        };
        let (_, gates) = b.wait(false, review_open).await?;
        let review = gates
            .iter()
            .find(|g| g.kind == GateKind::NodeHumanReview)
            .ok_or("no review gate")?
            .clone();
        assert_eq!(review.sends_back, Some(false));
        let uri = format!("/api/sessions/{}/gates/{}/decide", b.sid, review.gate_id);
        let body = json!({
            "expected_version": review.version,
            "decision": GateDecision::SendBack { note: NOTE.to_owned() }
        });
        let (status, resp) = send_raw(&b.d, Method::POST, &uri, body).await?;
        assert_eq!(status, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["reason"], json!("wrong_kind"));
        let msg = resp["error"].as_str().ok_or("no error sentence")?;
        assert!(
            msg.contains("Done") && msg.contains("reaches no builder"),
            "{msg}"
        );
        let s: Session = serde_json::from_value(
            send(
                &b.d,
                Method::GET,
                &format!("/api/sessions/{}", b.sid),
                Value::Null,
            )
            .await?,
        )?;
        let review_turn = s
            .turns
            .iter()
            .find(|t| Some(&t.id) == review.turn_id.as_ref())
            .ok_or("no review turn")?;
        assert!(
            review_turn.activity.iter().any(|a| a.text == msg),
            "{:?}",
            review_turn.activity
        );
        // Gate stays open; approving it finishes the session.
        b.decide(&review, GateDecision::Approve).await?;
        let done = |s: &Session, _: &[OpenGate]| s.status == SessionStatus::Completed;
        b.wait(false, done).await?;
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// (b) A whole review whose agent hands in a rejecting verdict moves each covered card from
/// Human review to In progress with the review's finding as the comment, so the card works in
/// In progress (and Checking in QA) during the next round rather than sitting in Human review.
#[tokio::test]
async fn a_rejecting_whole_review_verdict_moves_its_cards_from_human_review_to_in_progress()
-> TestResult {
    let rejecting_whole = |f: &mut Value| {
        if let Some(build) = f["turns"][2].as_object_mut() {
            build.remove("gate");
        }
        if let Some(review) = f["turns"][3].as_object_mut() {
            review.insert("output_kind".to_owned(), json!("Verdict"));
            review.remove("step_mode");
            review.remove("gate");
        }
        let prompt = format!(
            "Review the cards. {REJECT_ALWAYS} Start with the bare word approved or rejected."
        );
        for node in f["agents"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter(|a| a["node_id"] == "agent-review-gate")
        {
            node["gate_role"] = Value::Null;
            node["overrides"]["main_prompt"] = json!(prompt);
        }
    };
    let b = bench_with(
        rejecting_whole,
        |req| {
            req["max_rounds"] = json!(2);
        },
        &[("A", "It works.")],
    )
    .await?;
    let outcome = async {
        let stopped = |s: &Session, _: &[OpenGate]| s.status == SessionStatus::StoppedAtLimit;
        let (s, _) = b.wait(false, stopped).await?;
        let a = card(&s, "A")?;
        assert_eq!(a.sent_back_count, 2);
        let log = b.events().await?;
        let a_moves = moves(&log, a);
        let sent_backs: Vec<_> = a_moves
            .iter()
            .filter(|m| m.2 == Some(CardMoveReason::SentBack))
            .collect();
        assert_eq!(sent_backs.len(), 2, "{a_moves:?}");
        for m in sent_backs {
            assert_eq!(
                (m.0, m.1),
                (BoardColumn::HumanReview, BoardColumn::InProgress)
            );
            assert_eq!(m.3.as_deref(), Some(QA_FINDING));
        }
        // Round 2 actually moved InProgress -> ToTest (Checking), proving A was in InProgress
        // during round 2's rework instead of sitting in HumanReview.
        let checks = a_moves
            .iter()
            .filter(|m| {
                (m.0, m.1, m.2)
                    == (
                        BoardColumn::InProgress,
                        BoardColumn::ToTest,
                        Some(CardMoveReason::Checking),
                    )
            })
            .count();
        assert_eq!(checks, 2, "{a_moves:?}");
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// (c) With YOLO approving card gates, a card whose gated step's own checker rejects is never
/// approved by YOLO even though its earlier loop passed: YOLO sends it back once with the
/// checker's finding as the note (if the 2nd check approves, YOLO approves it), and a second
/// rejection leaves the gate open for the person with the card flagged.
#[tokio::test]
async fn yolo_sends_back_once_on_gated_checker_rejection_then_leaves_gate_open_flagged()
-> TestResult {
    let gated_check = |f: &mut Value| {
        no_review(f);
        if let Some(build) = f["turns"][2].as_object_mut() {
            build.remove("gate");
        }
        for (i, turn) in (f["turns"].as_array_mut().into_iter().flatten())
            .enumerate()
            .skip(3)
        {
            turn["order_index"] = json!(i + 2);
        }
        let check = json!({"id": "turn_3b_check", "order_index": 4, "title": "3b Card check",
            "description": "QA checks each card once more", "output_name": "card_check",
            "output_kind": "Verdict", "step_mode": "per_card_loop", "gate": {"kind": "approve_card"}});
        let prompt = "Check the card once more. Start with the bare word approved or rejected.";
        let checker = json!({"node_id": "agent-qa-card", "label": "QA", "agent_id": "agt_starter_qa",
            "output_kind": "Verdict", "overrides": {"main_prompt": prompt}, "turn_id": "turn_3b_check",
            "round_id": null, "parent_loop_id": null, "gate_role": null, "output_globs": [],
            "position": {"x": 1540, "y": 520}});
        if let Some(turns) = f["turns"].as_array_mut() {
            turns.insert(3, check);
        }
        if let Some(agents) = f["agents"].as_array_mut() {
            agents.push(checker);
        }
    };
    let b = bench_with(
        gated_check,
        |req| {
            req["yolo_enabled"] = json!(true);
            req["yolo"] = json!({"auto_resolve_gates": ["approve_card"]});
        },
        &[],
    )
    .await?;
    // In `turn_3b_check` only, inject `REJECT_ALWAYS` for R always and for A only until YOLO's
    // send-back note (`QA_FINDING`) reaches its prompt (handles both claude stdin and codex args).
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    for binary in ["claude", "codex"] {
        let script = format!(
            "#!/bin/sh\ninput=$(cat)\nf=$(mktemp '{}/p.XXXXXX')\nprintf '%s\\n%s' \"$*\" \"$input\" > \"$f\"\n\
             full=\"$* $input\"\nextra=\"\"\n\
             case \"$full\" in *'Check the card once more.'*) \
               case \"$full\" in *'ALWAYS_AT_CHECK'*) extra=\" {REJECT_ALWAYS}\" ;; esac\n\
               case \"$full\" in *'ONCE_AT_CHECK'*) \
                 case \"$full\" in *'{QA_FINDING}'*) ;; *) extra=\" {REJECT_ALWAYS}\" ;; esac ;; \
               esac ;; \
             esac\n\
             if [ -n \"$extra\" ]; then\n\
               printf '%s%s' \"$input\" \"$extra\" | exec node '{}' \"$@\" \"$extra\"\n\
             else\n\
               printf '%s' \"$input\" | exec node '{}' \"$@\"\n\
             fi\n",
            b.root.join("prompts").display(),
            fake.display(),
            fake.display()
        );
        std::fs::write(b.root.join("bin").join(binary), script)?;
        std::fs::set_permissions(
            b.root.join("bin").join(binary),
            std::fs::Permissions::from_mode(0o755),
        )?;
    }
    for (code, criteria) in [
        ("A", "It works. ONCE_AT_CHECK"),
        ("R", "It works. ALWAYS_AT_CHECK"),
    ] {
        let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
            "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"], "depends_on_codes": []});
        send(
            &b.d,
            Method::POST,
            &format!("/api/sessions/{}/cards", b.sid),
            card,
        )
        .await?;
    }
    let outcome = async {
        // A: 1st reject -> YOLO sends back once -> 2nd approve -> YOLO approves to Done.
        // R: 1st reject -> YOLO sends back once -> 2nd reject -> gate held open + flagged.
        let settled = |s: &Session, g: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
                && card(s, "R").is_ok_and(|c| {
                    c.qa_not_passed_flag == Some(true)
                        && c.sent_back_count == 1
                        && gate_of(g, c).is_some()
                })
        };
        let (s, gates) = b.wait(false, settled).await?;
        let a = card(&s, "A")?;
        assert_eq!(
            (a.column, a.auto_approved, a.sent_back_count),
            (BoardColumn::Done, Some(true), 1)
        );
        let r = card(&s, "R")?;
        assert_eq!(
            (
                r.column,
                r.auto_approved,
                r.qa_not_passed_flag,
                r.sent_back_count
            ),
            (BoardColumn::HumanReview, None, Some(true), 1)
        );
        assert!(gate_of(&gates, r).is_some());
        let log = b.events().await?;
        for c in [a, r] {
            let sent_backs: Vec<_> = moves(&log, c)
                .into_iter()
                .filter(|m| m.2 == Some(CardMoveReason::SentBack))
                .collect();
            assert_eq!(sent_backs.len(), 1, "{}: {sent_backs:?}", c.code);
            assert_eq!(sent_backs[0].3.as_deref(), Some(QA_FINDING));
        }
        // The checker's finding reached the developer's rework prompt.
        let reached_dev = std::fs::read_dir(b.root.join("prompts"))?.any(|entry| {
            entry.is_ok_and(|e| {
                std::fs::read_to_string(e.path())
                    .is_ok_and(|t| !t.contains("You are the QA reviewer") && t.contains(QA_FINDING))
            })
        });
        assert!(
            reached_dev,
            "checker finding never reached developer prompt"
        );
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// (d) A send back whose first rerun unit ends at once before `card_starts` could see it live
/// still logs the `sent_back` move, increments `sent_back_count`, and records the reviewed
/// branch head in the same write.
#[tokio::test]
async fn a_send_back_whose_first_rerun_unit_ends_at_once_is_still_counted_and_logged() -> TestResult
{
    let b = bench(no_review, &[("A", "It works.")]).await?;
    let outcome = async {
        let waits = |s: &Session, g: &[OpenGate]| {
            card(s, "A")
                .is_ok_and(|c| c.column == BoardColumn::HumanReview && gate_of(g, c).is_some())
        };
        let (s, gates) = b.wait(false, waits).await?;
        let a = card(&s, "A")?.clone();
        let g1 = gate_of(&gates, &a).ok_or("no gate A")?.clone();
        let card_branch = card_branch_name(&s.id, "A").ok_or("no card branch")?;
        let head_before = git(&b.ws, &["rev-parse", &card_branch])?;
        // Replace A's card worktree with a plain file so the rerun's `branch_base` fails at
        // once inside `start_run` without ever entering `self.live`.
        let wt = git(&b.ws, &["worktree", "list", "--porcelain"])?
            .split("\n\n")
            .find(|blk| blk.contains(&card_branch))
            .and_then(|blk| blk.lines().find_map(|l| l.strip_prefix("worktree ")))
            .ok_or("no card worktree")?
            .to_owned();
        std::fs::remove_dir_all(&wt)?;
        std::fs::write(&wt, "not a directory")?;
        b.decide(
            &g1,
            GateDecision::SendBack {
                note: NOTE.to_owned(),
            },
        )
        .await?;
        let blocked = |s: &Session, _: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Blocked)
        };
        let (s, _) = b.wait(false, blocked).await?;
        let a_now = card(&s, "A")?;
        assert_eq!(a_now.sent_back_count, 1);
        let reviewed_heads: Vec<&str> = a_now
            .folder_commits
            .iter()
            .flatten()
            .filter_map(|e| e.reviewed_sha.as_deref())
            .collect();
        assert_eq!(reviewed_heads, [head_before.as_str()]);
        let log = b.events().await?;
        let a_moves = moves(&log, a_now);
        let sent_at = a_moves
            .iter()
            .position(|m| {
                (m.0, m.1, m.2, m.3.as_deref())
                    == (
                        BoardColumn::HumanReview,
                        BoardColumn::InProgress,
                        Some(CardMoveReason::SentBack),
                        Some(NOTE),
                    )
            })
            .ok_or(format!("missing SentBack move: {a_moves:?}"))?;
        let failed_at = a_moves
            .iter()
            .position(|m| m.2 == Some(CardMoveReason::Failed))
            .ok_or(format!("missing Failed move: {a_moves:?}"))?;
        assert!(sent_at < failed_at, "{a_moves:?}");
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// (e) A send back at a per-card review node moves the card with `sent_back` only: never
/// Blocked as `failed` first, and never with the error sentence "Its agent's run ended with
/// an error."
#[tokio::test]
async fn a_send_back_at_a_review_node_moves_only_with_sent_back_never_failed() -> TestResult {
    let per_card_review_node = |f: &mut Value| {
        if let Some(review) = f["turns"][3].as_object_mut() {
            review.remove("gate");
        }
        for node in f["agents"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter(|a| a["node_id"] == "agent-review-gate")
        {
            node["gate_role"] = json!("HumanReview");
        }
    };
    let b = bench(per_card_review_node, &[("A", "It works.")]).await?;
    let outcome = async {
        // Approve turn_3_impl's card gate so A stays in HumanReview and enters turn_3b_node_review.
        let impl_gate = |s: &Session, g: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| {
                g.iter()
                    .any(|g| g.kind == GateKind::ApproveCard && g.card_id.as_ref() == Some(&c.id))
            })
        };
        let (s, gates) = b.wait(false, impl_gate).await?;
        let a = card(&s, "A")?.clone();
        let g1 = gate_of(&gates, &a).ok_or("no impl gate")?.clone();
        b.decide(&g1, GateDecision::Approve).await?;
        let node_gate = |_: &Session, g: &[OpenGate]| {
            g.iter()
                .any(|g| g.kind == GateKind::NodeHumanReview && g.card_id.as_ref() == Some(&a.id))
        };
        let (_, gates) = b.wait(false, node_gate).await?;
        let g2 = gates
            .iter()
            .find(|g| g.kind == GateKind::NodeHumanReview && g.card_id.as_ref() == Some(&a.id))
            .ok_or("no node review gate")?
            .clone();
        b.decide(
            &g2,
            GateDecision::SendBack {
                note: NOTE.to_owned(),
            },
        )
        .await?;
        let reopened = |_: &Session, g: &[OpenGate]| {
            g.iter().any(|g| {
                g.kind == GateKind::NodeHumanReview
                    && g.card_id.as_ref() == Some(&a.id)
                    && g.gate_id != g2.gate_id
            })
        };
        let (s, _) = b.wait(false, reopened).await?;
        let a_now = card(&s, "A")?;
        assert_eq!(a_now.sent_back_count, 1);
        let log = b.events().await?;
        let a_moves = moves(&log, a_now);
        assert!(
            !a_moves
                .iter()
                .any(|m| m.1 == BoardColumn::Blocked || m.2 == Some(CardMoveReason::Failed)),
            "unexpected failure move: {a_moves:?}"
        );
        assert!(
            !a_moves.iter().any(|m| m
                .3
                .as_deref()
                .is_some_and(|t| t.contains("ended with an error"))),
            "unexpected error sentence: {a_moves:?}"
        );
        assert!(
            a_moves.iter().any(|m| {
                (m.0, m.1, m.2, m.3.as_deref())
                    == (
                        BoardColumn::HumanReview,
                        BoardColumn::InProgress,
                        Some(CardMoveReason::SentBack),
                        Some(NOTE),
                    )
            }),
            "missing SentBack move: {a_moves:?}"
        );
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

async fn forbid_work_files_and_add_card(b: &Bench) -> TestResult {
    let s: Session = serde_json::from_value(
        send(
            &b.d,
            Method::GET,
            &format!("/api/sessions/{}", b.sid),
            Value::Null,
        )
        .await?,
    )?;
    let pid = s.project_id.ok_or("no project id")?;
    send(
        &b.d,
        Method::PATCH,
        &format!("/api/projects/{pid}"),
        json!({"settings": {"clean_code_patterns": ["work/*.md"]}}),
    )
    .await?;
    let card = json!({"code": "A", "title": "Card A", "brief": "Written by the person.",
        "acceptance_criteria": "It works.", "column": "Backlog", "tags": ["backend"], "depends_on_codes": []});
    send(
        &b.d,
        Method::POST,
        &format!("/api/sessions/{}/cards", b.sid),
        card,
    )
    .await?;
    Ok(())
}

/// With YOLO on, a card whose agent commits a forbidden file every time is sent back to fix
/// once and moves to Blocked on the second refusal: its builder runs twice and no more.
#[tokio::test]
async fn forbidden_file_with_yolo_reworks_once_then_blocks_with_two_builder_runs() -> TestResult {
    let b = bench_with(
        no_review,
        |req| {
            req["yolo_enabled"] = json!(true);
            req["yolo"] = json!({"auto_resolve_gates": ["approve_card"]});
        },
        &[],
    )
    .await?;
    let outcome = async {
        forbid_work_files_and_add_card(&b).await?;
        let blocked = |s: &Session, _: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Blocked)
        };
        let (s, _) = b.wait(false, blocked).await?;
        let start = Instant::now();
        while b.d.state().session_drivers.driving(&s.id) {
            assert!(start.elapsed() < WAIT, "driver never settled after Blocked");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let a = card(&s, "A")?;
        assert_eq!(a.conflict_retry_used, Some(true));
        let WorkspaceLookup::Open(store) = b.d.state().workspaces.lookup(&b.ws).await? else {
            return Err("workspace store not open".into());
        };
        let cps = store.db().list_checkpoints(&s.id).await?;
        let card_runs = cps
            .iter()
            .filter(|c| c.card_id.as_ref() == Some(&a.id))
            .count();
        assert_eq!(card_runs, 2, "{cps:?}");
        let builder_prompts = std::fs::read_dir(b.root.join("prompts"))?
            .filter_map(Result::ok)
            .filter(|e| {
                std::fs::read_to_string(e.path())
                    .is_ok_and(|t| !t.contains("You are the QA reviewer") && t.contains("Card A"))
            })
            .count();
        assert_eq!(builder_prompts, 2);
        let a_moves = moves(&b.events().await?, a);
        let fixes: Vec<_> = a_moves
            .iter()
            .filter(|m| m.2 == Some(CardMoveReason::SentBackToFix))
            .collect();
        assert_eq!(fixes.len(), 1, "{a_moves:?}");
        assert!(
            fixes[0].3.as_deref().is_some_and(|t| t.contains("work/")),
            "{fixes:?}"
        );
        let last = a_moves.last().ok_or("no moves")?;
        assert_eq!(
            (last.0, last.1, last.2),
            (
                BoardColumn::HumanReview,
                BoardColumn::Blocked,
                Some(CardMoveReason::MergeBlocked)
            )
        );
        assert!(
            last.3.as_deref().is_some_and(|t| t.contains("work/")),
            "{last:?}"
        );
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// Without YOLO, a forbidden-file merge refusal sets `conflict_retry_used`, a person's send
/// back clears it so the next approval gets one rework again, and the refusal after that blocks.
#[tokio::test]
async fn forbidden_file_without_yolo_reworks_once_and_person_send_back_clears_mark() -> TestResult {
    let b = bench(no_review, &[]).await?;
    let outcome = async {
        forbid_work_files_and_add_card(&b).await?;
        let after = |prev: Option<flow_contracts::GateId>| {
            move |s: &Session, g: &[OpenGate]| {
                card(s, "A").is_ok_and(|c| {
                    gate_of(g, c).is_some_and(|open| Some(&open.gate_id) != prev.as_ref())
                })
            }
        };
        let (s, gates) = b.wait(false, after(None)).await?;
        let a = card(&s, "A")?.clone();
        assert_eq!(a.conflict_retry_used, None);
        let g1 = gate_of(&gates, &a).ok_or("no g1")?.clone();
        b.decide(&g1, GateDecision::Approve).await?;
        let (s, gates) = b.wait(false, after(Some(g1.gate_id))).await?;
        assert_eq!(card(&s, "A")?.conflict_retry_used, Some(true));
        let g2 = gate_of(&gates, &a).ok_or("no g2")?.clone();
        b.decide(
            &g2,
            GateDecision::SendBack {
                note: NOTE.to_owned(),
            },
        )
        .await?;
        let (s, gates) = b.wait(false, after(Some(g2.gate_id))).await?;
        assert_eq!(card(&s, "A")?.conflict_retry_used, None);
        let g3 = gate_of(&gates, &a).ok_or("no g3")?.clone();
        b.decide(&g3, GateDecision::Approve).await?;
        let (s, gates) = b.wait(false, after(Some(g3.gate_id))).await?;
        assert_eq!(card(&s, "A")?.conflict_retry_used, Some(true));
        let g4 = gate_of(&gates, &a).ok_or("no g4")?.clone();
        b.decide(&g4, GateDecision::Approve).await?;
        let blocked = |s: &Session, _: &[OpenGate]| {
            card(s, "A").is_ok_and(|c| c.column == BoardColumn::Blocked)
        };
        let (s, _) = b.wait(false, blocked).await?;
        let last = moves(&b.events().await?, card(&s, "A")?)
            .pop()
            .ok_or("no moves")?;
        assert_eq!(last.2, Some(CardMoveReason::MergeBlocked));
        assert!(
            last.3.as_deref().is_some_and(|t| t.contains("work/")),
            "{last:?}"
        );
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// Returning a waiting card to the Backlog closes its gate in the same write with a closing
/// note, drops it from Needs you, refuses decisions on it with 409, and in the next round opens
/// a single new gate whose approval merges the card.
#[tokio::test]
async fn returning_a_waiting_card_closes_its_gate_and_next_round_opens_one_gate_that_merges()
-> TestResult {
    let b = bench_with(
        no_review,
        |req| {
            req["max_rounds"] = json!(2);
        },
        &[("A", "It works.")],
    )
    .await?;
    let outcome = async {
        let waits = |s: &Session, g: &[OpenGate]| {
            card(s, "A")
                .is_ok_and(|c| c.column == BoardColumn::HumanReview && gate_of(g, c).is_some())
        };
        let (s, gates) = b.wait(false, waits).await?;
        let a = card(&s, "A")?.clone();
        let g1 = gate_of(&gates, &a).ok_or("no g1")?.clone();
        let attn_before = send(&b.d, Method::GET, "/api/attention", Value::Null).await?;
        assert!(
            attn_before["items"].as_array().is_some_and(|list| list
                .iter()
                .any(|i| i["gate"]["gate_id"] == g1.gate_id.as_str())),
            "{attn_before}"
        );
        let returned: Session = serde_json::from_value(
            send(
                &b.d,
                Method::POST,
                &format!("/api/sessions/{}/cards/{}/return", b.sid, a.id),
                json!({}),
            )
            .await?,
        )?;
        assert_eq!(card(&returned, "A")?.column, BoardColumn::Backlog);
        assert_ne!(returned.status, SessionStatus::NeedsYou);
        let WorkspaceLookup::Open(store) = b.d.state().workspaces.lookup(&b.ws).await? else {
            return Err("workspace store not open".into());
        };
        let (stored_g1, is_open) = store
            .db()
            .list_gates(Some(&returned.id))
            .await?
            .into_iter()
            .find(|(g, _)| g.gate_id == g1.gate_id)
            .ok_or("missing g1 row")?;
        assert!(!is_open);
        assert_eq!(
            stored_g1.closed_note.as_deref(),
            Some("Closed: its card left Human Review")
        );
        let attn_after = send(&b.d, Method::GET, "/api/attention", Value::Null).await?;
        assert!(
            attn_after["items"].as_array().is_some_and(|list| !list
                .iter()
                .any(|i| i["gate"]["gate_id"] == g1.gate_id.as_str())),
            "{attn_after}"
        );
        let decide_uri = format!("/api/sessions/{}/gates/{}/decide", b.sid, g1.gate_id);
        let (st, resp) = send_raw(
            &b.d,
            Method::POST,
            &decide_uri,
            json!({"expected_version": g1.version, "decision": GateDecision::Approve}),
        )
        .await?;
        assert_eq!(st, StatusCode::CONFLICT, "{resp}");
        assert_eq!(resp["reason"], json!("closed"));

        let next_round = |s: &Session, g: &[OpenGate]| {
            s.current_round == 2 && card(s, "A").is_ok_and(|c| gate_of(g, c).is_some())
        };
        let (_, open2) = b.wait(false, next_round).await?;
        assert_eq!(open2.len(), 1, "{open2:?}");
        assert_ne!(open2[0].gate_id, g1.gate_id);
        b.decide(&open2[0], GateDecision::Approve).await?;
        let done =
            |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
        let (s_done, _) = b.wait(false, done).await?;
        let commit = (b.events().await?.into_iter())
            .find_map(|e| {
                let SessionEvent::CardMerged {
                    card_id,
                    outcome: MergeOutcome::Merged { commit },
                } = e
                else {
                    return None;
                };
                (card_id == a.id).then_some(commit)
            })
            .ok_or("no CardMerged")?;
        git(
            &b.ws,
            &[
                "merge-base",
                "--is-ancestor",
                &commit,
                &session_branch_name(&s_done.id),
            ],
        )?;
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// After a non-conflict merge refusal sends the card back to fix, restarting the daemon gives
/// the stored refusal reason to the rebuilt driver's rework prompt.
#[tokio::test]
async fn rework_reason_after_non_conflict_refusal_survives_a_restart() -> TestResult {
    let b = bench(no_review, &[]).await?;
    forbid_work_files_and_add_card(&b).await?;
    let waits = |s: &Session, g: &[OpenGate]| card(s, "A").is_ok_and(|c| gate_of(g, c).is_some());
    let (s, gates) = b.wait(false, waits).await?;
    let a = card(&s, "A")?.clone();
    let g1 = gate_of(&gates, &a).ok_or("no g1")?.clone();
    let prompts = b.root.join("prompts");
    for entry in std::fs::read_dir(&prompts)? {
        std::fs::remove_file(entry?.path())?;
    }
    let hold = b.root.join("hold");
    std::fs::write(&hold, "")?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    for binary in ["claude", "codex"] {
        let script = format!(
            "#!/bin/sh\nwhile [ -f '{}' ]; do sleep 0.02; done\n\
             input=$(cat)\nf=$(mktemp '{}/p.XXXXXX')\nprintf '%s\\n%s' \"$*\" \"$input\" > \"$f\"\n\
             printf '%s' \"$input\" | exec node '{}' \"$@\"\n",
            hold.display(),
            prompts.display(),
            fake.display()
        );
        let target = b.root.join("bin").join(binary);
        std::fs::write(&target, script)?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    }
    b.decide(&g1, GateDecision::Approve).await?;
    b.wait(true, |s, _| {
        card(s, "A").is_ok_and(|c| {
            c.column == BoardColumn::InProgress && c.conflict_retry_used == Some(true)
        })
    })
    .await?;
    send(
        &b.d,
        Method::POST,
        &format!("/api/sessions/{}/stop-now", b.sid),
        json!({}),
    )
    .await?;
    b.wait(true, |s, _| s.status == SessionStatus::Paused)
        .await?;
    let Bench {
        _tmp,
        root,
        ws: _,
        d,
        sid,
    } = b;
    d.shutdown().await;
    assert_eq!(std::fs::read_dir(&prompts)?.count(), 0);
    std::fs::remove_file(&hold)?;

    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d2 = flow_daemon::start_daemon_with_detector(
        support::accepted(config),
        Arc::new(FakeTeam(root.join("bin"))),
    )
    .await?;
    let outcome = async {
        send(
            &d2,
            Method::POST,
            &format!("/api/sessions/{sid}/resume"),
            json!({}),
        )
        .await?;
        let start = Instant::now();
        loop {
            let s: Session = serde_json::from_value(
                send(
                    &d2,
                    Method::GET,
                    &format!("/api/sessions/{sid}"),
                    Value::Null,
                )
                .await?,
            )?;
            if card(&s, "A").is_ok_and(|c| c.column == BoardColumn::HumanReview) {
                break;
            }
            assert!(
                start.elapsed() < WAIT,
                "rework never finished: {:?}",
                s.cards
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let carried = std::fs::read_dir(&prompts)?.any(|entry| {
            entry.is_ok_and(|e| {
                std::fs::read_to_string(e.path()).is_ok_and(|t| {
                    !t.contains("You are the QA reviewer")
                        && t.contains("A was not merged into")
                        && t.contains("work/")
                })
            })
        });
        assert!(carried, "restarted rework prompt lacked refusal reason");
        Ok(())
    }
    .await;
    d2.shutdown().await;
    drop(_tmp);
    outcome
}

/// A card whose branch is already merged into the session branch (as after a stop between the
/// merge and the move) goes Done on approval with no second merge commit.
#[tokio::test]
async fn approving_a_card_already_merged_into_session_branch_goes_done_without_second_commit()
-> TestResult {
    let b = bench(no_review, &[("A", "It works.")]).await?;
    let outcome = async {
        let waits = |s: &Session, g: &[OpenGate]| {
            card(s, "A")
                .is_ok_and(|c| c.column == BoardColumn::HumanReview && gate_of(g, c).is_some())
        };
        let (s, gates) = b.wait(false, waits).await?;
        let a = card(&s, "A")?.clone();
        let g1 = gate_of(&gates, &a).ok_or("no g1")?.clone();
        let session_branch = session_branch_name(&s.id);
        let card_branch = card_branch_name(&s.id, "A").ok_or("no card branch")?;
        let premerge = b.root.join("premerge");
        let premerge_str = premerge.display().to_string();
        git(
            &b.ws,
            &["worktree", "add", "-q", &premerge_str, &session_branch],
        )?;
        git(
            &premerge,
            &[
                "merge",
                "--no-ff",
                "-q",
                "-m",
                "Merge A: Card A",
                &card_branch,
            ],
        )?;
        let pre_commit = git(&premerge, &["rev-parse", "HEAD"])?;
        git(&b.ws, &["worktree", "remove", "--force", &premerge_str])?;
        let count_before = git(
            &b.ws,
            &["rev-list", "--count", "--first-parent", &session_branch],
        )?;

        b.decide(&g1, GateDecision::Approve).await?;
        let done =
            |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
        b.wait(false, done).await?;
        assert_eq!(git(&b.ws, &["rev-parse", &session_branch])?, pre_commit);
        assert_eq!(
            git(
                &b.ws,
                &["rev-list", "--count", "--first-parent", &session_branch]
            )?,
            count_before
        );
        let merges: Vec<String> = b
            .events()
            .await?
            .into_iter()
            .filter_map(|e| {
                let SessionEvent::CardMerged {
                    card_id,
                    outcome: MergeOutcome::Merged { commit },
                } = e
                else {
                    return None;
                };
                (card_id == a.id).then_some(commit)
            })
            .collect();
        assert_eq!(merges, [pre_commit]);
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// A spec revision of a session linked to a spec (AUDIT-RISKY-2): refused (409
/// `session_running`, nothing changed, no spec version written) while one card's CLI runs,
/// also once another card waits at its gate and the session reads `NeedsYou`; taken once
/// nothing runs and the card waits only at its gate.
#[tokio::test]
async fn a_spec_revision_is_refused_while_a_card_runs_and_another_waits_at_its_gate() -> TestResult
{
    let b = bench(no_review, &[]).await?;
    let outcome = async {
        let (bin, prompts) = (b.root.join("bin"), b.root.join("prompts"));
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
        let (hold_a, hold_b) = (b.root.join("hold_a"), b.root.join("hold_b"));
        std::fs::write(&hold_a, "")?;
        std::fs::write(&hold_b, "")?;
        // The run of a card whose criteria name SLOW-A-1 (SLOW-B-2) waits while hold_a (hold_b)
        // is there; a prompt naming both (a review of the round) does not.
        for binary in ["claude", "codex"] {
            let script = format!(
                "#!/bin/sh\ninput=$(cat)\nf=$(mktemp '{p}/p.XXXXXX')\nprintf '%s\\n%s' \"$*\" \"$input\" > \"$f\"\n\
                 case \"$*$input\" in\n\
                 *SLOW-A-1*SLOW-B-2*|*SLOW-B-2*SLOW-A-1*) ;;\n\
                 *SLOW-A-1*) n=0; while [ -f '{a}' ] && [ $n -lt 700 ]; do sleep 0.1; n=$((n+1)); done ;;\n\
                 *SLOW-B-2*) n=0; while [ -f '{hb}' ] && [ $n -lt 700 ]; do sleep 0.1; n=$((n+1)); done ;;\n\
                 esac\n\
                 printf '%s' \"$input\" | exec node '{fake}' \"$@\"\n",
                p = prompts.display(),
                a = hold_a.display(),
                hb = hold_b.display(),
                fake = fake.display()
            );
            let tmp = bin.join(format!("{binary}.new"));
            std::fs::write(&tmp, script)?;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&tmp, bin.join(binary))?;
        }
        let first = format!("/api/sessions/{}", b.sid);
        let first: Session =
            serde_json::from_value(send(&b.d, Method::GET, &first, Value::Null).await?)?;
        let pid = first.project_id.clone().ok_or("no project")?;
        let spec = json!({"title": "Spec", "markdown_body": "# v1\n"});
        let spec = send(&b.d, Method::POST, &format!("/api/projects/{pid}/specs"), spec).await?;
        let spec_id = spec["spec"]["id"].as_str().ok_or("no spec id")?.to_owned();
        let req = json!({"project_id": pid, "flow_id": "flw_team_copy", "title": "Linked",
            "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user",
            "delivery_policy": "AfterEachCard", "spec_id": spec_id});
        let sid = send(&b.d, Method::POST, "/api/sessions", req).await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        for (code, criteria, deps, author) in [
            ("A", "It works. SLOW-A-1", json!([]), "User"),
            ("B", "It works. SLOW-B-2", json!([]), "User"),
            ("C", "It works.", json!(["B"]), "Product Manager"),
        ] {
            let card = json!({"code": code, "title": format!("Card {code}"), "brief": "A card.",
                "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"],
                "depends_on_codes": deps, "author_name": author});
            send(&b.d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
        }
        let uri = format!("/api/sessions/{sid}");
        let read = || async {
            let s: Session =
                serde_json::from_value(send(&b.d, Method::GET, &uri, Value::Null).await?)?;
            let WorkspaceLookup::Open(store) = b.d.state().workspaces.lookup(&b.ws).await? else {
                return Err::<_, Box<dyn std::error::Error>>("store".into());
            };
            let gates = store.db().list_gates(Some(&s.id)).await?;
            let open: Vec<OpenGate> =
                (gates.into_iter()).filter_map(|(g, o)| o.then_some(g)).collect();
            Ok((s, open))
        };
        let spec_uri = format!("/api/specs/{spec_id}");
        let versions = async || -> TestResult<usize> {
            let spec = send(&b.d, Method::GET, &spec_uri, Value::Null).await?;
            Ok(spec["versions"].as_array().map_or(0, Vec::len))
        };
        let col = |s: &Session, code: &str| s.cards.iter().find(|c| c.code == code).map(|c| c.column);
        let at_work =
            |c: Option<BoardColumn>| matches!(c, Some(BoardColumn::InProgress | BoardColumn::ToTest));
        let shape = |s: &Session| {
            let cards: Vec<_> = s.cards.iter().map(|c| (c.code.clone(), c.column)).collect();
            let turns: Vec<_> = s.turns.iter().map(|t| (t.title.clone(), t.status)).collect();
            (cards, turns, s.spec_version)
        };
        let revise = json!({"markdown_body": "# v2\n", "reset_cards": true});
        let rev = format!("{uri}/spec/revise");
        let stored = versions().await?;
        let refused = async |s: &Session| -> TestResult {
            let (st, body) = send_raw(&b.d, Method::POST, &rev, revise.clone()).await?;
            assert_eq!(st, StatusCode::CONFLICT, "{:?}: {body}", s.status);
            assert_eq!(body["fields"][0]["code"], "session_running", "{body}");
            let (after, _) = read().await?;
            assert_eq!(shape(&after).0, shape(s).0, "the cards stay as they were");
            assert_eq!(after.spec_version, s.spec_version);
            assert_eq!(versions().await?, stored, "no spec version is written");
            Ok(())
        };
        // Both cards at work.
        let start = Instant::now();
        let s = loop {
            let (s, _) = read().await?;
            if at_work(col(&s, "A")) && at_work(col(&s, "B")) {
                break s;
            }
            assert!(start.elapsed() < WAIT, "never both at work: {:?}", shape(&s));
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        refused(&s).await?;
        // A at its gate, B's CLI still running: the session asks for the person.
        std::fs::remove_file(&hold_a)?;
        let start = Instant::now();
        let s = loop {
            let (s, g) = read().await?;
            let a_gate = card(&s, "A").is_ok_and(|c| gate_of(&g, c).is_some());
            if a_gate && at_work(col(&s, "B")) && s.status == SessionStatus::NeedsYou {
                break s;
            }
            assert!(start.elapsed() < WAIT, "never A at its gate: {:?}", shape(&s));
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        refused(&s).await?;
        // B's run ends: with both waiting only at their gates the spec is revised.
        std::fs::remove_file(&hold_b)?;
        let start = Instant::now();
        loop {
            let (s, g) = read().await?;
            let gated = |code| card(&s, code).is_ok_and(|c| gate_of(&g, c).is_some());
            if gated("A") && gated("B") {
                break;
            }
            assert!(start.elapsed() < WAIT, "never both at their gates: {:?}", shape(&s));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (st, body) = send_raw(&b.d, Method::POST, &rev, revise.clone()).await?;
        assert_eq!(st, StatusCode::OK, "{body}");
        assert_eq!(versions().await?, stored + 1);
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

/// FINDINGS #19: card A is approved at its Review gate, and card B, which waits for A, is
/// built. Nothing waits for the person then: the Review step no longer waits, the session reads
/// Running and Home lists nothing of it (no "requires human review" with no gate open). B
/// reaching its own gate asks for the person again.
#[tokio::test]
async fn approving_one_card_while_another_is_built_leaves_nothing_waiting() -> TestResult {
    let review_gate_only = |f: &mut Value| {
        if let Some(build) = f["turns"][2].as_object_mut() {
            build.remove("gate");
        }
    };
    let b = bench(review_gate_only, &[]).await?;
    let outcome = async {
        let (bin, prompts) = (b.root.join("bin"), b.root.join("prompts"));
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
        let hold_b = b.root.join("hold_b");
        std::fs::write(&hold_b, "")?;
        // The run of a card whose criteria name SLOW-B-2 waits while hold_b is there; a prompt
        // that names A's criteria too does not.
        for binary in ["claude", "codex"] {
            let script = format!(
                "#!/bin/sh\ninput=$(cat)\nf=$(mktemp '{p}/p.XXXXXX')\nprintf '%s\\n%s' \"$*\" \"$input\" > \"$f\"\n\
                 case \"$*$input\" in\n\
                 *FAST-A-1*) ;;\n\
                 *SLOW-B-2*) n=0; while [ -f '{hb}' ] && [ $n -lt 700 ]; do sleep 0.1; n=$((n+1)); done ;;\n\
                 esac\n\
                 printf '%s' \"$input\" | exec node '{fake}' \"$@\"\n",
                p = prompts.display(),
                hb = hold_b.display(),
                fake = fake.display()
            );
            let tmp = bin.join(format!("{binary}.new"));
            std::fs::write(&tmp, script)?;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&tmp, bin.join(binary))?;
        }
        let first = format!("/api/sessions/{}", b.sid);
        let first: Session =
            serde_json::from_value(send(&b.d, Method::GET, &first, Value::Null).await?)?;
        let req = json!({"project_id": first.project_id, "flow_id": "flw_team_copy",
            "title": "Two cards", "brief": "A notes app.", "yolo_enabled": false, "turns": [],
            "cards_by": "user", "delivery_policy": "AfterEachCard"});
        let sid = send(&b.d, Method::POST, "/api/sessions", req).await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        for (code, criteria, deps) in [
            ("A", "It works. FAST-A-1", json!([])),
            ("B", "It works. SLOW-B-2", json!(["A"])),
        ] {
            let card = json!({"code": code, "title": format!("Card {code}"), "brief": "A card.",
                "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"],
                "depends_on_codes": deps});
            send(&b.d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
        }
        let uri = format!("/api/sessions/{sid}");
        let read = || async {
            let s: Session =
                serde_json::from_value(send(&b.d, Method::GET, &uri, Value::Null).await?)?;
            let WorkspaceLookup::Open(store) = b.d.state().workspaces.lookup(&b.ws).await? else {
                return Err::<_, Box<dyn std::error::Error>>("store".into());
            };
            let gates = store.db().list_gates(Some(&s.id)).await?;
            let open: Vec<OpenGate> =
                (gates.into_iter()).filter_map(|(g, o)| o.then_some(g)).collect();
            Ok((s, open))
        };
        let col = |s: &Session, code: &str| s.cards.iter().find(|c| c.code == code).map(|c| c.column);
        let at_work =
            |c: Option<BoardColumn>| matches!(c, Some(BoardColumn::InProgress | BoardColumn::ToTest));
        let shape = |s: &Session| {
            let cards: Vec<_> = s.cards.iter().map(|c| (c.code.clone(), c.column)).collect();
            let turns: Vec<_> = s.turns.iter().map(|t| (t.title.clone(), t.status)).collect();
            let said: Vec<_> = (s.turns.iter().flat_map(|t| t.activity.iter().rev().take(3)))
                .map(|a| a.text.clone())
                .collect();
            (s.status, cards, turns, said)
        };
        let attention = async || -> TestResult<Vec<Value>> {
            let all = send(&b.d, Method::GET, "/api/attention", Value::Null).await?;
            let items = all["items"].as_array().cloned().unwrap_or_default();
            Ok(items.into_iter().filter(|i| i["session_id"] == sid.as_str()).collect())
        };
        let until = async |what: &str, mut done: Until<'_>| {
            let start = Instant::now();
            loop {
                let (s, g) = read().await?;
                if done(&s, &g) {
                    return Ok::<_, Box<dyn std::error::Error>>((s, g));
                }
                assert!(start.elapsed() < WAIT, "never {what}: {:?}", shape(&s));
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        // A waits at its Review gate; B waits for A.
        let a_waits =
            Box::new(|s: &Session, g: &[OpenGate]| card(s, "A").is_ok_and(|c| gate_of(g, c).is_some()));
        let (s, gates) = until("A at its gate", a_waits).await?;
        assert_eq!(s.status, SessionStatus::NeedsYou, "{:?}", shape(&s));
        let a = card(&s, "A")?.clone();
        let gate = gate_of(&gates, &a).ok_or("A's gate")?.clone();
        let uri = format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id);
        let body = json!({"expected_version": gate.version, "decision": GateDecision::Approve});
        send(&b.d, Method::POST, &uri, body).await?;
        let built = Box::new(|s: &Session, _: &[OpenGate]| {
            col(s, "A") == Some(BoardColumn::Done) && at_work(col(s, "B"))
        });
        let (s, gates) = until("A done and B built", built).await?;
        assert!(gates.is_empty(), "no gate is open: {gates:?}");
        let review = (s.turns.iter()).find(|t| t.title.contains("Review"));
        let review = review.ok_or("no Review turn")?;
        assert_ne!(review.status, TurnStatus::WaitingForYou, "{:?}", shape(&s));
        assert_eq!(s.status, SessionStatus::Running, "{:?}", shape(&s));
        let items = attention().await?;
        assert!(items.is_empty(), "nothing waits for the person: {items:?}");

        // B's run ends and B waits at its own gate: the session asks again, for B.
        std::fs::remove_file(&hold_b)?;
        let b_waits =
            Box::new(|s: &Session, g: &[OpenGate]| card(s, "B").is_ok_and(|c| gate_of(g, c).is_some()));
        let (s, _) = until("B at its gate", b_waits).await?;
        assert_eq!(s.status, SessionStatus::NeedsYou, "{:?}", shape(&s));
        let items = attention().await?;
        let codes: Vec<_> = items.iter().map(|i| i["card_code"].clone()).collect();
        assert_eq!(codes, [json!("B")], "{items:?}");
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}
