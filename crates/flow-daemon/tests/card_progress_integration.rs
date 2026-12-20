#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! What a session read derives of its card work, over a fake CLI: the select gate refuses a
//! card whose prerequisite is neither Done nor chosen, naming both; while the chosen cards
//! build, the read shows the build node with its cards and the build turn's progress; after
//! the work is done every chosen card has moved on. Neither value is ever in the stored
//! session, after a read or after a write of the driver. On the shipped team over its fake
//! CLI, a card whose run fails is Blocked with a plain sentence and holds no step, and a card
//! whose prerequisite is returned to the Backlog is Blocked naming it (WORK-06).

mod support;

use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentProfile, BoardColumn, CardMoveReason, CliProviderDetector, EventFilter,
    EventPayload, EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, Session, SessionEvent, SessionId, SessionStatus, TurnCardProgress, TurnStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, WorkspaceStore,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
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
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    match send(d, m, uri, body).await? {
        (status, value) if status.is_success() => Ok(value),
        (status, value) => Err(format!("{uri}: {status} {value}").into()),
    }
}

/// Reads the session until `done` holds (bounded), checking each time that the store keeps
/// none of what the read derived.
async fn wait_for(
    d: &RunningDaemon,
    store: &WorkspaceStore,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..900 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        let raw: String = sqlx::query_scalar("SELECT session_json FROM sessions WHERE id = ?1")
            .bind(sid)
            .fetch_one(store.db().pool())
            .await?;
        for key in ["active_nodes", "card_progress"] {
            assert!(!raw.contains(key), "{key} stored: {raw}");
        }
        if done(&s) {
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

#[tokio::test]
async fn the_read_shows_the_cards_at_work_and_the_select_gate_wants_their_prerequisites()
-> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"K-1","title":"One","brief":"x"},{"code":"K-2","title":"Two","brief":"y","depends_on_codes":["K-1"]},{"code":"K-3","title":"Three","brief":"z"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*MAKE_CARDS*) printf '%s\\n' '{cards}' ;;\n\
         *) n=0; while [ ! -f '{}/go' ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n+1)); done; echo built ;;\nesac\n",
        dirs.2.path().display()
    );
    let cli = dirs.2.path().join("hermes");
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    for (id, prompt) in [("agt_cards", "MAKE_CARDS"), ("agt_build", "BUILD")] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(
            &d.state().db,
            dirs.0.path(),
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    let node = |n: &str, a: &str, t: &str, x: i32| json!({"node_id": n, "label": n, "agent_id": a, "turn_id": t, "position": {"x": x, "y": 0}});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_progress", "name": "progress", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards", "gate": {"kind": "select_items"}},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}],
        "agents": [node("n_plan", "agt_cards", "plan", 1), node("n_build", "agt_build", "build", 2)],
        "connections": [{"id": "e0", "from_node": "start", "from_port": "out", "to_node": "n_plan", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e1", "from_node": "n_plan", "from_port": "text", "to_node": "n_build", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
        "inputs": [], "loops": [],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(&d, Method::POST, "/api/flows", graph).await?;
    let project = json!({"name": "P", "description": "", "root_path": dirs.1.path()});
    let project = ok(&d, Method::POST, "/api/projects", project).await?;
    let launch = json!({"project_id": project["id"], "flow_id": "flw_progress", "title": "s", "brief": "Goal", "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let s = ok(&d, Method::POST, "/api/sessions", launch).await?;
    let sid = s["id"].as_str().ok_or("no id")?.to_owned();
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let s = wait_for(&d, &store, &sid, |s| {
        s.status == SessionStatus::NeedsYou && s.cards.len() == 3
    })
    .await?;
    // Nothing is chosen while the selection gate waits: no turn shows progress.
    assert!(
        s.turns.iter().all(|t| t.card_progress.is_none()),
        "{:?}",
        s.turns
    );
    let id = |code: &str| {
        s.cards
            .iter()
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
            .ok_or("no card")
    };
    let (k1, k2, k3) = (id("K-1")?, id("K-2")?, id("K-3")?);
    let gates = store
        .db()
        .list_gates(Some(&SessionId::new(sid.as_str())))
        .await?;
    let (gate, _) = gates
        .into_iter()
        .find(|(_, open)| *open)
        .ok_or("no open gate")?;
    let select = format!("/api/sessions/{sid}/gates/{}/select-cards", gate.gate_id);
    // K-2 waits for K-1, which is on the board, not Done and not chosen.
    let body = json!({"expected_version": gate.version, "card_ids": [k2, k3]});
    let (status, env) = send(&d, Method::POST, &select, body).await?;
    let detail = env["detail"].as_str().unwrap_or_default();
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{env}");
    assert!(detail.contains("K-2") && detail.contains("K-1"), "{env}");
    let body = json!({"expected_version": gate.version, "card_ids": [k1, k3]});
    ok(&d, Method::POST, &select, body).await?;
    // While they build, the build node shows the cards at work and the turn its progress.
    let s = wait_for(&d, &store, &sid, |s| s.active_nodes.is_some()).await?;
    let active = s.active_nodes.clone().unwrap_or_default();
    let [build] = active.as_slice() else {
        return Err(format!("one active node expected: {active:?}").into());
    };
    let mut sorted = build.card_ids.clone();
    sorted.sort();
    assert_eq!(
        (build.node_id.0.as_str(), &build.card_ids),
        ("n_build", &sorted)
    );
    assert_eq!(build.active_count as usize, build.card_ids.len());
    assert!(
        build.card_ids.iter().all(|c| [&k1, &k3].contains(&c)),
        "{active:?}"
    );
    let progress = |s: &Session| {
        s.turns
            .iter()
            .map(|t| (t.title.clone(), t.card_progress))
            .collect::<Vec<_>>()
    };
    let at_work = Some(TurnCardProgress {
        moved_on: 0,
        selected: 2,
    });
    assert_eq!(
        progress(&s),
        vec![("plan".to_owned(), None), ("build".to_owned(), at_work)]
    );
    std::fs::write(dirs.2.path().join("go"), "")?;
    let s = wait_for(&d, &store, &sid, |s| s.status == SessionStatus::Completed).await?;
    let done = Some(TurnCardProgress {
        moved_on: 2,
        selected: 2,
    });
    assert_eq!(
        (s.active_nodes.clone(), progress(&s)),
        (
            None,
            vec![("plan".to_owned(), None), ("build".to_owned(), done)]
        )
    );
    d.shutdown().await;
    Ok(())
}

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

fn git(dir: &std::path::Path, args: &[&str]) -> TestResult {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    out.status
        .success()
        .then_some(())
        .ok_or_else(|| format!("git {args:?}: {out:?}").into())
}

/// The shipped team over its fake CLI (`tests/fixtures/fake-standard-team.mjs`) in a Git
/// workspace. A (passes), C (its developer cannot build it) and D (waits for A): C ends Blocked
/// with a plain sentence and holds no step, so Implementation completes and Review runs and
/// waits for the person at its gate; then A is returned to the Backlog while D waits, and D is
/// Blocked by the run naming A, and stays so. The next round takes A up; after it the session
/// waits for the person naming C and D (never Completed), and C returned is tried again.
#[tokio::test]
async fn a_blocked_card_holds_no_step_and_a_card_whose_prerequisite_is_returned_is_blocked()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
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
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let outcome = blocked_cards(&d, &ws).await;
    d.shutdown().await;
    outcome
}

async fn blocked_cards(d: &RunningDaemon, ws: &std::path::Path) -> TestResult {
    let project = json!({"name": "Notes", "description": "", "root_path": ws});
    let project = ok(d, Method::POST, "/api/projects", project).await?;
    let launch = json!({"project_id": project["id"], "flow_id": "tpl_software_factory", "title": "Notes",
        "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user", "max_rounds": 3});
    let s = ok(d, Method::POST, "/api/sessions", launch).await?;
    let sid = s["id"].as_str().ok_or("no id")?.to_owned();
    let cards = [
        ("A", "It works.", vec![]),
        ("C", "The developer cannot build this card.", vec![]),
        ("D", "It works.", vec!["A"]),
    ];
    for (code, criteria, deps) in cards {
        let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
            "acceptance_criteria": criteria, "column": "Backlog", "tags": ["backend"], "depends_on_codes": deps});
        ok(d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
    }
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let column =
        |s: &Session, code: &str| (s.cards.iter()).find(|c| c.code == code).map(|c| c.column);
    let turn = |s: &Session, title: &str| {
        (s.turns.iter())
            .find(|t| t.title == title)
            .map(|t| t.status)
    };
    // C failed and is Blocked; Implementation completed without it and Review waits at its gate.
    let s = wait_for(d, &store, &sid, |s| {
        column(s, "C") == Some(BoardColumn::Blocked)
            && turn(s, "3 Implementation") == Some(TurnStatus::Done)
            && turn(s, "4 Review") == Some(TurnStatus::WaitingForYou)
    })
    .await?;
    assert_eq!(
        (column(&s, "A"), column(&s, "D")),
        (Some(BoardColumn::HumanReview), Some(BoardColumn::Backlog))
    );
    assert_eq!(s.status, SessionStatus::NeedsYou);
    let moves = |log: &[flow_contracts::StoredEvent], code: &str| {
        let id = (s.cards.iter())
            .find(|c| c.code == code)
            .map(|c| c.id.clone());
        let moved = log.iter().filter_map(|e| match &e.payload {
            EventPayload::Session(SessionEvent::CardMoved {
                card_id,
                from,
                to,
                by,
                reason,
                comment,
                ..
            }) if Some(card_id) == id.as_ref() => {
                Some((*from, *to, by.clone(), *reason, comment.clone()))
            }
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        });
        moved.collect::<Vec<_>>()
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
    let failed = moves(&log, "C").pop().ok_or("C never moved")?;
    let plain = Some("Its agent's run ended with an error.".to_owned());
    let want = (
        BoardColumn::InProgress,
        BoardColumn::Blocked,
        Actor::System,
        Some(CardMoveReason::Failed),
        plain,
    );
    assert_eq!(failed, want);
    // The engine's own words stay in the failed attempt's error.
    let c = (s.cards.iter())
        .find(|c| c.code == "C")
        .ok_or("no C")?
        .id
        .clone();
    let cps = store.db().list_checkpoints(&s.id).await?;
    let error =
        (cps.iter()).find_map(|cp| cp.error.clone().filter(|_| cp.card_id.as_ref() == Some(&c)));
    assert!(
        error.is_some_and(|e| e.contains("exited with status 1")),
        "{cps:?}"
    );
    // A is returned while D waits for it: the run moves D to Blocked, naming A.
    let a = (s.cards.iter())
        .find(|c| c.code == "A")
        .ok_or("no A")?
        .id
        .clone();
    ok(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards/{a}/return"),
        json!({}),
    )
    .await?;
    let s = wait_for(d, &store, &sid, |s| {
        column(s, "D") == Some(BoardColumn::Blocked)
    })
    .await?;
    let log = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    let (from, to, by, reason, comment) = moves(&log, "D").pop().ok_or("D never moved")?;
    let want = (
        BoardColumn::Backlog,
        BoardColumn::Blocked,
        Actor::System,
        Some(CardMoveReason::PrerequisiteBlocked),
    );
    assert_eq!((from, to, by, reason), want);
    let comment = comment.unwrap_or_default();
    assert!(
        comment.contains("A 'Card A'") && comment.contains("return it to the Backlog"),
        "{comment}"
    );
    assert_eq!(column(&s, "D"), Some(BoardColumn::Blocked));
    // The next round takes A up; once its review is approved and nothing else is left, the
    // session waits for the person naming the Blocked cards and never ends Completed over them.
    let held = |s: &Session| {
        s.status == SessionStatus::NeedsYou
            && column(s, "A") == Some(BoardColumn::Done)
            && (s.turns.iter()).any(|t| {
                t.title == "3 Implementation"
                    && t.status == TurnStatus::WaitingForYou
                    && (t.activity.iter()).any(|i| i.text.contains("cannot go on: C, D"))
            })
    };
    let s = approving(d, &store, &sid, held).await?;
    assert_ne!(s.status, SessionStatus::Completed);
    // The person returns C: the next round tries it again.
    let c = (s.cards.iter())
        .find(|c| c.code == "C")
        .ok_or("no C")?
        .id
        .clone();
    let uri = format!("/api/sessions/{sid}/cards/{c}/return");
    ok(d, Method::POST, &uri, json!({})).await?;
    let again = |cps: &[flow_contracts::SessionCheckpoint]| {
        (cps.iter()).any(|cp| cp.card_id.as_ref() == Some(&c) && cp.attempt.get() == 2)
    };
    for _ in 0..900 {
        if again(&store.db().list_checkpoints(&s.id).await?) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("C was never tried again".into())
}

/// Waits like [`wait_for`], approving each gate that opens on the way.
async fn approving(
    d: &RunningDaemon,
    store: &WorkspaceStore,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let id = flow_contracts::SessionId::new(sid);
    for _ in 0..900 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        if done(&s) {
            return Ok(s);
        }
        let gates = store.db().list_gates(Some(&id)).await?;
        if let Some(gate) = gates.into_iter().find_map(|(g, open)| open.then_some(g)) {
            let uri = format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id);
            let approve =
                json!({"expected_version": gate.version, "decision": {"decision": "approve"}});
            send(d, Method::POST, &uri, approve).await?;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}
