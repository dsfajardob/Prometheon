#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Round integration (INTEGRATION-04), on the Standard product team's earlier shape with a round
//! Integration step (`tests/fixtures/flows/standard-team-v8.json`; the shipped team lands each
//! approved card and has no Integration step): once the round's cards settle with at least one `Done`, `5 Integration` creates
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
    BoardColumn, CardId, CardKind, CardMoveReason, CliProviderDetector, DeliveryOutcome,
    DeliveryPolicy, EventFilter, EventPayload, EventStore, GateDecision, HarnessDetection,
    HarnessId, LoginState, MergeOutcome, ReviewCommentState, Session, SessionCard, SessionEvent,
    SessionId, SessionStatus, TurnStatus, WorkspacePaths, card_branch_name, session_branch_name,
    session_runtime::OpenGate,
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
    let (status, answer) = send_raw(d, Method::POST, "/api/flows", body).await?;
    if !status.is_success() {
        return Err(format!("saving {TEAM_V8}: {status} {answer}").into());
    }
    Ok(())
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

struct Bench {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    bin: PathBuf,
    ws: PathBuf,
    project_id: Value,
    folder_id: String,
    d: Option<RunningDaemon>,
}

impl Bench {
    fn d(&self) -> TestResult<&RunningDaemon> {
        Ok(self.d.as_ref().ok_or("daemon stopped")?)
    }

    fn driving(&self, sid: &SessionId) -> bool {
        self.d
            .as_ref()
            .is_some_and(|d| d.state().session_drivers.driving(sid))
    }

    async fn shutdown(&mut self) {
        if let Some(d) = self.d.take() {
            d.shutdown().await;
        }
    }

    async fn restart(&mut self, sid: &str) -> TestResult {
        self.shutdown().await;
        let config = DaemonConfig {
            data_dir: self.data.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let next = flow_daemon::start_daemon_with_detector(
            support::accepted(config),
            Arc::new(FakeTeam(self.bin.clone())),
        )
        .await?;
        let store = next.state().workspaces.open(&self.ws).await?;
        next.state()
            .session_drivers
            .ensure(
                store,
                Arc::clone(&next.state().run_manager),
                SessionId::new(sid),
            )
            .await;
        self.d = Some(next);
        Ok(())
    }
}

async fn setup_bench() -> TestResult<Bench> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data, bin, ws) = (root.join("data"), root.join("bin"), root.join("ws"));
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
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = flow_daemon::start_daemon_with_detector(
        support::accepted(config),
        Arc::new(FakeTeam(bin.clone())),
    )
    .await?;
    post_team_v8(&d).await?;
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
    Ok(Bench {
        _tmp: tmp,
        data,
        bin,
        ws,
        project_id: project["id"].clone(),
        folder_id,
        d: Some(d),
    })
}

async fn session_events(d: &RunningDaemon, ws: &Path, sid: &str) -> TestResult<Vec<SessionEvent>> {
    let store = d.state().workspaces.open(ws).await?;
    Ok(store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: Some(SessionId::new(sid)),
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
        .collect())
}

async fn add_work_card(d: &RunningDaemon, sid: &str, code: &str, tag: &str) -> TestResult<CardId> {
    let created = send(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        json!({
            "code": code,
            "title": format!("Card {code}"),
            "brief": "Build it.",
            "acceptance_criteria": "It works.",
            "column": "Backlog",
            "tags": [tag],
            "depends_on_codes": [],
        }),
    )
    .await?;
    let s: Session = serde_json::from_value(created)?;
    Ok(card(&s, code)?.id.clone())
}

/// A clean round in both attribution modes: the work cards merged with their agents' commits kept, or
/// squashed; either way the delivery brings both.
#[tokio::test]
async fn clean_integration_round_creates_one_card_opens_no_gate_and_delivers() -> TestResult {
    for mode in ["KeepAgentName", "UseGitConfig"] {
        clean_round_in(mode)
            .await
            .map_err(|e| format!("{mode}: {e}"))?;
    }
    Ok(())
}

async fn clean_round_in(mode: &str) -> TestResult {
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
    post_team_v8(&d).await?;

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
                "flow_id": TEAM_V8,
                "title": "Notes",
                "brief": "A notes app.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "commit_author_mode": mode,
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
        // The delivery is one squash commit on main: the card merges reached it through the
        // session tip its trailer records.
        let format = "--format=%(trailers:key=Prometheon-Session-Head,valueonly)";
        let delivered_tip = git(&ws, &["log", "-1", format, "main"])?;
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
            git(&ws, &["merge-base", "--is-ancestor", commit, &delivered_tip])?;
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
        // Shown as delivered (W7): the status names the target and the squash commit on it, and
        // the session reads round 1 as delivered.
        let main_head = git(&ws, &["rev-parse", "main"])?;
        assert_eq!(
            status[0]["last_delivery"]["target_branch"],
            json!("main")
        );
        assert_eq!(
            status[0]["last_delivery"]["delivered_head"],
            json!(main_head)
        );
        let read: Session = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        assert_eq!(read.delivered_round, 1);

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

#[tokio::test]
async fn integration_fixes_review_diff_send_back_restart_conflict_and_round_two() -> TestResult {
    let mut b = setup_bench().await?;
    let outcome = async {
        let created = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id,
                "flow_id": TEAM_V8,
                "title": "Notes",
                "brief": "Integration QA asks for a fix once.\nIntegration writes shared.txt with: from-integration",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "max_rounds": 2,
                "turns": [],
                "cards_by": "user",
            }),
        )
        .await?;
        let sid = created["id"].as_str().ok_or("no sid")?.to_owned();
        let a_id = add_work_card(b.d()?, &sid, "A", "backend").await?;
        let b_id = add_work_card(b.d()?, &sid, "B", "backend").await?;

        // Wait for A and B to reach 4 Review; return B to Backlog for Round 2 and approve A.
        let (_, r1_gates) = wait_for(b.d()?, &b.ws, &sid, |_, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&a_id))
                && g.iter().any(|o| o.card_id.as_ref() == Some(&b_id))
        })
        .await?;
        let g_b_r1_id = r1_gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&b_id))
            .ok_or("missing B gate in round 1")?
            .gate_id
            .clone();
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{b_id}/return"),
            json!({}),
        )
        .await?;
        let (_, gates) = wait_for(b.d()?, &b.ws, &sid, |_, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&a_id))
        })
        .await?;
        let g_a = gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&a_id))
            .ok_or("missing A gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_a.gate_id),
            json!({"expected_version": g_a.version, "decision": GateDecision::Approve}),
        )
        .await?;

        // 5 Integration fixes the failing check -> Integration card enters HumanReview with gate.
        let (s, gates) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.cards.iter().any(|c| {
                c.kind == Some(CardKind::Integration)
                    && c.column == BoardColumn::HumanReview
                    && g.iter().any(|o| o.card_id.as_ref() == Some(&c.id))
            })
        })
        .await?;
        let int_card = s
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Integration))
            .ok_or("no integration card")?
            .clone();
        let int_branch = int_card.branch_name.clone().ok_or("no int branch")?;
        let head_1 = git(&b.ws, &["rev-parse", &int_branch])?;
        let sess_branch = session_branch_name(&s.id);
        assert_ne!(head_1, git(&b.ws, &["rev-parse", &sess_branch])?);

        // Card diff route shows the integration fixes against the session branch.
        let diff = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid}/cards/{}/diff", int_card.id),
            Value::Null,
        )
        .await?;
        let files = diff["files"].as_array().ok_or("no diff files")?;
        assert!(
            files.iter().any(|f| f["path"] == "shared.txt"),
            "expected shared.txt in integration diff: {diff}"
        );
        let _ = gates;

        // Restart while the Integration card waits in Human Review: one card, one open gate.
        b.restart(&sid).await?;
        let (s_after, gates_after) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.cards
                .iter()
                .any(|c| c.id == int_card.id && c.column == BoardColumn::HumanReview)
                && g.iter().any(|o| o.card_id.as_ref() == Some(&int_card.id))
        })
        .await?;
        assert_eq!(
            s_after
                .cards
                .iter()
                .filter(|c| c.kind == Some(CardKind::Integration))
                .count(),
            1
        );
        let int_gates: Vec<_> = gates_after
            .iter()
            .filter(|o| o.card_id.as_ref() == Some(&int_card.id))
            .collect();
        assert_eq!(int_gates.len(), 1);
        let g_int_1 = int_gates[0].clone();

        // Leave a draft review comment on the Integration card, then Send Back: draft promotes to
        // Open and Attempt 2 runs on the same branch with the note + open comment.
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{}/comments", int_card.id),
            json!({
                "path": "shared.txt",
                "commit_sha": head_1,
                "side": "New",
                "start_line": 1,
                "end_line": 1,
                "line_text": "from-integration",
                "body": "Keep shared.txt tidy.",
            }),
        )
        .await?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_int_1.gate_id),
            json!({
                "expected_version": g_int_1.version,
                "decision": GateDecision::SendBack { note: "Polish integration fix.".to_owned() },
            }),
        )
        .await?;

        let (s_re, gates_re) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.cards.iter().any(|c| {
                c.id == int_card.id
                    && c.column == BoardColumn::HumanReview
                    && c.sent_back_count == 1
            }) && g
                .iter()
                .any(|o| o.card_id.as_ref() == Some(&int_card.id) && o.gate_id != g_int_1.gate_id)
        })
        .await?;
        let head_2 = git(&b.ws, &["rev-parse", &int_branch])?;
        assert_ne!(head_1, head_2, "send back must commit on the same branch");
        git(&b.ws, &["merge-base", "--is-ancestor", &head_1, &head_2])?;
        let comments: Vec<flow_contracts::ReviewComment> = serde_json::from_value(
            send(
                b.d()?,
                Method::GET,
                &format!("/api/sessions/{sid}/cards/{}/comments", int_card.id),
                Value::Null,
            )
            .await?,
        )?;
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].state, ReviewCommentState::Open);
        let g_int_2 = gates_re
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&int_card.id))
            .ok_or("missing second int gate")?
            .clone();
        let _ = s_re;

        // Introduce a conflict on shared.txt on the session branch, then Approve: SentBackToFix
        // reruns the integration unit once to resolve the conflict and re-opens Human Review.
        let conflict_wt = b.ws.parent().ok_or("parent")?.join("sess-conflict");
        git(
            &b.ws,
            &[
                "worktree",
                "add",
                "-q",
                conflict_wt.to_str().ok_or("path")?,
                &sess_branch,
            ],
        )?;
        std::fs::write(conflict_wt.join("shared.txt"), "on-session\n")?;
        git(&conflict_wt, &["add", "shared.txt"])?;
        git(&conflict_wt, &["commit", "-q", "-m", "conflict on session"])?;
        git(
            &b.ws,
            &[
                "worktree",
                "remove",
                "--force",
                conflict_wt.to_str().ok_or("path")?,
            ],
        )?;

        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_int_2.gate_id),
            json!({
                "expected_version": g_int_2.version,
                "decision": GateDecision::Approve,
                "confirm_open_comments": true,
            }),
        )
        .await?;

        let (_, gates_resolved) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.cards.iter().any(|c| {
                c.id == int_card.id
                    && c.column == BoardColumn::HumanReview
                    && c.conflict_retry_used == Some(true)
            }) && g
                .iter()
                .any(|o| o.card_id.as_ref() == Some(&int_card.id) && o.gate_id != g_int_2.gate_id)
        })
        .await?;
        let g_int_3 = gates_resolved
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&int_card.id))
            .ok_or("missing third int gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_int_3.gate_id),
            json!({
                "expected_version": g_int_3.version,
                "decision": GateDecision::Approve,
                "confirm_open_comments": true,
            }),
        )
        .await?;

        // Integration card merges and goes Done, Round 1 delivers, and Round 2 starts with B!
        let (s_r2, gates_r2) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.current_round == 2
                && s.cards
                    .iter()
                    .any(|c| c.id == b_id && c.column == BoardColumn::HumanReview)
                && g.iter()
                    .any(|o| o.card_id.as_ref() == Some(&b_id) && o.gate_id != g_b_r1_id)
        })
        .await?;
        assert_eq!(
            s_r2.cards
                .iter()
                .find(|c| c.id == int_card.id)
                .map(|c| c.column),
            Some(BoardColumn::Done)
        );
        assert_eq!(
            git(&b.ws, &["show", "main:shared.txt"])?,
            "resolved",
            "Round 1 integration fix must be merged and delivered into main"
        );
        let g_b = gates_r2
            .iter()
            .rev()
            .find(|o| o.card_id.as_ref() == Some(&b_id))
            .ok_or("missing B gate in round 2")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_b.gate_id),
            json!({"expected_version": g_b.version, "decision": GateDecision::Approve}),
        )
        .await?;

        // Round 2's 5 Integration also runs with INTEGRATION_ASK_FIX and opens C-2's gate.
        let (_, r2_int_gates) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.cards.iter().any(|c| {
                c.kind == Some(CardKind::Integration)
                    && c.round == 2
                    && c.column == BoardColumn::HumanReview
                    && g.iter().any(|o| o.card_id.as_ref() == Some(&c.id))
            })
        })
        .await?;
        let g_int_r2 = r2_int_gates
            .iter()
            .rev()
            .find(|o| o.card_id.as_ref() != Some(&b_id))
            .ok_or("missing round 2 integration gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_int_r2.gate_id),
            json!({"expected_version": g_int_r2.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (done, _) = wait_for(b.d()?, &b.ws, &sid, |s, _| {
            s.status == SessionStatus::Completed && !b.driving(&s.id)
        })
        .await?;
        let log = session_events(b.d()?, &b.ws, &sid).await?;
        assert!(log.iter().any(|e| matches!(
            e,
            SessionEvent::CardMoved {
                card_id,
                reason: Some(CardMoveReason::SentBackToFix),
                ..
            } if card_id == &int_card.id
        )));
        assert!(log.iter().any(|e| matches!(
            e,
            SessionEvent::CardMerged {
                card_id,
                outcome: MergeOutcome::Merged { .. },
            } if card_id == &int_card.id
        )));
        assert_eq!(
            done.cards
                .iter()
                .filter(|c| c.kind == Some(CardKind::Integration))
                .count(),
            2
        );
        Ok(())
    }
    .await;

    b.shutdown().await;
    outcome
}

#[tokio::test]
async fn unfixed_integration_leaves_regression_card_survives_restart_builds_in_round_two_and_scrubs_or_blocks()
-> TestResult {
    let mut b = setup_bench().await?;
    let outcome = async {
        // 1. Loop runs out in Round 1 -> preselected Regression card keeps its branch, survives
        //    restart, is built through the per-card line in Round 2, and Round 2 integrates clean.
        let created = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id,
                "flow_id": TEAM_V8,
                "title": "Regression Round",
                "brief": "Integration QA rejects round 1.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "max_rounds": 2,
                "turns": [],
                "cards_by": "user",
            }),
        )
        .await?;
        let sid = created["id"].as_str().ok_or("no sid")?.to_owned();
        let a_id = add_work_card(b.d()?, &sid, "A", "backend").await?;

        let (_, gates) = wait_for(b.d()?, &b.ws, &sid, |_, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&a_id))
        })
        .await?;
        let g_a = gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&a_id))
            .ok_or("missing A gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_a.gate_id),
            json!({"expected_version": g_a.version, "decision": GateDecision::Approve}),
        )
        .await?;

        // Wait until Round 2 picks up the Regression card through 3 Implementation and opens its
        // 4 Review gate.
        let (s_r2, gates_r2) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.current_round == 2
                && s.cards.iter().any(|c| {
                    c.kind == Some(CardKind::Regression)
                        && c.column == BoardColumn::HumanReview
                        && g.iter().any(|o| o.card_id.as_ref() == Some(&c.id))
                })
        })
        .await?;
        let reg = s_r2
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Regression))
            .ok_or("missing regression card")?
            .clone();
        assert_eq!(reg.preselected, Some(true));
        assert!(reg.brief.contains("Integration did not pass. Last finding:"));
        let reg_branch = reg.branch_name.clone().ok_or("missing regression branch")?;
        // Kept branch: Round 1 integration fix + Round 2 per-card implementation -> >= 2 commits
        // ahead of the session branch before merge!
        let sess_branch = session_branch_name(&s_r2.id);
        let ahead: u32 = git(
            &b.ws,
            &["rev-list", "--count", &format!("{sess_branch}..{reg_branch}")],
        )?
        .parse()?;
        assert!(
            ahead >= 2,
            "regression card must build on its kept integration branch (ahead={ahead})"
        );
        // Round 1 must NOT have delivered into main because integration was NotFixed.
        let status_mid = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid}/delivery-status"),
            Value::Null,
        )
        .await?;
        assert_eq!(status_mid[0]["delivered"], json!([]));
        let _ = gates_r2;

        // Restart daemon: Regression card stays a Regression card with its open gate, no extra card.
        b.restart(&sid).await?;
        let (s_re, gates_re) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.cards
                .iter()
                .any(|c| c.id == reg.id && c.kind == Some(CardKind::Regression))
                && g.iter().any(|o| o.card_id.as_ref() == Some(&reg.id))
        })
        .await?;
        assert_eq!(s_re.cards.len(), 2, "expected only A and the Regression card");
        let g_reg = gates_re
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&reg.id))
            .ok_or("missing reg gate after restart")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_reg.gate_id),
            json!({"expected_version": g_reg.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (done, _) = wait_for(b.d()?, &b.ws, &sid, |s, _| {
            s.status == SessionStatus::Completed && !b.driving(&s.id)
        })
        .await?;
        assert_eq!(card(&done, &reg.code)?.column, BoardColumn::Done);
        let log = session_events(b.d()?, &b.ws, &sid).await?;
        assert_eq!(
            log.iter()
                .filter(|e| matches!(e, SessionEvent::CardBecameRegression { card_id, round: 1, .. } if card_id == &reg.id))
                .count(),
            1
        );
        let status_end = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid}/delivery-status"),
            Value::Null,
        )
        .await?;
        assert_eq!(status_end[0]["undelivered"], json!([]));
        assert_eq!(
            status_end[0]["unverified_by_integration"],
            json!(false),
            "Round 2 clean integration of Round 1 Regression must transitively verify Round 1 card: {status_end}"
        );

        // 2. Secret finding is scrubbed, and a switched-off owner moves the Regression card to
        //    Blocked with a plain sentence (CR-D2-0238-01), surviving a restart.
        let created2 = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id,
                "flow_id": TEAM_V8,
                "title": "Blocked Regression",
                "brief": "Integration QA rejects round 1.\nIntegration QA leaks a secret finding.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::Manual,
                "max_rounds": 2,
                "turns": [],
                "cards_by": "user",
            }),
        )
        .await?;
        let sid2 = created2["id"].as_str().ok_or("no sid2")?.to_owned();
        let a2_id = add_work_card(b.d()?, &sid2, "A", "backend").await?;
        let (_, gates2) = wait_for(b.d()?, &b.ws, &sid2, |s, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&a2_id)) && !b.driving(&s.id)
        })
        .await?;
        // Switch Backend Dev off on the launch snapshot column while idle at 4 Review before integration.
        {
            let store = b.d()?.state().workspaces.open(&b.ws).await?;
            sqlx::query(
                "UPDATE sessions
                 SET launch_snapshot_json = json_set(launch_snapshot_json, '$.disabled_node_ids', json('[\"agent-backend-dev\"]'))
                 WHERE id = ?1",
            )
            .bind(&sid2)
            .execute(store.db().pool())
            .await?;
        }
        let g_a2 = gates2
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&a2_id))
            .ok_or("missing A2 gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/decide", g_a2.gate_id),
            json!({"expected_version": g_a2.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (s_blk, _) = wait_for(b.d()?, &b.ws, &sid2, |s, _| {
            s.cards.iter().any(|c| {
                c.kind == Some(CardKind::Regression) && c.column == BoardColumn::Blocked
            }) && !b.driving(&s.id)
        })
        .await?;
        let blk_reg = s_blk
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Regression))
            .ok_or("no blocked regression")?
            .clone();
        assert!(
            !serde_json::to_string(&s_blk)?.contains("sk-ant-"),
            "secret finding must never be stored on the session"
        );
        assert!(
            blk_reg
                .brief
                .contains(flow_engine::secret_mask::SECRET_REMOVED_MARK)
        );
        let log2 = session_events(b.d()?, &b.ws, &sid2).await?;
        for ev in &log2 {
            assert!(
                !serde_json::to_string(ev)?.contains("sk-ant-"),
                "secret finding must never appear in the event log: {ev:?}"
            );
        }
        assert!(log2.iter().any(|e| matches!(
            e,
            SessionEvent::CardBecameRegression { card_id, finding, .. }
                if card_id == &blk_reg.id
                    && finding.contains(flow_engine::secret_mask::SECRET_REMOVED_MARK)
        )));
        assert!(log2.iter().any(|e| matches!(
            e,
            SessionEvent::CardMoved {
                card_id,
                to: BoardColumn::Blocked,
                reason: Some(CardMoveReason::Failed),
                comment: Some(why),
                ..
            } if card_id == &blk_reg.id && why.contains("Backend Dev is switched off")
        )));

        b.restart(&sid2).await?;
        let s_blk_after: Session = serde_json::from_value(
            send(b.d()?, Method::GET, &format!("/api/sessions/{sid2}"), Value::Null).await?,
        )?;
        let after_reg = card(&s_blk_after, &blk_reg.code)?;
        assert_eq!(
            (after_reg.kind, after_reg.column),
            (Some(CardKind::Regression), BoardColumn::Blocked)
        );
        Ok(())
    }
    .await;

    b.shutdown().await;
    outcome
}

#[tokio::test]
async fn follow_ups_land_in_backlog_once_never_hold_round_and_yolo_approves_fixes() -> TestResult {
    let mut b = setup_bench().await?;
    let outcome = async {
        // 1. YOLO session: failing integration check -> fix -> verifier approves with follow_ups ->
        //    FollowUp cards land in Backlog, YOLO approves the Integration card's fixes, merges,
        //    delivers, and closes the round without picking FollowUp cards.
        let created = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id,
                "flow_id": TEAM_V8,
                "title": "YOLO Fixes & Follow-ups",
                "brief": "Integration QA asks for a fix once.\nINTEGRATION_FOLLOW_UP: Tighten CORS | Lock origins.\nINTEGRATION_FOLLOW_UP: Audit logs | Record edits. | fld_extra",
                "yolo_enabled": true,
                "yolo": {"auto_resolve_gates": ["approve_card", "select_items"]},
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "max_rounds": 2,
                "turns": [],
                "cards_by": "user",
            }),
        )
        .await?;
        let sid = created["id"].as_str().ok_or("no sid")?.to_owned();
        let a_id = add_work_card(b.d()?, &sid, "A", "backend").await?;

        let (done, open_gates) = wait_for(b.d()?, &b.ws, &sid, |s, _| {
            s.status == SessionStatus::Completed && !b.driving(&s.id)
        })
        .await?;
        assert!(open_gates.is_empty());
        assert_eq!(done.current_round, 1, "FollowUp cards must never trigger Round 2");
        let int_card = done
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Integration))
            .ok_or("missing integration card")?;
        assert_eq!(int_card.column, BoardColumn::Done);
        assert_eq!(int_card.auto_approved, Some(true));

        let follow_ups: Vec<_> = done
            .cards
            .iter()
            .filter(|c| c.kind == Some(CardKind::FollowUp))
            .collect();
        assert_eq!(follow_ups.len(), 2);
        for fu in &follow_ups {
            assert_eq!(fu.column, BoardColumn::Backlog);
            assert_eq!(fu.related_card_ids, Some(vec![int_card.id.clone()]));
        }
        assert_eq!(follow_ups[0].title, "Tighten CORS");
        assert_eq!(follow_ups[1].title, "Audit logs");
        assert_eq!(follow_ups[1].folder_id.as_deref(), Some("fld_extra"));

        // Plan preselection excludes FollowUp cards.
        let plan = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid}/plan"),
            Value::Null,
        )
        .await?;
        assert!(
            plan["preselected_codes"]
                .as_array()
                .is_none_or(Vec::is_empty),
            "FollowUp cards must not be preselected: {plan}"
        );

        let log = session_events(b.d()?, &b.ws, &sid).await?;
        assert!(log.iter().any(|e| matches!(
            e,
            SessionEvent::CardMerged {
                card_id,
                outcome: MergeOutcome::Merged { .. },
            } if card_id == &int_card.id
        )));
        assert_eq!(
            log.iter()
                .filter(|e| matches!(e, SessionEvent::FollowUpCardAdded { from_card_id, .. } if from_card_id == &int_card.id))
                .count(),
            2
        );
        let status = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid}/delivery-status"),
            Value::Null,
        )
        .await?;
        assert!(
            status[0]["delivered"]
                .as_array()
                .is_some_and(|arr| arr.contains(&json!(a_id)) && arr.contains(&json!(int_card.id))),
            "both A and the merged Integration fixes must be delivered: {status}"
        );

        // 2. Restart + second pass (Send Back) adds zero duplicate FollowUp cards, and a FollowUp
        //    card a person selects for the next round runs like any card.
        let created2 = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id,
                "flow_id": TEAM_V8,
                "title": "Follow-up Dedup & Selection",
                "brief": "Integration QA asks for a fix once.\nWrite shared.txt with: from-round-1\nINTEGRATION_FOLLOW_UP: Tighten CORS | Lock origins.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::Manual,
                "max_rounds": 1,
                "turns": [],
            }),
        )
        .await?;
        let sid2 = created2["id"].as_str().ok_or("no sid2")?.to_owned();
        let (s_plan, plan_gates) = wait_for(b.d()?, &b.ws, &sid2, |s, g| {
            !s.cards.is_empty() && g.iter().any(|o| o.kind == flow_contracts::GateKind::SelectItems)
        })
        .await?;
        let a2_id = card(&s_plan, "K-1")?.id.clone();
        let sel1 = plan_gates
            .iter()
            .find(|o| o.kind == flow_contracts::GateKind::SelectItems)
            .ok_or("missing SelectItems gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/select-cards", sel1.gate_id),
            json!({"expected_version": sel1.version, "card_ids": [a2_id]}),
        )
        .await?;
        let (_, gates2) = wait_for(b.d()?, &b.ws, &sid2, |_, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&a2_id))
        })
        .await?;
        let g_a2 = gates2
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&a2_id))
            .ok_or("missing A2 gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/decide", g_a2.gate_id),
            json!({"expected_version": g_a2.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (s_hr, _) = wait_for(b.d()?, &b.ws, &sid2, |s, g| {
            s.cards.iter().any(|c| {
                c.kind == Some(CardKind::Integration)
                    && c.column == BoardColumn::HumanReview
                    && g.iter().any(|o| o.card_id.as_ref() == Some(&c.id))
            })
        })
        .await?;
        let int2_id = s_hr
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Integration))
            .ok_or("no int2")?
            .id
            .clone();

        // Restart rebuilds and re-runs end_integration_unit -> still 1 FollowUp card.
        b.restart(&sid2).await?;
        let (_, gates_after) = wait_for(b.d()?, &b.ws, &sid2, |_, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&int2_id))
        })
        .await?;
        let g1 = gates_after
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&int2_id))
            .ok_or("no g1")?
            .clone();

        // Send back runs Attempt 2 (which emits the same follow_ups again) -> still 1 FollowUp card!
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/decide", g1.gate_id),
            json!({
                "expected_version": g1.version,
                "decision": GateDecision::SendBack { note: "Recheck.".to_owned() },
            }),
        )
        .await?;
        let (_, gates_re) = wait_for(b.d()?, &b.ws, &sid2, |_, g| {
            g.iter()
                .any(|o| o.card_id.as_ref() == Some(&int2_id) && o.gate_id != g1.gate_id)
        })
        .await?;
        let g2 = gates_re
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&int2_id))
            .ok_or("no g2")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/decide", g2.gate_id),
            json!({"expected_version": g2.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (done2, _) = wait_for(b.d()?, &b.ws, &sid2, |s, _| {
            s.status == SessionStatus::Completed && !b.driving(&s.id)
        })
        .await?;
        assert_eq!(
            done2
                .cards
                .iter()
                .filter(|c| c.kind == Some(CardKind::FollowUp))
                .count(),
            1
        );
        let log2 = session_events(b.d()?, &b.ws, &sid2).await?;
        assert_eq!(
            log2.iter()
                .filter(|e| matches!(e, SessionEvent::FollowUpCardAdded { .. }))
                .count(),
            1
        );

        // Reopen into Round 2 at a selection gate via a delivery conflict (`bring-target`), verify
        // the FollowUp card is not preselected, select it explicitly, and verify it builds to Done.
        let fu2 = done2
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::FollowUp))
            .ok_or("missing follow-up card")?
            .clone();
        std::fs::write(b.ws.join("shared.txt"), "on-main\n")?;
        git(&b.ws, &["add", "shared.txt"])?;
        git(&b.ws, &["commit", "-q", "-m", "main shared"])?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/deliver"),
            json!({"folder_id": b.folder_id}),
        )
        .await?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/folders/{}/bring-target", b.folder_id),
            json!({}),
        )
        .await?;
        let (_, sel2_gates) = wait_for(b.d()?, &b.ws, &sid2, |_, g| {
            g.iter().any(|o| o.kind == flow_contracts::GateKind::SelectItems)
        })
        .await?;
        let plan2 = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid2}/plan"),
            Value::Null,
        )
        .await?;
        assert!(
            !plan2["preselected_codes"]
                .as_array()
                .is_some_and(|arr| arr.contains(&json!(fu2.code))),
            "FollowUp card must not be preselected: {plan2}"
        );
        let sel2 = sel2_gates
            .iter()
            .find(|o| o.kind == flow_contracts::GateKind::SelectItems)
            .ok_or("missing round 2 SelectItems gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/select-cards", sel2.gate_id),
            json!({"expected_version": sel2.version, "card_ids": [fu2.id]}),
        )
        .await?;
        let (_, fu_gates) = wait_for(b.d()?, &b.ws, &sid2, |_, g| {
            g.iter().any(|o| o.card_id.as_ref() == Some(&fu2.id))
        })
        .await?;
        let g_fu = fu_gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&fu2.id))
            .ok_or("missing FollowUp review gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid2}/gates/{}/decide", g_fu.gate_id),
            json!({"expected_version": g_fu.version, "decision": GateDecision::Approve}),
        )
        .await?;
        let (int_r2_hr, int_r2_gates) = wait_for(b.d()?, &b.ws, &sid2, |s, g| {
            s.cards.iter().any(|c| {
                c.kind == Some(CardKind::Integration)
                    && c.round == 2
                    && c.related_card_ids
                        .as_ref()
                        .is_some_and(|ids| ids.contains(&fu2.id))
                    && (c.column == BoardColumn::Done
                        || g.iter().any(|o| o.card_id.as_ref() == Some(&c.id)))
            })
        })
        .await?;
        let int_r2 = int_r2_hr
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Integration) && c.round == 2)
            .ok_or("missing round 2 Integration card for FollowUp")?;
        if let Some(g_int2) = int_r2_gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&int_r2.id))
        {
            send(
                b.d()?,
                Method::POST,
                &format!("/api/sessions/{sid2}/gates/{}/decide", g_int2.gate_id),
                json!({"expected_version": g_int2.version, "decision": GateDecision::Approve}),
            )
            .await?;
        }
        let int_r2_id = int_r2.id.clone();
        let (done3, _) = wait_for(b.d()?, &b.ws, &sid2, |s, _| {
            s.cards
                .iter()
                .any(|c| c.id == fu2.id && c.column == BoardColumn::Done)
                && s.cards
                    .iter()
                    .any(|c| c.id == int_r2_id && c.column == BoardColumn::Done)
                && !b.driving(&s.id)
        })
        .await?;
        assert_eq!(card(&done3, &fu2.code)?.column, BoardColumn::Done);
        assert!(
            done3.cards.iter().any(|c| {
                c.id == int_r2_id
                    && c.kind == Some(CardKind::Integration)
                    && c.round == 2
                    && c.column == BoardColumn::Done
                    && c.related_card_ids
                        .as_ref()
                        .is_some_and(|ids| ids.contains(&fu2.id))
            }),
            "selected FollowUp card must trigger Round 2 integration: {:?}",
            done3.cards
        );
        Ok(())
    }
    .await;

    b.shutdown().await;
    outcome
}

#[tokio::test]
async fn text_integration_verdict_adds_follow_ups_once_and_skips_active_duplicates_in_round_two()
-> TestResult {
    let mut b = setup_bench().await?;
    let outcome = async {
        let secret_folder = ["sk", "-", &"a1".repeat(14)].concat();
        let brief = format!(
            "Integration QA answers in text with follow-ups.\n\
             INTEGRATION_FOLLOW_UP: Tighten CORS | Lock origins.\n\
             INTEGRATION_FOLLOW_UP: Audit logs | Record edits. | fld_extra\n\
             INTEGRATION_FOLLOW_UP: Leaked folder | Drop me. | {secret_folder}"
        );
        let created = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id, "flow_id": TEAM_V8,
                "title": "Real Text Follow-ups", "brief": brief, "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::Manual, "max_rounds": 2,
                "turns": [], "cards_by": "user",
            }),
        )
        .await?;
        let sid = created["id"].as_str().ok_or("no sid")?.to_owned();
        let a_id = add_work_card(b.d()?, &sid, "A", "backend").await?;
        let b_id = add_work_card(b.d()?, &sid, "B", "backend").await?;

        // Settle Round 1: return B to Backlog for Round 2 and approve A.
        let (_, r1_gates) = wait_for(b.d()?, &b.ws, &sid, |_, g| {
            [&a_id, &b_id]
                .into_iter()
                .all(|id| g.iter().any(|o| o.card_id.as_ref() == Some(id)))
        })
        .await?;
        let g_a = r1_gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&a_id))
            .ok_or("no A gate")?;
        let g_b_r1 = r1_gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&b_id))
            .ok_or("no B gate")?
            .gate_id
            .clone();
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{b_id}/return"),
            json!({}),
        )
        .await?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_a.gate_id),
            json!({"expected_version": g_a.version, "decision": GateDecision::Approve}),
        )
        .await?;

        // Round 1's text verdict adds both FollowUp cards to Backlog and advances to Round 2 on B.
        let (s_r2, r2_gates) = wait_for(b.d()?, &b.ws, &sid, |s, g| {
            s.current_round == 2
                && g.iter()
                    .any(|o| o.card_id.as_ref() == Some(&b_id) && o.gate_id != g_b_r1)
        })
        .await?;
        let int_r1 = s_r2
            .cards
            .iter()
            .find(|c| c.kind == Some(CardKind::Integration) && c.round == 1)
            .ok_or("no round 1 int card")?
            .id
            .clone();
        assert_eq!(
            s_r2.cards
                .iter()
                .filter(|c| c.kind == Some(CardKind::FollowUp))
                .count(),
            2
        );

        // Approve B in Round 2 -> Round 2 Integration proposes the same two follow-ups in text
        // form, skips both because their FollowUp cards are not Done, and finishes cleanly.
        let g_b_r2 = r2_gates
            .iter()
            .rev()
            .find(|o| o.card_id.as_ref() == Some(&b_id))
            .ok_or("no B r2 gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_b_r2.gate_id),
            json!({"expected_version": g_b_r2.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (done, open_gates) = wait_for(b.d()?, &b.ws, &sid, |s, _| {
            s.status == SessionStatus::Completed && !b.driving(&s.id)
        })
        .await?;
        assert!(open_gates.is_empty());
        assert_eq!(
            done.cards
                .iter()
                .filter(|c| c.kind == Some(CardKind::Integration) && c.column == BoardColumn::Done)
                .count(),
            2
        );
        let fus: Vec<_> = done
            .cards
            .iter()
            .filter(|c| c.kind == Some(CardKind::FollowUp))
            .collect();
        assert_eq!(
            fus.iter()
                .map(|c| (
                    c.title.as_str(),
                    c.folder_id.as_deref(),
                    c.column,
                    &c.related_card_ids
                ))
                .collect::<Vec<_>>(),
            vec![
                (
                    "Tighten CORS",
                    None,
                    BoardColumn::Backlog,
                    &Some(vec![int_r1.clone()])
                ),
                (
                    "Audit logs",
                    Some("fld_extra"),
                    BoardColumn::Backlog,
                    &Some(vec![int_r1])
                ),
            ]
        );
        let log = session_events(b.d()?, &b.ws, &sid).await?;
        assert_eq!(
            log.iter()
                .filter(|e| matches!(e, SessionEvent::FollowUpCardAdded { .. }))
                .count(),
            2
        );
        Ok(())
    }
    .await;

    b.shutdown().await;
    outcome
}

#[tokio::test]
async fn stopped_at_limit_delivers_cleanly_integrated_cards_under_after_each_round() -> TestResult {
    let mut b = setup_bench().await?;
    let outcome = async {
        let created = send(
            b.d()?,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": b.project_id,
                "flow_id": TEAM_V8,
                "title": "StoppedAtLimit Delivery",
                "brief": "Build A and return B at round limit.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "max_rounds": 1,
                "turns": [],
                "cards_by": "user",
            }),
        )
        .await?;
        let sid = created["id"].as_str().ok_or("no sid")?.to_owned();
        let a_id = add_work_card(b.d()?, &sid, "A", "backend").await?;
        let b_id = add_work_card(b.d()?, &sid, "B", "backend").await?;

        let (_, gates) = wait_for(b.d()?, &b.ws, &sid, |_, g| {
            [&a_id, &b_id]
                .into_iter()
                .all(|id| g.iter().any(|o| o.card_id.as_ref() == Some(id)))
        })
        .await?;
        let g_a = gates
            .iter()
            .find(|o| o.card_id.as_ref() == Some(&a_id))
            .ok_or("no A gate")?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{b_id}/return"),
            json!({}),
        )
        .await?;
        send(
            b.d()?,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", g_a.gate_id),
            json!({"expected_version": g_a.version, "decision": GateDecision::Approve}),
        )
        .await?;

        let (stopped, _) = wait_for(b.d()?, &b.ws, &sid, |s, _| {
            s.status == SessionStatus::StoppedAtLimit && !b.driving(&s.id)
        })
        .await?;
        assert_eq!(card(&stopped, "A")?.column, BoardColumn::Done);
        let status = send(
            b.d()?,
            Method::GET,
            &format!("/api/sessions/{sid}/delivery-status"),
            Value::Null,
        )
        .await?;
        assert!(
            status[0]["delivered"]
                .as_array()
                .is_some_and(|arr| arr.contains(&json!(a_id))),
            "cleanly integrated card A must be delivered on StoppedAtLimit: {status}"
        );
        Ok(())
    }
    .await;

    b.shutdown().await;
    outcome
}
