#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Crash recovery over several boots of one data folder and Git workspace: a clean shutdown
//! keeps the running node as a server-stopped cut run with its uncommitted changes, pauses the
//! session for the restart and lists it on the banner; a hard crash is reconciled the same way
//! at the next start. A resume (by the person, or by the auto-resume policy) picks up from the
//! cut run: the finished node never runs again and the cut one gets its changes back.

mod support;

use std::{os::unix::fs::PermissionsExt, process::Command, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    Actor, AgentProfile, CardExecutionState, CliProviderDetector, FlowConfigFile,
    FlowEngineBackend, HarnessDetection, HarnessId, LoginState, Session, SessionEvent,
    SessionStatus, WorkspacePaths,
    session_runtime::{CutRunReason, PauseReason},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Dirs = (TempDir, TempDir, TempDir);

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        // The same fake answers as Hermes (no resume) and as Codex (resumes its own sessions).
        ["Hermes", "Codex"]
            .map(|id| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.0.clone()),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .into()
    }
}

async fn call(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let bytes = to_bytes(d.router().oneshot(req).await?.into_body(), 4 << 20).await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn count(dirs: &Dirs, file: &str) -> usize {
    let log = std::fs::read_to_string(dirs.2.path().join(file)).unwrap_or_default();
    log.lines().count()
}

/// Boots a daemon whose fake CLI logs each call, notes when it finds `dirty.txt` and
/// `committed.txt` already in its folder, writes its call number into `round.txt` (chained nodes
/// share that file: the later node's number is kept), and from its second call on, while `slow`
/// exists, commits `committed.txt`, leaves `dirty.txt` and sleeps.
async fn boot(dirs: &Dirs) -> TestResult<RunningDaemon> {
    let cli = dirs.2.path().join("hermes");
    let script = format!(
        "#!/bin/sh\nb='{}'\necho x >> \"$b/calls\"\na=''; for x in \"$@\"; do [ \"$x\" = -- ] && break; a=\"$a $x\"; done; echo \"$a\" >> \"$b/argv\"\n[ -f dirty.txt ] && echo y >> \"$b/replayed\"\n[ -f committed.txt ] && echo y >> \"$b/committed\"\nwc -l < \"$b/calls\" > round.txt\n\
         if [ -f \"$b/slow\" ] && [ \"$(wc -l < \"$b/calls\")\" -ge 2 ]; then echo c > committed.txt; git add committed.txt; \
         git -c user.email=t@t -c user.name=t -c commit.gpgsign=false commit -qm c; echo d > dirty.txt; sleep 30 & echo $! > \"$b/pid\"; wait; fi\necho done\n",
        dirs.2.path().display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?)
}

/// Launches a one-step session of two chained nodes and waits until the second one sleeps.
async fn launch_until_cut(dirs: &Dirs) -> TestResult<(RunningDaemon, Session)> {
    launch_nodes_until_cut(dirs, &["n_a", "n_b"], None, HERMES).await
}

/// The harness and model of the launched nodes.
type Provider = (&'static str, &'static str);
const HERMES: Provider = ("Hermes", "hermes-default");

/// Launches a one-step session of `nodes` chained, inside one loop of `rounds` rounds when
/// given, and waits until the CLI sleeps.
async fn launch_nodes_until_cut(
    dirs: &Dirs,
    nodes: &[&str],
    rounds: Option<u32>,
    (provider, model): Provider,
) -> TestResult<(RunningDaemon, Session)> {
    let ws = dirs.1.path();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        Command::new("git").arg("-C").arg(ws).args(args).status()?;
    }
    std::fs::write(dirs.2.path().join("slow"), "")?;
    let d = boot(dirs).await?;
    let (mut agents, mut links, mut from) = (vec![], vec![], ("start", "out", "prompt"));
    let mut loops = vec![];
    if let Some(rounds) = rounds {
        loops.push(json!({"node_id": "rounds", "label": "rounds", "turn_id": "one", "member_node_ids": nodes,
            "policy": {"max_iterations": rounds, "max_duration_ms": null, "max_loop_tokens": null,
                "max_run_tokens": null, "break_on_quota_warning": false, "until_data": []},
            "position": {"x": 0, "y": 1}}));
        links.push(json!({"id": "e_rounds", "from_node": "start", "from_port": "out", "to_node": "rounds", "to_port": "in", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = ("rounds", "continue", "feedback");
    }
    let parent = rounds.map(|_| "rounds");
    for (i, &node) in nodes.iter().enumerate() {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": format!("agt_{node}"), "project_id": null, "name": node, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": provider, "model": model, "effort": null,
                "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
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
        agents.push(json!({"node_id": node, "label": node, "agent_id": format!("agt_{node}"), "turn_id": "one", "parent_loop_id": parent, "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e_{node}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": from.2, "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text", "prompt");
    }
    if rounds.is_some() {
        links.push(json!({"id": "e_back", "from_node": from.0, "from_port": "result", "to_node": "rounds", "to_port": "feedback", "kind": "LoopBack", "interaction": "OutputHandoff"}));
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_crash", "name": "crash", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": loops, "agents": agents, "connections": links,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    call(&d, Method::POST, "/api/flows", graph).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let project = call(&d, Method::POST, "/api/projects", project).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_crash", "title": "c", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let session: Session =
        serde_json::from_value(call(&d, Method::POST, "/api/sessions", req).await?)?;
    for _ in 0..300 {
        if std::fs::read_to_string(dirs.2.path().join("pid")).is_ok_and(|p| !p.trim().is_empty()) {
            return Ok((d, session));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the second node never slept".into())
}

async fn wait_status(d: &RunningDaemon, s: &Session, want: SessionStatus) -> TestResult<Session> {
    for _ in 0..300 {
        let got: Session = serde_json::from_value(
            call(
                d,
                Method::GET,
                &format!("/api/sessions/{}", s.id),
                Value::Null,
            )
            .await?,
        )?;
        if got.status == want {
            return Ok(got);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session never got {want:?}").into())
}

#[tokio::test]
async fn interrupted_sessions_pause_for_the_restart_and_resume_from_the_cut_run() -> TestResult {
    // (hard crash, auto-resume policy): a clean shutdown waits for the person; a hard crash with
    // the auto-resume policy resumes on its own.
    for (crash, auto) in [(false, false), (true, true)] {
        let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        let (d, s) = launch_until_cut(&dirs).await?;
        d.shutdown().await;
        let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
        let cuts = db.list_cut_runs(&s.id).await?;
        let cut: Vec<_> = cuts
            .iter()
            .map(|c| (c.node_id.as_str(), c.cut_reason))
            .collect();
        assert_eq!(cut, [("n_b", CutRunReason::Shutdown)]);
        assert!(
            cuts[0].patch_asset_hash.is_some(),
            "the dirty worktree is kept in the CAS"
        );
        let refs = Command::new("git")
            .arg("-C")
            .arg(dirs.1.path())
            .args(["for-each-ref", "--format=%(refname)", "refs/flows"])
            .output()?;
        let refs = String::from_utf8(refs.stdout)?;
        assert!(!refs.contains("/cut_base_"), "no ref pins the cut: {refs}");
        let paused = db.get_session(&s.id, None).await?.ok_or("no session")?;
        assert_eq!(
            (paused.status, paused.pause_reason.clone()),
            (SessionStatus::Paused, Some(PauseReason::Restart))
        );
        // A clean shutdown stops the work as it pauses the session.
        assert_eq!(
            paused.work_stopped_at_utc_ms,
            Some(paused.updated_at_utc_ms)
        );
        let notices: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM recovery_notices WHERE resolved_at_utc_ms IS NULL",
        )
        .fetch_one(db.pool())
        .await?;
        assert_eq!(notices, 1);
        if crash {
            // What a daemon killed mid-run leaves: the session and its run still running.
            for sql in [
                "DELETE FROM cut_runs",
                "DELETE FROM recovery_notices",
                "UPDATE runs SET status = 'Running'",
                "UPDATE node_runs SET status = 'Running' WHERE node_id = 'n_b'",
            ] {
                sqlx::query(sql).execute(db.pool()).await?;
            }
            let mut running = paused.clone();
            (
                running.status,
                running.pause_reason,
                running.paused_at_utc_ms,
                running.work_stopped_at_utc_ms,
            ) = (SessionStatus::Running, None, None, None);
            db.update_session(&running, paused.updated_at_utc_ms)
                .await?;
        }
        let cp = db.list_checkpoints(&s.id).await?;
        assert!(cp.iter().any(|c| c.state == CardExecutionState::Running));
        db.pool().close().await;
        if auto {
            std::fs::write(
                dirs.0.path().join("settings.json"),
                r#"{"after_restart":"auto_resume"}"#,
            )?;
        }
        std::fs::remove_file(dirs.2.path().join("slow"))?;
        let d = boot(&dirs).await?;
        if !auto {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(
                count(&dirs, "calls"),
                2,
                "nothing starts before the person resumes"
            );
            call(
                &d,
                Method::POST,
                &format!("/api/sessions/{}/resume", s.id),
                json!({}),
            )
            .await?;
        }
        wait_status(&d, &s, SessionStatus::Completed).await?;
        // n_a ran once; n_b ran again once, with its cut changes (its commit too) replayed.
        let replayed = usize::from(!crash);
        assert_eq!(
            (
                count(&dirs, "calls"),
                count(&dirs, "replayed"),
                count(&dirs, "committed")
            ),
            (3, replayed, replayed)
        );
        let store = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await;
        let cuts = store?.list_cut_runs(&s.id).await?;
        assert_eq!(
            cuts.iter().map(|c| c.cut_reason).collect::<Vec<_>>(),
            [CutRunReason::Shutdown]
        );
        let by_system = SessionEvent::SessionResumed { by: Actor::System };
        let log = d.state().workspaces.open(dirs.1.path()).await?;
        let resumed = flow_contracts::EventStore::replay(
            log.db().event_store().as_ref(),
            &flow_contracts::EventFilter { session_id: Some(s.id.clone()), run_id: None },
            0,
            u32::MAX,
        )
        .await?
        .into_iter()
        .any(|e| matches!(e.payload, flow_contracts::EventPayload::Session(ref ev) if *ev == by_system));
        assert_eq!(resumed, auto);
        d.shutdown().await;
    }
    Ok(())
}

async fn resume(d: &RunningDaemon, s: &Session) -> TestResult {
    let uri = format!("/api/sessions/{}/resume", s.id);
    call(d, Method::POST, &uri, json!({})).await.map(drop)
}

async fn wait_for_sleep(dirs: &Dirs) -> TestResult {
    for _ in 0..300 {
        if std::fs::read_to_string(dirs.2.path().join("pid")).is_ok_and(|p| !p.trim().is_empty()) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the cut node never slept again".into())
}

#[tokio::test]
async fn a_second_shutdown_never_reruns_what_finished_before_the_first() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_until_cut(&dirs).await?;
    d.shutdown().await;
    std::fs::remove_file(dirs.2.path().join("pid"))?;
    let d = boot(&dirs).await?;
    resume(&d, &s).await?;
    wait_for_sleep(&dirs).await?;
    d.shutdown().await;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    let d = boot(&dirs).await?;
    resume(&d, &s).await?;
    wait_status(&d, &s, SessionStatus::Completed).await?;
    // n_a once, n_b three times, each later one with the cut work replayed.
    assert_eq!((count(&dirs, "calls"), count(&dirs, "replayed")), (4, 2));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cut_work_that_no_longer_applies_fails_the_node_with_the_reason() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_until_cut(&dirs).await?;
    d.shutdown().await;
    let paths = WorkspacePaths::of(dirs.1.path());
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let cut = db.list_cut_runs(&s.id).await?;
    db.pool().close().await;
    let hash = (cut.first().and_then(|c| c.patch_asset_hash.clone())).ok_or("no patch kept")?;
    // The cut work now conflicts with what the node starts from.
    let blob = flow_contracts::AssetStore::blob_path(
        &flow_git_cas::FsAssetStore::new(&paths.assets),
        &hash,
    )?;
    std::fs::set_permissions(&blob, std::fs::Permissions::from_mode(0o644))?;
    std::fs::write(
        &blob,
        "--- a/missing.txt\n+++ b/missing.txt\n@@ -1 +1 @@\n-old\n+new\n",
    )?;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    let d = boot(&dirs).await?;
    resume(&d, &s).await?;
    wait_status(&d, &s, SessionStatus::Failed).await?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let cps = db.list_checkpoints(&s.id).await?;
    let run = (cps.iter().rev().find_map(|c| c.run_id.clone())).ok_or("no run")?;
    let seen = call(&d, Method::GET, &format!("/api/runs/{run}"), Value::Null).await?;
    let seen = seen.to_string();
    assert!(
        seen.contains("no longer applies: error: missing.txt"),
        "{seen}"
    );
    let uri = format!("/api/sessions/{}", s.id);
    let turns = call(&d, Method::GET, &uri, Value::Null).await?["turns"].to_string();
    assert!(
        turns.contains("no longer applies: error: missing.txt"),
        "the turn says why: {turns}"
    );
    assert_eq!(
        count(&dirs, "calls"),
        2,
        "never rerun silently from scratch"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn work_cut_in_a_later_round_reruns_the_loop_fresh() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // Round 1 writes `round.txt`; round 2 rewrites it and is cut there.
    let (d, s) = launch_nodes_until_cut(&dirs, &["n_l"], Some(2), HERMES).await?;
    d.shutdown().await;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    let cuts = db.list_cut_runs(&s.id).await?;
    assert!(cuts.iter().any(|c| c.patch_asset_hash.is_some()));
    db.pool().close().await;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    let d = boot(&dirs).await?;
    resume(&d, &s).await?;
    wait_status(&d, &s, SessionStatus::Completed).await?;
    // The loop reruns both rounds from round 1, and round 2's cut work is never replayed there.
    assert_eq!((count(&dirs, "calls"), count(&dirs, "replayed")), (4, 0));
    let uri = format!("/api/sessions/{}", s.id);
    let turns = call(&d, Method::GET, &uri, Value::Null).await?["turns"].to_string();
    assert!(
        turns.contains("so the loop starts again from round 1"),
        "the turn says the loop started over: {turns}"
    );
    d.shutdown().await;
    Ok(())
}

async fn post_status(d: &RunningDaemon, uri: &str) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .body(Body::empty())?;
    let res = d.router().oneshot(req).await?;
    let status = res.status().as_u16();
    let bytes = to_bytes(res.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn the_banner_lists_restart_paused_sessions_and_resume_all_resumes_them() -> TestResult {
    // (own after_restart, paused by the person, listed, ends after resume-all)
    for (own_auto, by_person, listed, ends) in [
        (false, false, true, SessionStatus::Completed),
        (true, false, false, SessionStatus::Completed),
        (false, true, false, SessionStatus::Paused),
    ] {
        let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        let (d, s) = launch_until_cut(&dirs).await?;
        if own_auto {
            let uri = format!("/api/sessions/{}", s.id);
            let saved = call(
                &d,
                Method::PATCH,
                &uri,
                json!({"after_restart": "auto_resume"}),
            );
            assert_eq!(saved.await?["after_restart"], "auto_resume");
        }
        d.shutdown().await;
        if by_person {
            let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
            let mut paused = db.get_session(&s.id, None).await?.ok_or("no session")?;
            paused.pause_reason = Some(PauseReason::User);
            db.update_session(&paused, paused.updated_at_utc_ms).await?;
            db.pool().close().await;
        }
        std::fs::remove_file(dirs.2.path().join("slow"))?;
        let d = boot(&dirs).await?;
        if own_auto {
            // Its own choice wins over the app's wait-paused default.
            wait_status(&d, &s, SessionStatus::Completed).await?;
        }
        let banner = call(&d, Method::GET, "/api/recovery/banner", Value::Null).await?;
        let sessions = banner["sessions"].as_array().ok_or("no sessions")?;
        assert_eq!(sessions.len(), usize::from(listed), "{banner}");
        if listed {
            assert_eq!(sessions[0]["session_id"], s.id.as_str());
            assert_eq!(sessions[0]["workspace"], "P");
            assert_eq!(banner["triggers_suspended"], true);
        }
        let (status, left) = post_status(&d, "/api/recovery/resume-all").await?;
        assert_eq!((status, left["sessions"].clone()), (202, json!([])));
        if ends == SessionStatus::Paused {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let got = wait_status(&d, &s, ends).await?;
        let person = got.pause_reason.map(|r| r == PauseReason::User);
        assert_eq!(person, by_person.then_some(true));
        d.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn a_crash_stops_the_work_at_its_last_change_not_at_the_restart() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_until_cut(&dirs).await?;
    d.shutdown().await;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    // What a daemon killed mid-run leaves: the session and its run still running.
    for sql in [
        "DELETE FROM cut_runs",
        "DELETE FROM recovery_notices",
        "UPDATE runs SET status = 'Running'",
        "UPDATE node_runs SET status = 'Running' WHERE node_id = 'n_b'",
    ] {
        sqlx::query(sql).execute(db.pool()).await?;
    }
    let paused = db.get_session(&s.id, None).await?.ok_or("no session")?;
    let mut running = paused.clone();
    (
        running.status,
        running.pause_reason,
        running.paused_at_utc_ms,
        running.work_stopped_at_utc_ms,
    ) = (SessionStatus::Running, None, None, None);
    db.update_session(&running, paused.updated_at_utc_ms)
        .await?;
    let last_change = (db.get_session(&s.id, None).await?.ok_or("no session")?).updated_at_utc_ms;
    db.pool().close().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let d = boot(&dirs).await?;
    let got = wait_status(&d, &s, SessionStatus::Paused).await?;
    assert_eq!(got.pause_reason, Some(PauseReason::Restart));
    assert_eq!(got.work_stopped_at_utc_ms, Some(last_change));
    assert!(got.paused_at_utc_ms > Some(last_change));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn dismissing_the_banner_leaves_the_session_paused() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_until_cut(&dirs).await?;
    d.shutdown().await;
    let d = boot(&dirs).await?;
    for (uri, left) in [("/api/recovery/banner", 1), ("/api/recovery/dismiss", 0)] {
        let banner = if left == 1 {
            call(&d, Method::GET, uri, Value::Null).await?
        } else {
            post_status(&d, uri).await?.1
        };
        assert_eq!(banner["sessions"].as_array().map(Vec::len), Some(left));
    }
    let banner = call(&d, Method::GET, "/api/recovery/banner", Value::Null).await?;
    assert_eq!(banner["sessions"], json!([]));
    let got = wait_status(&d, &s, SessionStatus::Paused).await?;
    assert_eq!(got.pause_reason, Some(PauseReason::Restart));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn general_settings_read_and_persist_the_restart_policy() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let settings = dirs.0.path().join("settings.json");
    std::fs::create_dir_all(dirs.0.path())?;
    std::fs::write(&settings, r#"{"stall_warn_minutes": 5}"#)?;
    let d = boot(&dirs).await?;
    let uri = "/api/settings/general";
    let read = call(&d, Method::GET, uri, Value::Null).await?;
    assert_eq!(read, json!({"after_restart_policy": "wait_paused"}));
    for policy in ["auto_resume", "wait_paused"] {
        let body = json!({"after_restart_policy": policy});
        assert_eq!(call(&d, Method::PATCH, uri, body.clone()).await?, body);
        assert_eq!(call(&d, Method::GET, uri, Value::Null).await?, body);
        let app = call(&d, Method::GET, "/api/settings", Value::Null).await?;
        assert_eq!(
            (
                app["after_restart"].clone(),
                app["stall_warn_minutes"].clone()
            ),
            (json!(policy), json!(5))
        );
    }
    let bad = call(
        &d,
        Method::PATCH,
        uri,
        json!({"after_restart_policy": "never"}),
    )
    .await?;
    assert_eq!(
        call(&d, Method::GET, uri, Value::Null).await?["after_restart_policy"],
        "wait_paused",
        "{bad}"
    );
    assert!(bad.get("after_restart_policy").is_none(), "refused: {bad}");
    // A secret someone put in the file by hand is refused, never written again.
    let planted = r#"{"note": "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"}"#;
    std::fs::write(&settings, planted)?;
    let body = json!({"after_restart_policy": "auto_resume"});
    let refused = call(&d, Method::PATCH, uri, body).await?;
    assert!(
        refused.to_string().contains("forbidden_secret"),
        "{refused}"
    );
    assert_eq!(std::fs::read_to_string(&settings)?, planted);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_cut_node_whose_cli_resumes_still_replays_its_patch_and_runs_once_more() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_nodes_until_cut(&dirs, &["n_a", "n_b"], None, ("Codex", "gpt-5.4")).await?;
    d.shutdown().await;
    // The CLI reported its own session before the cut: until a resume reaches the CLI, the
    // node still starts afresh with its cut work replayed, never a resume that drops it.
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    sqlx::query("UPDATE cut_runs SET cli_session_id = 'thr_cut'")
        .execute(db.pool())
        .await?;
    db.pool().close().await;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    let d = boot(&dirs).await?;
    resume(&d, &s).await?;
    wait_status(&d, &s, SessionStatus::Completed).await?;
    let counts = (
        count(&dirs, "calls"),
        count(&dirs, "replayed"),
        count(&dirs, "committed"),
    );
    assert_eq!(counts, (3, 1, 1));
    // A fresh run every time, never a resume: no call carries `resume`, every call `--json`.
    let argv = std::fs::read_to_string(dirs.2.path().join("argv"))?;
    let calls: Vec<Vec<&str>> = (argv.lines())
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(calls.len(), 3, "{argv}");
    let fresh = |call: &Vec<&str>| call.contains(&"--json") && !call.contains(&"resume");
    assert!(calls.iter().all(fresh), "{argv}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_session_waiting_for_the_person_with_work_going_pauses_for_the_restart() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_until_cut(&dirs).await?;
    // Another card waits for the person while this one's node still works.
    let store = d.state().workspaces.open(dirs.1.path()).await?;
    let mut waiting = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    waiting.status = SessionStatus::NeedsYou;
    store
        .db()
        .update_session(&waiting, waiting.updated_at_utc_ms)
        .await?;
    drop(store);
    d.shutdown().await;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    let paused = db.get_session(&s.id, None).await?.ok_or("no session")?;
    assert_eq!(
        (paused.status, paused.pause_reason),
        (SessionStatus::Paused, Some(PauseReason::Restart))
    );
    let cuts = db.list_cut_runs(&s.id).await?;
    assert_eq!(
        cuts.iter().map(|c| c.cut_reason).collect::<Vec<_>>(),
        [CutRunReason::Shutdown]
    );
    db.pool().close().await;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    let d = boot(&dirs).await?;
    let banner = call(&d, Method::GET, "/api/recovery/banner", Value::Null).await?;
    assert_eq!(
        banner["sessions"][0]["session_id"],
        s.id.as_str(),
        "{banner}"
    );
    let (status, _) = post_status(&d, "/api/recovery/resume-all").await?;
    assert_eq!(status, 202);
    wait_status(&d, &s, SessionStatus::Completed).await?;
    // The finished node never reran; the cut one ran once more with its work replayed.
    assert_eq!((count(&dirs, "calls"), count(&dirs, "replayed")), (3, 1));
    d.shutdown().await;
    Ok(())
}
