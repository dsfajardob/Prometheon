#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::BTreeMap,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use flow_contracts::{
    CommitAuthorMode, DeliveryPolicy, EventFilter, EventPayload, EventStore, FlowGraph, FlowId,
    HarnessAdapter, HarnessCommandLine, HarnessRequest, NodeExecutionSnapshot, NodeId,
    NodeRunStatus, OsProcessIdentity, QuotaStatus, RunEvent, RunId, RunStatus, Session,
    SessionEvent, SessionId, SessionStatus, SessionTurn, TokenUsage, TrackedProcessRecord,
    TrackedProcessState, TurnId, TurnOutputRequirement, TurnOutputSpec, TurnStatus, WorkspacePaths,
    now_utc_ms, traits::ProcessRegistrySink,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, LOCK_OWNER_FILE_NAME, LockOwner, OrphanReaper, WorkspaceDb,
    WorkspaceProcessRegistry, db::WORKSPACE_SCHEMA_VERSION,
};
use flow_git_cas::{WorktreeLease, upsert_lease};
use flow_harnesses::{
    HeadlessHarnessAdapter, ProcessTreeGuard, configure_process_group, inspect_process_identity,
    is_process_alive,
};
use tempfile::TempDir;
use tokio::{process::Command, sync::mpsc};
use tokio_util::sync::CancellationToken;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn spawn_sleeper() -> TestResult<(
    tokio::process::Child,
    ProcessTreeGuard,
    u32,
    OsProcessIdentity,
)> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
        c
    } else {
        let mut c = Command::new("sleep");
        c.arg("30");
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_process_group(&mut cmd);
    let child = cmd.spawn()?;
    let guard = ProcessTreeGuard::attach(&child)?;
    let pid = child.id().ok_or("missing spawned pid")?;
    let identity = inspect_process_identity(pid).ok_or("missing live OS process identity")?;
    Ok((child, guard, pid, identity))
}

fn sample_flow(id: &str) -> FlowGraph {
    FlowGraph {
        id: FlowId::from(id),
        name: id.to_owned(),
        description: String::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        ui_meta: None,
    }
}

fn sample_session(sid: &SessionId, tid: &TurnId, run_id: &RunId) -> Session {
    let turn = SessionTurn {
        id: tid.clone(),
        session_id: sid.clone(),
        order_index: 0,
        round: 1,
        title: "Build".to_owned(),
        requires: String::new(),
        output_spec: TurnOutputSpec {
            requirement: TurnOutputRequirement::Optional,
            expected_kind: None,
            description: String::new(),
        },
        human_gate: false,
        loop_label: None,
        status: TurnStatus::Running,
        started_at_utc_ms: Some(1_000),
        ended_at_utc_ms: None,
        duration_ms: 0,
        tokens: TokenUsage::default(),
        agents: Vec::new(),
        outputs: Vec::new(),
        conversation: Vec::new(),
        activity: Vec::new(),
        step_id: None,
        stopped_by: None,
        spec_checks: None,
        spec_unchecked: None,
        card_progress: None,
        failure: None,
    };
    Session {
        id: sid.clone(),
        active_nodes: None,
        card_failures: None,
        check_offers: None,
        child_of: None,
        project_id: None,
        flow_id: Some(FlowId::from("flw_orphan_test")),
        project_name: "Test".to_owned(),
        title: "Orphan Cleanup Session".to_owned(),
        brief: String::new(),
        status: SessionStatus::Running,
        yolo_enabled: false,
        delivered_round: 0,
        current_round: 1,
        delivery_policy: DeliveryPolicy::AfterEachRoundIntegration,
        commit_author_mode: CommitAuthorMode::KeepAgentName,
        active_turn_id: Some(tid.clone()),
        linked_run_id: Some(run_id.clone()),
        spec_id: None,
        spec_version: None,
        skip_spec_turn: None,
        skip_optional_steps: None,
        folder_bindings: None,
        turns: vec![turn],
        cards: Vec::new(),
        timeline: Vec::new(),
        assets: Vec::new(),
        created_at_utc_ms: 1_000,
        updated_at_utc_ms: 2_000,
        launch_snapshot: None,
        settings_snapshot: None,
        pause_reason: None,
        paused_at_utc_ms: None,
        work_stopped_at_utc_ms: None,
        finishing_runs_count: None,
        finished_by_user_at_utc_ms: None,
        guard_limits: None,
        blocked_by: None,
        breakpoints: None,
        step_mode: None,
        trigger_attribution: None,
        after_restart: None,
        max_parallel_cards: None,
        yolo: None,
        launch_yolo: None,
        protected_documents: None,
        spec_unchecked: None,
        round_team: None,
        first_estimate: None,
        current_estimate: None,
        appetite: None,
        resolved_appetite: None,
        appetite_warned_at_utc_ms: None,
        repeat_state: None,
        stop: None,
        first_version_at_utc_ms: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    }
}

#[tokio::test]
async fn processes_table_lives_only_in_workspace_store_persists_before_launch_and_deletes_on_exit()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);

    let daemon_db = DaemonDb::connect(&data_dir).await?;
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;

    let in_daemon: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'processes'",
    )
    .fetch_one(daemon_db.pool())
    .await?;
    assert_eq!(
        in_daemon, 0,
        "HC8: processes table must not live in state.db"
    );

    let user_ver: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(ws_db.pool())
        .await?;
    assert_eq!(user_ver, WORKSPACE_SCHEMA_VERSION);

    let adapter = HeadlessHarnessAdapter::new(100).with_process_registry(Arc::new(ws_db.clone()));
    let (program, args) = if cfg!(windows) {
        (
            "cmd".to_owned(),
            vec!["/C".to_owned(), "ping -n 2 127.0.0.1 >NUL".to_owned()],
        )
    } else {
        (
            "sh".to_owned(),
            vec!["-c".to_owned(), "sleep 0.35".to_owned()],
        )
    };
    let req = HarnessRequest {
        run_id: RunId::from("run_live_persist"),
        node_id: NodeId::from("worker"),
        iteration: 1,
        harness_id: None,
        command_line: HarnessCommandLine {
            program,
            args,
            ..HarnessCommandLine::default()
        },
        output_globs: Vec::new(),
        workdir: ws_dir.clone(),
        scratch_dir: ws_dir.join("scratch"),
        log_file: ws_dir.join("worker.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, _log_rx) = mpsc::channel(32);
    let exec_task =
        tokio::spawn(async move { adapter.execute(req, log_tx, CancellationToken::new()).await });

    let mut saw_running_row = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let open = ws_db.list_open_tracked_processes().await?;
        if let Some(row) = open.first()
            && row.state == TrackedProcessState::Running
            && row.pid.is_some()
            && row.os_identity.is_some()
        {
            saw_running_row = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        saw_running_row,
        "expected live process row in SQLite during execution"
    );

    let outcome = exec_task.await??;
    assert_eq!(outcome.exit_code, 0);
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM processes")
        .fetch_one(ws_db.pool())
        .await?;
    assert_eq!(
        remaining, 0,
        "normal exit must delete the tracked process row"
    );
    Ok(())
}

#[tokio::test]
async fn startup_orphan_reaper_terminates_verified_refuses_mismatch_interrupts_runs_and_cleans_scratch()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);

    let (mut orphan_child, mut orphan_guard, orphan_pid, orphan_id) = spawn_sleeper()?;
    let (mut mismatch_child, mut mismatch_guard, mismatch_pid, mut bad_id) = spawn_sleeper()?;
    bad_id.start_token = Some("wrong-start-token-reused-pid".to_owned());
    let (mut live_none_child, mut live_none_guard, live_none_pid, live_none_id) = spawn_sleeper()?;

    let crashed_run_id = RunId::from("run_crashed_orphan");
    let finished_run_id = RunId::from("run_finished_scratch");
    let sid = SessionId::new("ses_orphan_cleanup");
    let tid = TurnId::new("trn_orphan_cleanup");

    // Seed workspace store & daemon known-workspaces index before daemon boot.
    let daemon_db = DaemonDb::connect(&data_dir).await?;
    daemon_db.ensure_workspace_registered(&ws_dir).await?;
    daemon_db.pool().close().await;

    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    ws_db
        .create_session(&sample_session(&sid, &tid, &crashed_run_id))
        .await?;
    ws_db
        .insert_run(
            &crashed_run_id,
            &sample_flow("flw_crashed"),
            RunStatus::Running,
            1_000,
        )
        .await?;
    ws_db
        .update_run_tokens(
            &crashed_run_id,
            TokenUsage {
                input_tokens: 120,
                output_tokens: 45,
            },
        )
        .await?;
    ws_db
        .upsert_node_run(
            &crashed_run_id,
            &NodeExecutionSnapshot {
                node_id: NodeId::from("worker"),
                status: NodeRunStatus::Running,
                iteration: 1,
                token_usage: TokenUsage {
                    input_tokens: 150,
                    output_tokens: 60,
                },
                quota_status: QuotaStatus::Healthy,
                break_reason: None,
                outputs: BTreeMap::new(),
                log_asset: None,
                error: None,
                composed_prompt: None,
            },
        )
        .await?;

    ws_db
        .insert_run(
            &finished_run_id,
            &sample_flow("flw_done"),
            RunStatus::Succeeded,
            1_000,
        )
        .await?;
    let finished_scratch = paths
        .run_scratch_dir(&finished_run_id, &NodeId::from("worker"))
        .ok_or("missing scratch path")?;
    let finished_log = paths
        .run_logs_dir(&finished_run_id)
        .ok_or("missing logs path")?
        .join("worker.log");
    tokio::fs::create_dir_all(&finished_scratch).await?;
    tokio::fs::write(finished_scratch.join("tmp.txt"), "scratch").await?;
    if let Some(parent) = finished_log.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&finished_log, "kept log").await?;

    let now = now_utc_ms();
    let base_rec =
        |id: &str, daemon_pid: u32, pid: u32, os_id: OsProcessIdentity, run_id: Option<RunId>| {
            TrackedProcessRecord {
                id: id.to_owned(),
                daemon_pid,
                executable: os_id.executable.clone().unwrap_or_else(|| "sh".to_owned()),
                state: TrackedProcessState::Running,
                pid: Some(pid),
                pgid: os_id.pgid,
                os_identity: Some(os_id),
                working_dir: Some(ws_dir.to_string_lossy().into_owned()),
                run_id,
                session_id: Some(sid.clone()),
                turn_id: Some(tid.clone()),
                card_id: None,
                node_id: Some(NodeId::from("worker")),
                agent_id: None,
                harness_id: None,
                invocation_id: None,
                registered_at_utc_ms: now,
                spawned_at_utc_ms: Some(now),
                finished_at_utc_ms: None,
                resolution_note: None,
            }
        };
    ws_db
        .upsert_tracked_process(&base_rec(
            "prc_verified_orphan",
            999_999,
            orphan_pid,
            orphan_id.clone(),
            Some(crashed_run_id.clone()),
        ))
        .await?;
    ws_db
        .upsert_tracked_process(&base_rec(
            "prc_mismatched_pid",
            999_999,
            mismatch_pid,
            bad_id,
            Some(crashed_run_id.clone()),
        ))
        .await?;
    ws_db
        .upsert_tracked_process(&base_rec(
            "prc_live_none_run",
            std::process::id(),
            live_none_pid,
            live_none_id,
            None,
        ))
        .await?;

    upsert_lease(
        ws_db.pool(),
        &WorktreeLease {
            id: "lease_expired_orphan".to_owned(),
            run_id: finished_run_id.clone(),
            node_id: NodeId::from("worker"),
            repo_root: ws_dir.clone(),
            worktree_path: paths.worktrees.join("expired_wt"),
            pid: 999_999,
            created_at_ms: 1,
            expires_at_ms: 2,
        },
    )
    .await?;
    ws_db.pool().close().await;

    // Stale dead lock owner file left behind by an exited daemon.
    let owner_path = paths.root.join(LOCK_OWNER_FILE_NAME);
    tokio::fs::write(
        &owner_path,
        serde_json::to_vec(&LockOwner {
            pid: 999_999,
            process: "flow-daemon".to_owned(),
            since_unix_secs: 1,
        })?,
    )
    .await?;

    // Boot daemon: triggers OrphanReaper startup sweep automatically.
    let cfg = support::accepted(DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;

    // Reap orphan_child handle now that OrphanReaper terminated its process group.
    if tokio::time::timeout(Duration::from_secs(3), orphan_child.wait())
        .await
        .is_ok()
    {
        orphan_guard.disarm();
    }
    assert!(
        !is_process_alive(orphan_pid),
        "verified orphan must be terminated"
    );
    assert!(
        is_process_alive(mismatch_pid),
        "mismatched PID must remain untouched"
    );
    assert!(
        is_process_alive(live_none_pid),
        "live daemon run_id=None process must remain untouched"
    );
    assert!(
        !owner_path.exists(),
        "dead lock owner file must be cleaned and lock released"
    );
    assert!(
        !finished_scratch.exists(),
        "finished run scratch folder must be removed"
    );
    assert!(
        finished_log.is_file(),
        "finished run log file must be preserved"
    );

    // Clean up surviving test sleepers immediately before asserting DB records.
    let _ = mismatch_child.kill().await;
    let _ = mismatch_child.wait().await;
    mismatch_guard.disarm();
    let _ = live_none_child.kill().await;
    let _ = live_none_child.wait().await;
    live_none_guard.disarm();

    let store = daemon.state().workspaces.open(&ws_dir).await?;
    let details = store
        .db()
        .get_run_details(&crashed_run_id)
        .await?
        .ok_or("missing crashed run")?;
    assert_eq!(details.summary.status, RunStatus::Interrupted);
    assert!(details.summary.finished_at_ms.is_some());
    assert_eq!(
        details.summary.total_tokens,
        TokenUsage {
            input_tokens: 150,
            output_tokens: 60,
        },
        "partial token usage must be preserved when marking crashed run Interrupted"
    );

    let states: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, state, resolution_note FROM processes ORDER BY id ASC")
            .fetch_all(store.db().pool())
            .await?;
    assert_eq!(states.len(), 3);
    assert_eq!(states[0].0, "prc_live_none_run");
    assert_eq!(states[0].1, "running");
    assert_eq!(states[1].0, "prc_mismatched_pid");
    assert_eq!(states[1].1, "retired");
    assert!(
        states[1]
            .2
            .as_deref()
            .is_some_and(|n| n.contains("start_token mismatch"))
    );
    assert_eq!(states[2].0, "prc_verified_orphan");
    assert_eq!(states[2].1, "terminated_orphan");

    let expired_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM worktree_leases")
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!(expired_count, 0, "expired worktree lease must be pruned");

    let events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: Some(sid.clone()),
                run_id: None,
            },
            0,
            50,
        )
        .await?;
    assert!(events.iter().any(|ev| matches!(
        &ev.payload,
        EventPayload::Session(SessionEvent::OrphanProcessTerminated { process_id, pid, .. })
            if process_id == "prc_verified_orphan" && *pid == orphan_pid
    )));
    assert!(events.iter().any(|ev| matches!(
        &ev.payload,
        EventPayload::Run(RunEvent::RunStateChanged { run_id, status: RunStatus::Interrupted, .. })
            if *run_id == crashed_run_id
    )));

    let updated_session = store
        .db()
        .get_session(&sid, None)
        .await?
        .ok_or("missing session")?;
    let cleanup_line = updated_session.turns[0]
        .activity
        .iter()
        .find(|item| item.id.starts_with("act_orphan_"))
        .ok_or("missing orphan cleanup activity line on session turn")?;
    assert!(cleanup_line.text.contains(&format!("pid {orphan_pid}")));

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn sweep_all_preserves_run_registered_via_open_for_run_without_run_manager_handle()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);

    let cfg = support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;

    let run_id = RunId::from("run_open_for_run_only");
    let (store, _run_guard) = daemon
        .state()
        .workspaces
        .open_for_run(&ws_dir, run_id.clone())
        .await?;
    store
        .db()
        .insert_run(
            &run_id,
            &sample_flow("flw_startup_window"),
            RunStatus::Queued,
            1_000,
        )
        .await?;

    let docs_file = paths
        .run_docs_dir(&run_id)
        .ok_or("missing run_docs_dir")?
        .join("spec.md");
    if let Some(parent) = docs_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&docs_file, "live session spec").await?;

    let scratch_file = paths
        .run_scratch_dir(&run_id, &NodeId::from("worker"))
        .ok_or("missing run_scratch_dir")?
        .join("tmp.txt");
    if let Some(parent) = scratch_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&scratch_file, "live scratch").await?;

    let reaper = OrphanReaper::new(
        daemon.state().db.clone(),
        Arc::clone(&daemon.state().workspaces),
        Arc::clone(&daemon.state().run_manager),
    );
    let report = reaper.sweep_all().await;

    assert_eq!(report.interrupted_runs, 0);
    assert_eq!(report.cleaned_scratch_dirs, 0);
    assert_eq!(
        store.db().get_run_status(&run_id).await?,
        Some(RunStatus::Queued),
        "run held by open_for_run guard must not be marked Interrupted"
    );
    assert!(
        docs_file.is_file(),
        "run_docs_dir file for active open_for_run run must not be removed"
    );
    assert!(
        scratch_file.is_file(),
        "scratch file for active open_for_run run must not be removed"
    );
    let events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: None,
                run_id: Some(run_id.clone()),
            },
            0,
            20,
        )
        .await?;
    assert!(
        events.is_empty(),
        "no Interrupted event may be appended for an active open_for_run run"
    );

    drop(_run_guard);
    daemon.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn sweep_all_preserves_run_started_mid_flight_after_sweep_began() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);

    let cfg = support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;
    let store = daemon.state().workspaces.open(&ws_dir).await?;

    let ready_file = tmp.path().join("orphan_ready");
    let barrier_file = tmp.path().join("sigterm_seen");
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        &format!(
            "trap 'printf hit > \"{b}.tmp\" && mv \"{b}.tmp\" \"{b}\"' TERM; \
             printf ready > \"{r}.tmp\" && mv \"{r}.tmp\" \"{r}\"; \
             while :; do sleep 0.05; done",
            r = ready_file.display(),
            b = barrier_file.display(),
        ),
    ]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_process_group(&mut cmd);
    let mut orphan_child = cmd.spawn()?;
    let mut orphan_guard = ProcessTreeGuard::attach(&orphan_child)?;
    let orphan_pid = orphan_child.id().ok_or("missing orphan pid")?;

    let ready_deadline = Instant::now() + Duration::from_secs(3);
    while !ready_file.is_file() && Instant::now() < ready_deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        ready_file.is_file(),
        "orphan trap script failed to become ready"
    );
    let orphan_id = inspect_process_identity(orphan_pid).ok_or("missing orphan OS identity")?;

    let dead_run_id = RunId::from("run_dead_barrier_orphan");
    store
        .db()
        .insert_run(
            &dead_run_id,
            &sample_flow("flw_dead_barrier"),
            RunStatus::Running,
            500,
        )
        .await?;
    let now = now_utc_ms();
    store
        .db()
        .upsert_tracked_process(&TrackedProcessRecord {
            id: "prc_barrier_orphan".to_owned(),
            daemon_pid: 999_999,
            executable: orphan_id
                .executable
                .clone()
                .unwrap_or_else(|| "sh".to_owned()),
            state: TrackedProcessState::Running,
            pid: Some(orphan_pid),
            pgid: orphan_id.pgid,
            os_identity: Some(orphan_id),
            working_dir: Some(ws_dir.to_string_lossy().into_owned()),
            run_id: Some(dead_run_id.clone()),
            session_id: None,
            turn_id: None,
            card_id: None,
            node_id: Some(NodeId::from("worker")),
            agent_id: None,
            harness_id: None,
            invocation_id: None,
            registered_at_utc_ms: now,
            spawned_at_utc_ms: Some(now),
            finished_at_utc_ms: None,
            resolution_note: None,
        })
        .await?;

    let reaper = OrphanReaper::new(
        daemon.state().db.clone(),
        Arc::clone(&daemon.state().workspaces),
        Arc::clone(&daemon.state().run_manager),
    );
    let sweep_task = tokio::spawn(async move { reaper.sweep_all().await });

    let barrier_deadline = Instant::now() + Duration::from_secs(3);
    while !barrier_file.is_file() && Instant::now() < barrier_deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        barrier_file.is_file(),
        "orphan script never received SIGTERM during sweep"
    );

    let live_run_id = RunId::from("run_started_mid_sweep");
    let (live_store, _live_guard) = daemon
        .state()
        .workspaces
        .open_for_run(&ws_dir, live_run_id.clone())
        .await?;
    live_store
        .db()
        .insert_run(
            &live_run_id,
            &sample_flow("flw_mid_sweep"),
            RunStatus::Queued,
            2_000,
        )
        .await?;
    let live_docs_file = paths
        .run_docs_dir(&live_run_id)
        .ok_or("missing live run_docs_dir")?
        .join("spec.md");
    if let Some(parent) = live_docs_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&live_docs_file, "mid-flight spec").await?;
    let live_scratch_file = paths
        .run_scratch_dir(&live_run_id, &NodeId::from("worker"))
        .ok_or("missing live scratch")?
        .join("tmp.txt");
    if let Some(parent) = live_scratch_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&live_scratch_file, "mid-flight scratch").await?;
    assert!(
        !sweep_task.is_finished(),
        "sweep finished before mid-flight run was created"
    );

    let report = sweep_task.await?;
    if tokio::time::timeout(Duration::from_secs(3), orphan_child.wait())
        .await
        .is_ok()
    {
        orphan_guard.disarm();
    }

    assert_eq!(report.terminated_orphans, 1);
    assert_eq!(
        store.db().get_run_status(&dead_run_id).await?,
        Some(RunStatus::Interrupted),
        "dead orphan's run must still be marked Interrupted"
    );
    assert_eq!(
        store.db().get_run_status(&live_run_id).await?,
        Some(RunStatus::Queued),
        "run started after sweep_all began must not be marked Interrupted"
    );
    assert!(
        live_docs_file.is_file(),
        "mid-flight run_docs_dir must not be deleted"
    );
    assert!(
        live_scratch_file.is_file(),
        "mid-flight scratch dir must not be deleted"
    );
    let live_events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: None,
                run_id: Some(live_run_id.clone()),
            },
            0,
            20,
        )
        .await?;
    assert!(
        live_events.is_empty(),
        "no Interrupted event may be appended for a run started mid-sweep"
    );

    drop(_live_guard);
    daemon.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn failed_terminate_leaves_run_docs_and_scratch_intact_for_next_sweep() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);

    let self_id =
        inspect_process_identity(std::process::id()).ok_or("missing current process identity")?;
    let caller_pgid = self_id.pgid.ok_or("missing caller pgid")?;
    let Some(leader_id) = inspect_process_identity(caller_pgid) else {
        eprintln!(
            "skipping failed_terminate_leaves_run_docs_and_scratch_intact_for_next_sweep: caller pgid {caller_pgid} leader exited"
        );
        return Ok(());
    };
    assert_eq!(leader_id.pgid, Some(caller_pgid));

    let cfg = support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;
    let store = daemon.state().workspaces.open(&ws_dir).await?;

    let run_id = RunId::from("run_failed_terminate_guard");
    store
        .db()
        .insert_run(
            &run_id,
            &sample_flow("flw_failed_terminate"),
            RunStatus::Running,
            1_000,
        )
        .await?;
    let docs_file = paths
        .run_docs_dir(&run_id)
        .ok_or("missing run_docs_dir")?
        .join("spec.md");
    if let Some(parent) = docs_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&docs_file, "in-use docs").await?;
    let scratch_file = paths
        .run_scratch_dir(&run_id, &NodeId::from("worker"))
        .ok_or("missing run_scratch_dir")?
        .join("tmp.txt");
    if let Some(parent) = scratch_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&scratch_file, "in-use scratch").await?;

    let now = now_utc_ms();
    store
        .db()
        .upsert_tracked_process(&TrackedProcessRecord {
            id: "prc_failed_terminate".to_owned(),
            daemon_pid: 999_999,
            executable: leader_id
                .executable
                .clone()
                .unwrap_or_else(|| "sh".to_owned()),
            state: TrackedProcessState::Running,
            pid: Some(caller_pgid),
            pgid: Some(caller_pgid),
            os_identity: Some(leader_id),
            working_dir: Some(ws_dir.to_string_lossy().into_owned()),
            run_id: Some(run_id.clone()),
            session_id: None,
            turn_id: None,
            card_id: None,
            node_id: Some(NodeId::from("worker")),
            agent_id: None,
            harness_id: None,
            invocation_id: None,
            registered_at_utc_ms: now,
            spawned_at_utc_ms: Some(now),
            finished_at_utc_ms: None,
            resolution_note: None,
        })
        .await?;

    let reaper = OrphanReaper::new(
        daemon.state().db.clone(),
        Arc::clone(&daemon.state().workspaces),
        Arc::clone(&daemon.state().run_manager),
    );
    let report = reaper.sweep_all().await;

    assert_eq!(report.terminated_orphans, 0);
    assert_eq!(report.retired_exited, 0);
    assert_eq!(
        report.retired_mismatches, 0,
        "caller pgid must match identity and fail inside terminate_process_group"
    );
    assert_eq!(
        report.interrupted_runs, 0,
        "run must not be marked Interrupted when terminate_process_group fails"
    );
    assert_eq!(
        report.cleaned_scratch_dirs, 0,
        "scratch must not be removed when terminate_process_group fails"
    );
    assert_eq!(
        store.db().get_run_status(&run_id).await?,
        Some(RunStatus::Running)
    );
    assert!(docs_file.is_file(), "run_docs_dir must remain intact");
    assert!(scratch_file.is_file(), "scratch dir must remain intact");
    assert_eq!(
        store.db().list_open_tracked_processes().await?.len(),
        1,
        "failed-terminate process row must remain open for the next sweep"
    );
    let events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: None,
                run_id: Some(run_id.clone()),
            },
            0,
            20,
        )
        .await?;
    assert!(
        events.is_empty(),
        "no Interrupted event may be appended when terminate_process_group fails"
    );

    // Once the leftover process is gone before the next sweep, the run and artifacts clean up.
    assert!(
        store
            .db()
            .delete_tracked_process("prc_failed_terminate")
            .await?
    );
    let next_report = reaper.sweep_all().await;
    assert_eq!(next_report.interrupted_runs, 1);
    assert_eq!(next_report.cleaned_scratch_dirs, 1);
    assert_eq!(
        store.db().get_run_status(&run_id).await?,
        Some(RunStatus::Interrupted)
    );
    assert!(!docs_file.exists());
    assert!(!scratch_file.exists());

    daemon.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn mid_sweep_deleted_process_and_terminal_run_emit_no_orphan_or_interrupted_events()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;

    let cfg = support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;
    let store = daemon.state().workspaces.open(&ws_dir).await?;

    // First tracked orphan traps SIGTERM to hold the sweep in terminate_process_group's grace window.
    let ready_file = tmp.path().join("del_barrier_ready");
    let barrier_file = tmp.path().join("del_barrier_hit");
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        &format!(
            "trap 'printf hit > \"{b}.tmp\" && mv \"{b}.tmp\" \"{b}\"' TERM; \
             printf ready > \"{r}.tmp\" && mv \"{r}.tmp\" \"{r}\"; \
             while :; do sleep 0.05; done",
            r = ready_file.display(),
            b = barrier_file.display(),
        ),
    ]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_process_group(&mut cmd);
    let mut barrier_child = cmd.spawn()?;
    let mut barrier_guard = ProcessTreeGuard::attach(&barrier_child)?;
    let barrier_pid = barrier_child.id().ok_or("missing barrier pid")?;

    let ready_deadline = Instant::now() + Duration::from_secs(3);
    while !ready_file.is_file() && Instant::now() < ready_deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        ready_file.is_file(),
        "barrier script failed to become ready"
    );
    let barrier_id = inspect_process_identity(barrier_pid).ok_or("missing barrier OS identity")?;

    // Second tracked orphan is already queued in `open_processes` after `prc_barrier_first`,
    // then deleted from SQLite (simulating normal exit) while the sweep is mid-flight.
    let (mut second_child, mut second_guard, second_pid, second_id) = spawn_sleeper()?;

    let barrier_run_id = RunId::from("run_barrier_first");
    let finished_run_id = RunId::from("run_finished_mid_sweep");
    let sid = SessionId::new("ses_deleted_mid_sweep");
    let tid = TurnId::new("trn_deleted_mid_sweep");

    store
        .db()
        .create_session(&sample_session(&sid, &tid, &finished_run_id))
        .await?;
    store
        .db()
        .insert_run(
            &barrier_run_id,
            &sample_flow("flw_barrier_first"),
            RunStatus::Running,
            500,
        )
        .await?;
    store
        .db()
        .insert_run(
            &finished_run_id,
            &sample_flow("flw_finished_mid"),
            RunStatus::Running,
            600,
        )
        .await?;

    let now = now_utc_ms();
    store
        .db()
        .upsert_tracked_process(&TrackedProcessRecord {
            id: "prc_barrier_first".to_owned(),
            daemon_pid: 999_999,
            executable: barrier_id
                .executable
                .clone()
                .unwrap_or_else(|| "sh".to_owned()),
            state: TrackedProcessState::Running,
            pid: Some(barrier_pid),
            pgid: barrier_id.pgid,
            os_identity: Some(barrier_id),
            working_dir: Some(ws_dir.to_string_lossy().into_owned()),
            run_id: Some(barrier_run_id.clone()),
            session_id: None,
            turn_id: None,
            card_id: None,
            node_id: Some(NodeId::from("worker")),
            agent_id: None,
            harness_id: None,
            invocation_id: None,
            registered_at_utc_ms: now.saturating_sub(1_000),
            spawned_at_utc_ms: Some(now.saturating_sub(1_000)),
            finished_at_utc_ms: None,
            resolution_note: None,
        })
        .await?;
    store
        .db()
        .upsert_tracked_process(&TrackedProcessRecord {
            id: "prc_deleted_mid_sweep".to_owned(),
            daemon_pid: 999_999,
            executable: second_id
                .executable
                .clone()
                .unwrap_or_else(|| "sleep".to_owned()),
            state: TrackedProcessState::Running,
            pid: Some(second_pid),
            pgid: second_id.pgid,
            os_identity: Some(second_id),
            working_dir: Some(ws_dir.to_string_lossy().into_owned()),
            run_id: Some(finished_run_id.clone()),
            session_id: Some(sid.clone()),
            turn_id: Some(tid.clone()),
            card_id: None,
            node_id: Some(NodeId::from("worker")),
            agent_id: None,
            harness_id: None,
            invocation_id: None,
            registered_at_utc_ms: now,
            spawned_at_utc_ms: Some(now),
            finished_at_utc_ms: None,
            resolution_note: None,
        })
        .await?;

    let reaper = OrphanReaper::new(
        daemon.state().db.clone(),
        Arc::clone(&daemon.state().workspaces),
        Arc::clone(&daemon.state().run_manager),
    );
    let sweep_task = tokio::spawn(async move { reaper.sweep_all().await });

    let barrier_deadline = Instant::now() + Duration::from_secs(3);
    while !barrier_file.is_file() && Instant::now() < barrier_deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        barrier_file.is_file(),
        "barrier script never received SIGTERM"
    );

    // Delete the second process row and mark its run Succeeded while sweep_all is mid-flight.
    assert!(
        store
            .db()
            .delete_tracked_process("prc_deleted_mid_sweep")
            .await?
    );
    store
        .db()
        .update_run_terminal(
            &finished_run_id,
            RunStatus::Succeeded,
            2_000,
            TokenUsage::default(),
            None,
            None,
        )
        .await?;

    let report = sweep_task.await?;
    if tokio::time::timeout(Duration::from_secs(3), barrier_child.wait())
        .await
        .is_ok()
    {
        barrier_guard.disarm();
    }
    if tokio::time::timeout(Duration::from_secs(3), second_child.wait())
        .await
        .is_ok()
    {
        second_guard.disarm();
    }

    assert_eq!(
        report.terminated_orphans, 1,
        "already-deleted process row must not increment terminated_orphans"
    );
    assert_eq!(
        report.interrupted_runs, 1,
        "already-terminal run must not increment interrupted_runs"
    );
    assert_eq!(
        store.db().get_run_status(&finished_run_id).await?,
        Some(RunStatus::Succeeded)
    );

    let session_events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: Some(sid.clone()),
                run_id: None,
            },
            0,
            50,
        )
        .await?;
    assert!(
        !session_events.iter().any(|ev| matches!(
            &ev.payload,
            EventPayload::Session(SessionEvent::OrphanProcessTerminated { process_id, .. })
                if process_id == "prc_deleted_mid_sweep"
        )),
        "already-deleted process row must not emit OrphanProcessTerminated"
    );
    let run_events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: None,
                run_id: Some(finished_run_id.clone()),
            },
            0,
            50,
        )
        .await?;
    assert!(
        !run_events.iter().any(|ev| matches!(
            &ev.payload,
            EventPayload::Run(RunEvent::RunStateChanged {
                status: RunStatus::Interrupted,
                ..
            })
        )),
        "already-terminal run must not emit RunStateChanged::Interrupted"
    );
    let session = store
        .db()
        .get_session(&sid, None)
        .await?
        .ok_or("missing session")?;
    assert!(
        session.turns[0].activity.is_empty(),
        "already-deleted process row must not append turn cleanup activity"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn upsert_tracked_process_clears_session_id_column_to_null() -> TestResult {
    let tmp = TempDir::new()?;
    let ws_dir = tmp.path().join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;

    let now = now_utc_ms();
    let mut record = TrackedProcessRecord {
        id: "prc_clear_session".to_owned(),
        daemon_pid: std::process::id(),
        executable: "sh".to_owned(),
        state: TrackedProcessState::Running,
        pid: Some(42_424),
        pgid: Some(42_424),
        os_identity: None,
        working_dir: Some(ws_dir.to_string_lossy().into_owned()),
        run_id: None,
        session_id: Some(SessionId::new("ses_initial")),
        turn_id: None,
        card_id: None,
        node_id: None,
        agent_id: None,
        harness_id: None,
        invocation_id: None,
        registered_at_utc_ms: now,
        spawned_at_utc_ms: Some(now),
        finished_at_utc_ms: None,
        resolution_note: None,
    };
    ws_db.upsert_tracked_process(&record).await?;

    let initial_col: Option<String> =
        sqlx::query_scalar("SELECT session_id FROM processes WHERE id = ?1")
            .bind(&record.id)
            .fetch_one(ws_db.pool())
            .await?;
    assert_eq!(initial_col.as_deref(), Some("ses_initial"));

    record.session_id = None;
    ws_db.upsert_tracked_process(&record).await?;

    let cleared_col: Option<String> =
        sqlx::query_scalar("SELECT session_id FROM processes WHERE id = ?1")
            .bind(&record.id)
            .fetch_one(ws_db.pool())
            .await?;
    assert_eq!(
        cleared_col, None,
        "clearing session_id on upsert must update processes.session_id to NULL"
    );

    let open = ws_db.list_open_tracked_processes().await?;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].session_id, None);
    Ok(())
}

#[tokio::test]
async fn workspace_process_registry_preserves_session_id_across_launching_to_running_upserts()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;

    let cfg = support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(cfg).await?;
    let store = daemon.state().workspaces.open(&ws_dir).await?;

    let run_id = RunId::from("run_registry_two_step");
    let sid = SessionId::new("ses_registry_two_step");
    let tid = TurnId::new("trn_registry_two_step");
    store
        .db()
        .create_session(&sample_session(&sid, &tid, &run_id))
        .await?;
    store
        .db()
        .insert_run(
            &run_id,
            &sample_flow("flw_registry_two_step"),
            RunStatus::Running,
            1_000,
        )
        .await?;

    let registry = WorkspaceProcessRegistry::new(Arc::clone(&daemon.state().workspaces));
    registry.attach_run_manager(&daemon.state().run_manager);

    let now = now_utc_ms();
    let launching = TrackedProcessRecord {
        id: "prc_two_step_session".to_owned(),
        daemon_pid: std::process::id(),
        executable: "sh".to_owned(),
        state: TrackedProcessState::Launching,
        pid: None,
        pgid: None,
        os_identity: None,
        working_dir: Some(ws_dir.to_string_lossy().into_owned()),
        run_id: Some(run_id.clone()),
        session_id: None,
        turn_id: None,
        card_id: None,
        node_id: Some(NodeId::from("worker")),
        agent_id: None,
        harness_id: None,
        invocation_id: None,
        registered_at_utc_ms: now,
        spawned_at_utc_ms: None,
        finished_at_utc_ms: None,
        resolution_note: None,
    };
    registry.upsert(launching.clone()).await?;

    let running = TrackedProcessRecord {
        state: TrackedProcessState::Running,
        pid: Some(42_425),
        pgid: Some(42_425),
        spawned_at_utc_ms: Some(now + 10),
        session_id: None,
        ..launching
    };
    registry.upsert(running).await?;

    let col_sid: Option<String> =
        sqlx::query_scalar("SELECT session_id FROM processes WHERE id = ?1")
            .bind("prc_two_step_session")
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(col_sid.as_deref(), Some(sid.as_str()));

    let open = store.db().list_open_tracked_processes().await?;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].state, TrackedProcessState::Running);
    assert_eq!(open[0].session_id.as_ref(), Some(&sid));

    registry.remove("prc_two_step_session").await?;
    assert!(store.db().list_open_tracked_processes().await?.is_empty());

    daemon.shutdown().await;
    Ok(())
}

/// INSIDE-06F: the pass ends the process a finished run left running once its pid gives the same
/// start token and program, and marks its row; every row it cannot match (another token, no
/// token, another program, a gone pid) and every row of a run still going on stays as it was.
#[cfg(unix)]
#[tokio::test]
async fn orphan_pass_ends_only_the_verified_process_a_finished_run_left_running() -> TestResult {
    use flow_contracts::{ProcessEndedBy, ProcessKind, RunProcessRecord};

    let tmp = TempDir::new()?;
    let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let paths = WorkspacePaths::of(&ws_dir);
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let assets: Arc<dyn flow_contracts::AssetStore> = Arc::new(
        flow_daemon::PersistingAssetStore::new(&paths.assets, db.clone()),
    );
    let driver = flow_git_cas::GitWorktreeDriver::new(db.pool().clone(), assets);

    let (mut left_child, mut left_guard, _, left_id) = spawn_sleeper()?;
    let (mut kept_child, mut kept_guard, kept_pid, kept_id) = spawn_sleeper()?;
    let (mut gone_child, mut gone_guard, _, gone_id) = spawn_sleeper()?;
    let _ = gone_child.kill().await;
    let _ = gone_child.wait().await;
    gone_guard.disarm();

    let done_run = RunId::from("run_left_running_done");
    let live_run = RunId::from("run_left_running_live");
    let flow = sample_flow("flw_left_running");
    db.insert_run(&done_run, &flow, RunStatus::Succeeded, 1_000)
        .await?;
    db.insert_run(&live_run, &flow, RunStatus::Running, 1_000)
        .await?;
    for (invocation, run) in [("inv_done", &done_run), ("inv_live", &live_run)] {
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms)
             VALUES (?1, ?2, 'worker', 'agent', 1000)",
        )
        .bind(invocation)
        .bind(run.as_str())
        .execute(db.pool())
        .await?;
    }
    let row = |id: &OsProcessIdentity, first_seen_utc_ms: i64| RunProcessRecord {
        pid: id.pid,
        parent_pid: None,
        start_token: id.start_token.clone(),
        kind: ProcessKind::Program,
        command: flow_engine::describe_process(
            id.executable.as_deref().unwrap_or_default(),
            false,
            &[],
        )
        .1,
        first_seen_utc_ms,
        last_seen_utc_ms: now_utc_ms(),
        left_running: true,
        ended_by: None,
    };
    let done_rows = vec![
        row(&left_id, 1),
        RunProcessRecord {
            start_token: Some("another-start".to_owned()),
            ..row(&kept_id, 2)
        },
        RunProcessRecord {
            start_token: None,
            ..row(&kept_id, 3)
        },
        RunProcessRecord {
            command: "node".to_owned(),
            ..row(&kept_id, 4)
        },
        row(&gone_id, 5),
    ];
    let live_rows = vec![row(&kept_id, 6)];
    db.upsert_run_processes("inv_done", &done_rows).await?;
    db.upsert_run_processes("inv_live", &live_rows).await?;

    let active = std::collections::BTreeSet::from([live_run.clone()]);
    let report = flow_daemon::orphan_reaper::sweep_workspace_db(
        &paths,
        &db,
        &driver,
        std::process::id(),
        &active,
        200,
    )
    .await;

    let ended = tokio::time::timeout(Duration::from_secs(5), left_child.wait()).await;
    if ended.is_err() {
        let _ = left_child.kill().await;
        let _ = left_child.wait().await;
    }
    left_guard.disarm();
    let kept_alive = is_process_alive(kept_pid);
    let _ = kept_child.kill().await;
    let _ = kept_child.wait().await;
    kept_guard.disarm();

    assert_eq!(report?.ended_left_running, 1);
    assert!(
        ended.is_ok(),
        "the verified process left running must be ended"
    );
    assert!(
        kept_alive,
        "a process no matching row of a finished run names is left alone"
    );
    let mut expected_done = done_rows;
    if let Some(first) = expected_done.first_mut() {
        first.ended_by = Some(ProcessEndedBy::OrphanCleanup);
    }
    assert_eq!(db.list_run_processes("inv_done").await?, expected_done);
    assert_eq!(db.list_run_processes("inv_live").await?, live_rows);
    db.pool().close().await;
    Ok(())
}
