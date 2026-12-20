#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A card waits at its own review gate (REVIEW-02): a copy of the shipped team whose
//! implementation step declares `gate: approve_card`, over the fake CLI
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
    http::{Method, Request, header},
};
use flow_contracts::{
    BoardColumn, CardMoveReason, CardReviewEntry, CliProviderDetector, DeliveryOutcome,
    EventFilter, EventPayload, EventStore, FlowConfigFile, FlowEngineBackend as _, GateDecision,
    GateKind, HarnessDetection, HarnessId, LoginState, MergeOutcome, Session, SessionCard,
    SessionEvent, card_branch_name, session_branch_name, session_runtime::OpenGate,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
/// The fake's texts (see its header).
const REJECT_ONCE: &str = "QA sends this card back once.";
const REJECT_ALWAYS: &str = "QA rejects this card every round.";
const KEEP_CONFLICT: &str = "Never resolve a merge conflict.";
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

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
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
        .join("../../definitions/flows/tpl_software_factory.json");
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
    let req = json!({"project_id": project["id"], "flow_id": "flw_team_copy", "title": "Notes",
        "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user",
        "delivery_policy": "AfterEachCard"});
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
        done: impl Fn(&Session, &[OpenGate]) -> bool,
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
        let waits =
            |s: &Session, g: &[OpenGate]| card(s, "A").is_ok_and(|c| gate_of(g, c).is_some());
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
            entry.ok().is_some_and(|e| {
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
