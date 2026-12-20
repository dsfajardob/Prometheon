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
//! goes to Blocked with the driver's sentence.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    BoardColumn, CardMoveReason, CliProviderDetector, EventFilter, EventPayload, EventStore,
    HarnessDetection, HarnessId, LoginState, Session, SessionEvent, SessionId,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
/// The fake's texts (see its header).
const REJECT_ONCE: &str = "QA sends this card back once.";
const CANNOT_BUILD: &str = "The developer cannot build this card.";

struct FakeTeam(std::path::PathBuf);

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

/// Two cards the person writes (B rejected once by QA) and a frontend card whose owner is off
/// for the session: per card, the moves in order, the stored column after them, its round.
#[tokio::test]
async fn a_cards_column_follows_its_unit_its_rounds_and_its_failure() -> TestResult {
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
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeTeam(bin));
    let d = flow_daemon::start_daemon_with_detector(support::accepted(config), detector).await?;
    let outcome = run_cards(&d, &ws).await;
    d.shutdown().await;
    outcome
}

async fn run_cards(d: &RunningDaemon, ws: &Path) -> TestResult {
    let req = json!({"name": "Notes", "description": "", "root_path": ws});
    let (_, project) = send(d, Method::POST, "/api/projects", req).await?;
    let req = json!({"project_id": project["id"], "flow_id": "tpl_software_factory", "title": "Notes",
        "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user"});
    let (status, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
    let cards = format!("/api/sessions/{sid}/cards");
    for (code, criteria, tag) in [
        ("A", "It works.", "backend"),
        ("B", REJECT_ONCE, "backend"),
        ("C", CANNOT_BUILD, "backend"),
    ] {
        let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
            "acceptance_criteria": criteria, "column": "Backlog", "tags": [tag], "depends_on_codes": []});
        let (status, body) = send(d, Method::POST, &cards, card).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let column =
        |s: &Session, code: &str| s.cards.iter().find(|c| c.code == code).map(|c| c.column);
    // While B runs In progress, the run holds it: a person's edit is refused with its sentence.
    let (start, mut refused) = (Instant::now(), None);
    let s = loop {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let s: Session = serde_json::from_value(body)?;
        let b = s.cards.iter().find(|c| c.code == "B").ok_or("no B")?;
        if refused.is_none() && b.column == BoardColumn::InProgress {
            let uri = format!("{cards}/{}", b.id);
            let (_, body) = send(d, Method::PATCH, &uri, json!({"title": "x"})).await?;
            refused = (body["detail"]
                == "The card is in In progress; return it to the Backlog to change it.")
                .then_some(());
        }
        let ended = [
            ("A", BoardColumn::ToTest),
            ("B", BoardColumn::ToTest),
            ("C", BoardColumn::Blocked),
        ];
        if refused.is_some() && ended.iter().all(|(code, at)| column(&s, code) == Some(*at)) {
            break s;
        }
        assert!(start.elapsed() < WAIT, "cards never settled: {:?}", s.cards);
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("the workspace's store is not open".into());
    };
    let filter = EventFilter {
        session_id: Some(SessionId::new(&sid)),
        run_id: None,
    };
    let log = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    use BoardColumn::{Backlog, Blocked, InProgress, ToTest};
    use CardMoveReason::{Checking, Failed, FindingsReturned, Started};
    for card in &s.cards {
        let moves: Vec<_> = (log.iter())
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
            .collect();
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
            ],
            "B" => vec![
                (Backlog, InProgress, Some(Started)),
                (InProgress, ToTest, Some(Checking)),
                (ToTest, InProgress, Some(FindingsReturned)),
                (InProgress, ToTest, Some(Checking)),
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
        if card.code != "C" {
            assert_eq!(
                (card.iteration, card.max_iterations),
                rounds,
                "{}",
                card.code
            );
        } else {
            let why = moves.last().and_then(|m| m.3.clone()).unwrap_or_default();
            // The comment is the failed attempt's reason: the failed node's own words.
            let cps = store.db().list_checkpoints(&s.id).await?;
            let failed = cps
                .iter()
                .find(|cp| cp.card_id.as_ref() == Some(&card.id) && cp.error.is_some());
            assert_eq!(
                Some(why.as_str()),
                failed.and_then(|cp| cp.error.as_deref())
            );
            assert!(
                why.contains("agent-backend-dev exited with status 1"),
                "{why}"
            );
        }
    }
    Ok(())
}
