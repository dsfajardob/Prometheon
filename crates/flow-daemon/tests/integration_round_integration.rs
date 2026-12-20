#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Round integration on the shipped Standard product team (`tpl_software_factory`,
//! INTEGRATION-04): once the round's cards settle with at least one `Done`, `5 Integration` creates
//! one `CardKind::Integration` card related to them (`CardCreated` then `IntegrationCardAdded`),
//! runs on its card branch, and on a clean approval moves it `Done` with nothing to merge, opens
//! no gate on `5 Integration`, completes the step, and delivers the round into `main`.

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
    BoardColumn, CardKind, CardMoveReason, CliProviderDetector, DeliveryOutcome, DeliveryPolicy,
    EventFilter, EventPayload, EventStore, GateDecision, HarnessDetection, HarnessId, LoginState,
    MergeOutcome, Session, SessionCard, SessionEvent, SessionId, SessionStatus, TurnStatus,
    WorkspacePaths, card_branch_name, session_branch_name, session_runtime::OpenGate,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);

struct FakeTeam(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [("ClaudeCode", "claude"), ("Codex", "codex")]
            .into_iter()
            .map(|(id, bin)| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.0.join(bin)),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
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
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, payload) = send_raw(d, m, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {payload}").into());
    }
    Ok(payload)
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

async fn wait_for(
    d: &RunningDaemon,
    ws: &Path,
    sid: &str,
    done: impl Fn(&Session, &[OpenGate]) -> bool,
) -> TestResult<(Session, Vec<OpenGate>)> {
    let start = Instant::now();
    loop {
        let s: Session = serde_json::from_value(
            send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
            return Err("workspace store not open".into());
        };
        let open: Vec<_> = store
            .db()
            .list_gates(Some(&s.id))
            .await?
            .into_iter()
            .filter_map(|(g, is_open)| is_open.then_some(g))
            .collect();
        if done(&s, &open) {
            return Ok((s, open));
        }
        assert!(
            start.elapsed() < WAIT,
            "timed out: status={:?} turns={:?} cards={:?} gates={open:?}",
            s.status,
            s.turns
                .iter()
                .map(|t| (&t.title, t.status))
                .collect::<Vec<_>>(),
            s.cards
                .iter()
                .map(|c| (&c.code, c.kind, c.column))
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn card<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
    Ok(s.cards
        .iter()
        .find(|c| c.code == code)
        .ok_or_else(|| format!("missing card {code}"))?)
}

#[tokio::test]
async fn clean_integration_round_creates_one_card_opens_no_gate_and_delivers() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-standard-team.mjs"),
    )?;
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
    let d =
        flow_daemon::start_daemon_with_detector(support::accepted(config), Arc::new(FakeTeam(bin)))
            .await?;

    let outcome = async {
        let project = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "Notes", "description": "", "root_path": ws}),
        )
        .await?;
        let folder_id = project["linked_folders"][0]["id"]
            .as_str()
            .ok_or("no folder id")?
            .to_owned();
        let created = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": project["id"],
                "flow_id": "tpl_software_factory",
                "title": "Notes",
                "brief": "A notes app.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "turns": [],
                "cards_by": "user",
            }),
        )
        .await?;
        let sid = created["id"].as_str().ok_or("no session id")?.to_owned();
        for code in ["A", "B"] {
            send(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/cards"),
                json!({
                    "code": code,
                    "title": format!("Card {code}"),
                    "brief": "Build it.",
                    "acceptance_criteria": "It works.",
                    "column": "Backlog",
                    "tags": ["backend"],
                    "depends_on_codes": [],
                }),
            )
            .await?;
        }

        // Wait for both A and B to reach 4 Review; approve A first and verify integration waits
        // until B also settles.
        let (s, gates) = wait_for(&d, &ws, &sid, |s, g| {
            s.cards.len() == 2 && s.cards.iter().all(|c| g.iter().any(|o| o.card_id.as_ref() == Some(&c.id)))
        })
        .await?;
        let (a_id, b_id) = (card(&s, "A")?.id.clone(), card(&s, "B")?.id.clone());
        for id in [&a_id, &b_id] {
            let (_, gates) = wait_for(&d, &ws, &sid, |_, g| {
                g.iter().any(|o| o.card_id.as_ref() == Some(id))
            })
            .await?;
            let g = gates
                .iter()
                .find(|o| o.card_id.as_ref() == Some(id))
                .ok_or("missing review gate")?;
            if id == &b_id {
                let mid: Session = serde_json::from_value(
                    send(&d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
                )?;
                assert!(
                    !mid.cards.iter().any(|c| c.kind == Some(CardKind::Integration)),
                    "integration started before B settled"
                );
            }
            send(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/gates/{}/decide", g.gate_id),
                json!({"expected_version": g.version, "decision": GateDecision::Approve}),
            )
            .await?;
            let _ = &gates;
        }

        // Both work cards settled Done -> 5 Integration creates one Integration card, approves at
        // once with nothing changed, opens no gate, completes, and delivers into `main`.
        let (s, open_gates) = wait_for(&d, &ws, &sid, |s, _| {
            s.status == SessionStatus::Completed && !d.state().session_drivers.driving(&s.id)
        })
        .await?;
        assert!(open_gates.is_empty());
        assert_eq!(s.cards.len(), 3, "expected A, B, and one Integration card: {:?}", s.cards);

        let int_cards: Vec<_> = s
            .cards
            .iter()
            .filter(|c| c.kind == Some(CardKind::Integration))
            .collect();
        assert_eq!(int_cards.len(), 1);
        let int_card = int_cards[0];
        assert_eq!(int_card.title, "Integration, round 1");
        assert_eq!(int_card.round, 1);
        assert_eq!(int_card.column, BoardColumn::Done);
        assert_eq!(
            int_card.related_card_ids,
            Some(vec![a_id.clone(), b_id.clone()])
        );
        assert_eq!(int_card.qa_passed, Some(true));
        assert!(int_card.passed_qa_first_try);

        let expected_branch = card_branch_name(&s.id, &int_card.code).ok_or("no int branch")?;
        assert_eq!(int_card.branch_name.as_deref(), Some(expected_branch.as_str()));
        let sess_branch = session_branch_name(&s.id);
        assert_eq!(
            git(&ws, &["rev-parse", &expected_branch])?,
            git(&ws, &["rev-parse", &sess_branch])?,
            "clean integration card branch should stay at session branch head"
        );
        let wt = WorkspacePaths::of(&ws)
            .card_worktree(&s.id, &folder_id, &int_card.id)
            .ok_or("no worktree path")?;
        assert!(!wt.exists(), "clean integration card worktree should be removed on Done");

        let ship_turn = s
            .turns
            .iter()
            .find(|t| t.title == "5 Integration")
            .ok_or("no 5 Integration turn")?;
        assert_eq!(ship_turn.status, TurnStatus::Done);

        // Event log: CardCreated immediately precedes IntegrationCardAdded; no gate opened on
        // 5 Integration; no CardMerged for the clean Integration card; moved InProgress -> Done;
        // round delivered into `main`.
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
            return Err("workspace store not open".into());
        };
        let log: Vec<SessionEvent> = store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(SessionId::new(sid.as_str())),
                    run_id: None,
                },
                0,
                u32::MAX,
            )
            .await?
            .into_iter()
            .filter_map(|e| match e.payload {
                EventPayload::Session(ev) => Some(ev),
                EventPayload::Run(_) => None,
            })
            .collect();

        let created_pos = log
            .iter()
            .position(|e| matches!(e, SessionEvent::CardCreated { card_id, turn_id, .. } if card_id == &int_card.id && turn_id == &ship_turn.id))
            .ok_or("missing CardCreated for Integration card")?;
        assert!(
            matches!(
                log.get(created_pos + 1),
                Some(SessionEvent::IntegrationCardAdded { card_id, round: 1, related_card_ids })
                    if card_id == &int_card.id && related_card_ids == &vec![a_id.clone(), b_id.clone()]
            ),
            "IntegrationCardAdded must immediately follow CardCreated"
        );
        assert!(
            !log.iter().any(|e| matches!(
                e,
                SessionEvent::GateOpened { turn_id, card_id, .. }
                    if turn_id.as_ref() == Some(&ship_turn.id) || card_id.as_ref() == Some(&int_card.id)
            )),
            "clean integration must open no gate"
        );
        assert!(
            !log.iter()
                .any(|e| matches!(e, SessionEvent::CardMerged { card_id, .. } if card_id == &int_card.id)),
            "clean integration card should have nothing to merge"
        );
        assert!(log.iter().any(|e| matches!(
            e,
            SessionEvent::CardMoved {
                card_id,
                from: BoardColumn::InProgress,
                to: BoardColumn::Done,
                reason: Some(CardMoveReason::Finished),
                ..
            } if card_id == &int_card.id
        )));
        assert!(log.iter().any(|e| matches!(
            e,
            SessionEvent::DeliveryFinished {
                outcome: DeliveryOutcome::Delivered { .. },
                ..
            }
        )));
        for work_id in [&a_id, &b_id] {
            let commit = log
                .iter()
                .find_map(|e| {
                    let SessionEvent::CardMerged {
                        card_id,
                        outcome: MergeOutcome::Merged { commit },
                    } = e
                    else {
                        return None;
                    };
                    (card_id == work_id).then_some(commit.as_str())
                })
                .ok_or("missing work card merge commit")?;
            git(&ws, &["merge-base", "--is-ancestor", commit, "main"])?;
        }

        let status = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/delivery-status"),
            Value::Null,
        )
        .await?;
        assert_eq!(status[0]["delivered"], json!([a_id, b_id]));
        assert_eq!(status[0]["undelivered"], json!([]));
        assert_eq!(status[0]["unverified_by_integration"], json!(false));

        // Person cannot return an Integration card (`check_move_for` refuses it).
        let (ret_status, _) = send_raw(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{}/return", int_card.id),
            json!({}),
        )
        .await?;
        assert_eq!(ret_status, StatusCode::CONFLICT);
        let _ = gates;
        Ok(())
    }
    .await;

    d.shutdown().await;
    outcome
}
