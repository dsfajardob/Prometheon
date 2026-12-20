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
    now_utc_ms,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, LOCK_OWNER_FILE_NAME, LockOwner, WorkspaceDb,
    db::WORKSPACE_SCHEMA_VERSION,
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
    };
    Session {
        id: sid.clone(),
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
        pause_reason: None,
        paused_at_utc_ms: None,
        finishing_runs_count: None,
        finished_by_user_at_utc_ms: None,
        guard_limits: None,
        blocked_by: None,
        breakpoints: None,
        step_mode: None,
        trigger_attribution: None,
        after_restart: None,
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
        first_version_at_utc_ms: None,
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
