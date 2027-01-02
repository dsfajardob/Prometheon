#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The shipped Standard product team (`tpl_software_factory`) has the person approve each card
//! at `3 Implementation` itself, right after QA's check and with no second review agent
//! (REVIEW-04): with two person-written cards over the fake team (`tests/fixtures/fake-standard-
//! team.mjs`), both leave the loop and wait in Human Review, each with its own `ApproveCard` gate
//! on `3 Implementation`; approving one merges it and marks it Done at once with exactly one
//! `CardMerged::Merged` (no `NothingToMerge` after it); sending the other back with a note runs
//! its loop again with the note in the developer's prompt, then approving it merges it, marks it
//! Done, and completes the session with no step after `3 Implementation`.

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
    BoardColumn, CardMoveReason, CliProviderDetector, EventFilter, EventPayload, EventStore,
    GateDecision, GateKind, HarnessDetection, HarnessId, LoginState, MergeOutcome, Session,
    SessionCard, SessionEvent, SessionId, SessionStatus, TurnStatus, session_branch_name,
    session_runtime::OpenGate,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
const NOTE: &str = "NOTE-7742: clarify the saved note error state.";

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

struct Bench {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    ws: PathBuf,
    d: RunningDaemon,
    sid: String,
}

async fn bench(cards: &[(&str, &str)]) -> TestResult<Bench> {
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
    let d =
        flow_daemon::start_daemon_with_detector(support::accepted(config), Arc::new(FakeTeam(bin)))
            .await?;
    let project = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "Notes", "description": "", "root_path": ws}),
    )
    .await?;
    let req = json!({
        "project_id": project["id"],
        "flow_id": "tpl_software_factory",
        "title": "Notes",
        "brief": "A notes app.",
        "yolo_enabled": false,
        "turns": [],
        "cards_by": "user",
    });
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    for (code, criteria) in cards {
        let card = json!({
            "code": code,
            "title": format!("Card {code}"),
            "brief": "Written by the person.",
            "acceptance_criteria": criteria,
            "column": "Backlog",
            "tags": ["backend"],
            "depends_on_codes": [],
        });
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
    async fn wait(
        &self,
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
            assert!(
                start.elapsed() < WAIT,
                "never reached: status={:?} turns={:?} cards={:?} gates={open:?}",
                s.status,
                s.turns
                    .iter()
                    .map(|t| (&t.title, t.status))
                    .collect::<Vec<_>>(),
                s.cards
                    .iter()
                    .map(|c| (&c.code, c.column, c.sent_back_count))
                    .collect::<Vec<_>>()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn events(&self) -> TestResult<Vec<SessionEvent>> {
        let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let filter = EventFilter {
            session_id: Some(SessionId::new(self.sid.as_str())),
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

fn turn_status(s: &Session, title: &str) -> Option<TurnStatus> {
    s.turns.iter().find(|t| t.title == title).map(|t| t.status)
}

fn gate_of<'a>(gates: &'a [OpenGate], c: &SessionCard) -> Option<&'a OpenGate> {
    gates.iter().find(|g| g.card_id.as_ref() == Some(&c.id))
}

fn merges_of(log: &[SessionEvent], c: &SessionCard) -> Vec<MergeOutcome> {
    log.iter()
        .filter_map(|e| {
            let SessionEvent::CardMerged { card_id, outcome } = e else {
                return None;
            };
            (card_id == &c.id).then(|| outcome.clone())
        })
        .collect()
}

fn developer_prompts_with_note(root: &Path) -> TestResult<usize> {
    let mut hits = 0;
    for entry in std::fs::read_dir(root.join("prompts"))? {
        let text = std::fs::read_to_string(entry?.path())?;
        if text.contains(NOTE) && !text.contains("You are the QA reviewer") {
            hits += 1;
        }
    }
    Ok(hits)
}

#[tokio::test]
async fn standard_team_reviews_each_card_individually_and_completes() -> TestResult {
    let b = bench(&[("A", "It works."), ("B", "It works.")]).await?;
    let outcome = run_review_flow(&b).await;
    b.d.shutdown().await;
    outcome
}

async fn run_review_flow(b: &Bench) -> TestResult {
    // 1. Both leave the loop and wait in Human Review with their own open ApproveCard gate on
    //    3 Implementation, which waits for the person.
    let both_waiting = |s: &Session, g: &[OpenGate]| {
        s.cards.iter().all(|c| {
            c.column == BoardColumn::HumanReview
                && gate_of(g, c).is_some_and(|gate| gate.kind == GateKind::ApproveCard)
        })
    };
    let (s, gates) = b.wait(both_waiting).await?;
    let review_turn_id = s
        .turns
        .iter()
        .find(|t| t.title == "3 Implementation")
        .ok_or("no 3 Implementation turn")?
        .id
        .clone();
    assert!(
        s.turns.iter().all(|t| t.title != "4 Review"),
        "no separate review step"
    );
    assert_eq!(
        turn_status(&s, "3 Implementation"),
        Some(TurnStatus::WaitingForYou)
    );
    for c in &s.cards {
        let g = gate_of(&gates, c).ok_or("missing card gate")?;
        assert_eq!(g.turn_id.as_ref(), Some(&review_turn_id));
    }

    // 2. Approving A merges it and marks it Done at once with exactly one CardMerged::Merged
    //    (and no NothingToMerge after it), while B stays in Human Review with its open gate.
    let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
    b.decide(
        gate_of(&gates, &a).ok_or("no A gate")?,
        GateDecision::Approve,
    )
    .await?;
    let a_done =
        |s: &Session, _: &[OpenGate]| card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done);
    let (s, gates) = b.wait(a_done).await?;
    assert_eq!(card(&s, "B")?.column, BoardColumn::HumanReview);
    let b_first_gate = gate_of(&gates, &bc).ok_or("B gate closed")?.clone();

    let log = b.events().await?;
    let a_merges = merges_of(&log, &a);
    assert_eq!(a_merges.len(), 1, "expected 1 merge for A: {a_merges:?}");
    let MergeOutcome::Merged { commit: a_commit } = &a_merges[0] else {
        return Err(format!("expected Merged for A, got {:?}", a_merges[0]).into());
    };
    git(
        &b.ws,
        &[
            "merge-base",
            "--is-ancestor",
            a_commit,
            &session_branch_name(&s.id),
        ],
    )?;
    // No card sits in Human Review without an open gate.
    for c in s
        .cards
        .iter()
        .filter(|c| c.column == BoardColumn::HumanReview)
    {
        assert!(
            gate_of(&gates, c).is_some(),
            "{} sits in HumanReview without gate",
            c.code
        );
    }

    // 3. Sending B back with a note runs its loop again with the note in the developer's prompt,
    //    then B waits in Human Review at a new ApproveCard gate.
    b.decide(
        &b_first_gate,
        GateDecision::SendBack {
            note: NOTE.to_owned(),
        },
    )
    .await?;
    let b_back_at_gate = |s: &Session, g: &[OpenGate]| {
        card(s, "B").is_ok_and(|c| {
            c.column == BoardColumn::HumanReview
                && gate_of(g, c).is_some_and(|gate| gate.gate_id != b_first_gate.gate_id)
        })
    };
    let (s, gates) = b.wait(b_back_at_gate).await?;
    assert_eq!(card(&s, "B")?.sent_back_count, 1);
    assert!(
        developer_prompts_with_note(&b.root)? >= 1,
        "developer prompt did not carry the send-back note"
    );

    // 4. Approving B merges it, marks it Done, and the session completes: no step comes after.
    let b_second_gate = gate_of(&gates, &bc).ok_or("no second B gate")?.clone();
    b.decide(&b_second_gate, GateDecision::Approve).await?;
    let completed = |s: &Session, _: &[OpenGate]| s.status == SessionStatus::Completed;
    let (s, _) = b.wait(completed).await?;
    assert_eq!(card(&s, "A")?.column, BoardColumn::Done);
    assert_eq!(card(&s, "B")?.column, BoardColumn::Done);
    let steps: Vec<(&str, TurnStatus)> = (s.turns.iter())
        .map(|t| (t.title.as_str(), t.status))
        .collect();
    let (done, skipped) = (TurnStatus::Done, TurnStatus::Skipped);
    assert_eq!(
        steps,
        [
            ("1 Spec", done),
            ("2 Planning", skipped),
            ("3 Implementation", done)
        ]
    );

    // Final log check: exactly one CardMerged::Merged per card (never NothingToMerge), no
    // NodeHumanReview gate opened, and B's send-back move carried the note.
    let log = b.events().await?;
    for c in [&a, &bc] {
        let m = merges_of(&log, c);
        assert_eq!(m.len(), 1, "expected 1 merge for {}: {m:?}", c.code);
        let MergeOutcome::Merged { commit } = &m[0] else {
            return Err(format!("expected Merged for {}, got {:?}", c.code, m[0]).into());
        };
        git(
            &b.ws,
            &[
                "merge-base",
                "--is-ancestor",
                commit,
                &session_branch_name(&s.id),
            ],
        )?;
    }
    let node_gates = log.iter().any(|e| {
        matches!(
            e,
            SessionEvent::GateOpened {
                kind: GateKind::NodeHumanReview,
                ..
            }
        )
    });
    assert!(
        !node_gates,
        "the card gate should not open a NodeHumanReview gate"
    );
    let sent_back = log.iter().any(|e| {
        matches!(
            e,
            SessionEvent::CardMoved {
                card_id,
                from: BoardColumn::HumanReview,
                to: BoardColumn::InProgress,
                reason: Some(CardMoveReason::SentBack),
                comment: Some(note),
                ..
            } if card_id == &bc.id && note == NOTE
        )
    });
    assert!(sent_back, "missing SentBack move with note for B");
    Ok(())
}
