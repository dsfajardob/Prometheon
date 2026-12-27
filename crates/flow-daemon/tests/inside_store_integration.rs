#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! INSIDE-06: sub-agents, watched processes and the four inside columns of an invocation live
//! only in the workspace store.

use std::path::{Path, PathBuf};

use flow_contracts::{
    AssetStore, LibraryItemId, LiveToolCall, NodeId, ProcessEndedBy, ProcessKind, RunProcessRecord,
    SubAgentTokenAccounting, SubRunId, SubRunMode, SubRunRecord, SubRunState, SubRunTokens,
    WorkspacePaths,
};
use flow_daemon::{
    DaemonDb, DaemonError, WorkspaceDb, acquire_dir_lock, db::WORKSPACE_SCHEMA_VERSION,
    inside_db::InvocationInsideColumns,
};
use flow_git_cas::FsAssetStore;
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn full_record(invocation_id: &str) -> SubRunRecord {
    let mut r = SubRunRecord::started(SubRunId::new("sub_child"), invocation_id, 1_000);
    r.parent_sub_run_id = Some(SubRunId::new("sub_parent"));
    r.depth = 2;
    r.cli_ref = Some("ref_child".to_owned());
    r.kind = Some("explore".to_owned());
    r.name = Some("reader".to_owned());
    r.library_item_id = Some(LibraryItemId::new("lib_reader"));
    r.task = Some("Read the spec".to_owned());
    r.prompt = Some("Read the spec and say what it asks.".to_owned());
    r.result = Some("It asks for two things.".to_owned());
    r.state = SubRunState::StoppedWithRun;
    r.mode = SubRunMode::Background;
    r.ended_at_utc_ms = Some(2_500);
    r.tokens = Some(SubRunTokens {
        input_tokens: Some(120),
        output_tokens: None,
        cached_input_tokens: Some(0),
        cache_write_tokens: None,
        reasoning_tokens: Some(7),
        total_tokens: None,
        cost_usd: Some(0.25),
    });
    r.tokens_incomplete = true;
    r.model = Some("model-a".to_owned());
    r.tool_calls = Some(2);
    r
}

fn process(pid: u32, first_seen: i64) -> RunProcessRecord {
    RunProcessRecord {
        pid,
        parent_pid: None,
        start_token: None,
        kind: ProcessKind::Program,
        command: "node".to_owned(),
        first_seen_utc_ms: first_seen,
        last_seen_utc_ms: first_seen,
        left_running: false,
        ended_by: None,
    }
}

fn files_under(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            out.extend(files_under(&path)?);
        } else {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

#[tokio::test]
async fn every_field_survives_a_restart_in_the_workspace_store_only() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let app = DaemonDb::connect(data.path()).await?;
    let app_files = files_under(data.path())?;
    let paths = WorkspacePaths::of(ws.path());
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let node = NodeId::new("node_a");
    let calls = vec![
        LiveToolCall {
            seq: 1,
            name: "Read".to_owned(),
            summary: Some("spec.md".to_owned()),
            ok: Some(true),
        },
        LiveToolCall {
            seq: 2,
            name: "Grep".to_owned(),
            summary: None,
            ok: None,
        },
    ];
    let child = full_record("inv_1");
    db.upsert_sub_run(None, &node, &child, &calls, Some("thinking, then reading"))
        .await?;
    let mut parent = SubRunRecord::started(SubRunId::new("sub_parent"), "inv_1", 1_500);
    parent.state = SubRunState::Working;
    db.upsert_sub_run(None, &node, &parent, &[], None).await?;
    let mut kept = process(41, 10);
    (kept.parent_pid, kept.start_token) = (Some(40), Some("tok_41".to_owned()));
    (kept.kind, kept.command) = (ProcessKind::Shell, "zsh".to_owned());
    (kept.last_seen_utc_ms, kept.left_running) = (90, true);
    kept.ended_by = Some(ProcessEndedBy::OrphanCleanup);
    let procs = [process(42, 5), kept];
    db.upsert_run_processes("inv_1", &procs).await?;
    db.pool().close().await;

    // A restart: the store is opened again and reads the same back.
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let detail = db
        .get_sub_run(&child.id)
        .await?
        .ok_or("sub-agent missing")?;
    assert_eq!(detail.sub_run, child);
    assert_eq!(detail.tool_calls, calls);
    assert_eq!(detail.transcript.as_deref(), Some("thinking, then reading"));
    assert_eq!(
        (
            detail.prompt_blob,
            detail.result_blob,
            detail.transcript_blob
        ),
        (None, None, None)
    );
    let listed = db.list_sub_runs("inv_1").await?;
    let mut bare = child.clone();
    (bare.prompt, bare.result) = (None, None);
    assert_eq!(listed, [parent.clone(), bare], "parents first, no texts");
    assert_eq!(listed.first().and_then(|r| r.tokens), None);
    let stored: Vec<(Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT input_tokens, output_tokens FROM sub_runs ORDER BY id")
            .fetch_all(db.pool())
            .await?;
    assert_eq!(
        stored,
        [(Some(120), None), (None, None)],
        "a count not given is NULL, never 0"
    );
    let procs_back = db.list_run_processes("inv_1").await?;
    assert_eq!(procs_back, procs, "the one seen first first");
    db.pool().close().await;

    // A read opens the store read-only and needs no lock: another writer holds it meanwhile.
    let lock = acquire_dir_lock(&paths.root)?;
    let ro = WorkspaceDb::connect_readonly(&paths.store_db)
        .await?
        .ok_or("store outdated")?;
    assert_eq!(ro.list_sub_runs("inv_1").await?.len(), 2);
    assert_eq!(ro.list_run_processes("inv_1").await?.len(), 2);
    assert!(
        ro.upsert_run_processes("inv_1", &[process(43, 1)])
            .await
            .is_err()
    );
    lock.release();

    assert_eq!(
        files_under(data.path())?,
        app_files,
        "nothing under the app data folder"
    );
    let in_app: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('sub_runs', 'run_processes')",
    )
    .fetch_one(app.pool())
    .await?;
    assert_eq!(in_app, 0);
    Ok(())
}

#[tokio::test]
async fn an_upsert_changes_one_row_and_another_workspace_sees_none() -> TestResult {
    let (ws_a, ws_b) = (TempDir::new()?, TempDir::new()?);
    let a = WorkspaceDb::connect(&WorkspacePaths::of(ws_a.path()).store_db).await?;
    let b = WorkspaceDb::connect(&WorkspacePaths::of(ws_b.path()).store_db).await?;
    let node = NodeId::new("node_a");
    let mut record = SubRunRecord::started(SubRunId::new("sub_1"), "inv_1", 100);
    a.upsert_sub_run(None, &node, &record, &[], None).await?;
    record.state = SubRunState::Done;
    record.ended_at_utc_ms = Some(400);
    record.tokens = Some(SubRunTokens::default());
    a.upsert_sub_run(None, &node, &record, &[], None).await?;
    assert_eq!(a.list_sub_runs("inv_1").await?, [record.clone()]);
    let mut seen = process(7, 10);
    a.upsert_run_processes("inv_1", &[seen.clone()]).await?;
    (seen.last_seen_utc_ms, seen.left_running) = (30, true);
    seen.ended_by = Some(ProcessEndedBy::Run);
    a.upsert_run_processes("inv_1", &[seen.clone()]).await?;
    assert_eq!(a.list_run_processes("inv_1").await?, [seen]);

    assert!(b.list_sub_runs("inv_1").await?.is_empty());
    assert!(b.get_sub_run(&record.id).await?.is_none());
    assert!(b.list_run_processes("inv_1").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn texts_over_64_kb_go_to_the_workspace_blob_store_and_read_back() -> TestResult {
    let ws = TempDir::new()?;
    let paths = WorkspacePaths::of(ws.path());
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let prompt = "é".repeat(40_000);
    let transcript = "t".repeat(70_000);
    let mut record = SubRunRecord::started(SubRunId::new("sub_big"), "inv_1", 1);
    record.prompt = Some(prompt.clone());
    let node = NodeId::new("node_a");
    db.upsert_sub_run(Some(&paths.assets), &node, &record, &[], Some(&transcript))
        .await?;
    let detail = db.get_sub_run(&record.id).await?.ok_or("missing")?;
    let cas = FsAssetStore::new(&paths.assets);
    for (whole, cut, blob) in [
        (&prompt, detail.sub_run.prompt, detail.prompt_blob),
        (&transcript, detail.transcript, detail.transcript_blob),
    ] {
        let (cut, blob) = (cut.ok_or("no prefix")?, blob.ok_or("no blob")?);
        assert!(cut.len() <= 64 * 1024 && whole.starts_with(&cut));
        assert_eq!(
            (blob.size_bytes, blob.truncated),
            (u64::try_from(whole.len())?, true)
        );
        let mut back = String::new();
        cas.open_read(&blob.blake3_hash)
            .await?
            .read_to_string(&mut back)
            .await?;
        assert_eq!(&back, whole);
    }
    assert_eq!(detail.result_blob, None);
    Ok(())
}

#[tokio::test]
async fn a_command_that_is_no_program_name_is_refused_and_nothing_is_written() -> TestResult {
    let ws = TempDir::new()?;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(ws.path()).store_db).await?;
    let long = "x".repeat(301);
    let bad = [
        "sh\n-c",
        "sh\r",
        "a\0b",
        &long,
        "/usr/bin/node",
        "C:\\Tools\\node.exe",
    ];
    for bad in bad.into_iter().chain(["mysql -pSecret", "node --inspect"]) {
        let mut wrong = process(9, 1);
        wrong.command = bad.to_owned();
        let res = db
            .upsert_run_processes("inv_1", &[process(8, 1), wrong])
            .await;
        let Err(DaemonError::Unprocessable(message)) = res else {
            return Err(format!("not refused: {bad:?}").into());
        };
        assert!(!message.contains(bad), "the text is never repeated");
    }
    assert!(db.list_run_processes("inv_1").await?.is_empty());
    let (mut longest, mut spaced) = (process(9, 1), process(10, 1));
    longest.command = "ü".repeat(300);
    spaced.command = "Code Helper (Renderer)".to_owned();
    db.upsert_run_processes("inv_1", &[longest, spaced]).await?;
    assert_eq!(db.list_run_processes("inv_1").await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn two_writes_that_each_know_two_columns_leave_all_four_set() -> TestResult {
    let ws = TempDir::new()?;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(ws.path()).store_db).await?;
    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms)
         VALUES ('inv_1', 'run_1', 'node_1', 'agent_1', 1)",
    )
    .execute(db.pool())
    .await?;
    let sub_agents = InvocationInsideColumns {
        sub_agent_count: Some(2),
        accounting: Some(SubAgentTokenAccounting::AddedSeparately),
        ..InvocationInsideColumns::default()
    };
    let switch_and_processes = InvocationInsideColumns {
        sub_agents_setting: Some(true),
        processes_more: Some(3),
        ..InvocationInsideColumns::default()
    };
    assert!(db.record_invocation_inside("inv_1", &sub_agents).await?);
    assert!(
        db.record_invocation_inside("inv_1", &switch_and_processes)
            .await?
    );
    let all = InvocationInsideColumns {
        sub_agents_setting: Some(true),
        processes_more: Some(3),
        ..sub_agents
    };
    assert_eq!(db.invocation_inside_columns("inv_1").await?, Some(all));
    Ok(())
}

#[tokio::test]
async fn a_store_of_the_version_before_upgrades_and_its_rows_read_not_recorded() -> TestResult {
    let ws = TempDir::new()?;
    let store = WorkspacePaths::of(ws.path()).store_db;
    let db = WorkspaceDb::connect(&store).await?;
    sqlx::raw_sql(
        "DROP TABLE sub_runs; DROP TABLE run_processes;
         ALTER TABLE invocations DROP COLUMN sub_agent_count;
         ALTER TABLE invocations DROP COLUMN sub_agent_accounting;
         ALTER TABLE invocations DROP COLUMN sub_agents_setting;
         ALTER TABLE invocations DROP COLUMN processes_more;
         INSERT INTO invocations (id, run_id, node_id, agent_id, succeeded, started_at_utc_ms,
             duration_ms, input_tokens, output_tokens, cost_usd, kind, final_text)
         VALUES ('inv_old', 'run_old', 'node_old', 'agent_old', 1, 77, 900, 12, 34, 0.5,
             'work', 'done');
         PRAGMA user_version = 37;",
    )
    .execute(db.pool())
    .await?;
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('invocations') ORDER BY cid")
            .fetch_all(db.pool())
            .await?;
    let snapshot = |pool: sqlx::SqlitePool| {
        let columns = columns.clone();
        async move {
            let mut values = Vec::new();
            for col in columns {
                let sql = format!("SELECT quote(\"{col}\") FROM invocations WHERE id = 'inv_old'");
                let value: String = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                    .fetch_one(&pool)
                    .await?;
                values.push(value);
            }
            Ok::<_, sqlx::Error>(values)
        }
    };
    let before = snapshot(db.pool().clone()).await?;
    db.pool().close().await;

    let db = WorkspaceDb::connect(&store).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(db.pool())
        .await?;
    assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (66, 66));
    assert_eq!(
        snapshot(db.pool().clone()).await?,
        before,
        "every value kept"
    );
    let not_recorded = InvocationInsideColumns::default();
    assert_eq!(
        db.invocation_inside_columns("inv_old").await?,
        Some(not_recorded),
        "sub_agent_count NULL: not recorded; sub_agents_setting NULL: no layer set it"
    );
    assert!(db.list_sub_runs("inv_old").await?.is_empty());

    // Recorded with no sub-agent and no layer setting the switch, then switched off.
    let recorded = InvocationInsideColumns {
        sub_agent_count: Some(0),
        accounting: Some(SubAgentTokenAccounting::NotReported),
        sub_agents_setting: None,
        processes_more: Some(0),
    };
    assert!(db.record_invocation_inside("inv_old", &recorded).await?);
    assert_eq!(
        db.invocation_inside_columns("inv_old").await?,
        Some(recorded)
    );
    let off = InvocationInsideColumns {
        sub_agents_setting: Some(false),
        ..recorded
    };
    assert!(db.record_invocation_inside("inv_old", &off).await?);
    assert_eq!(db.invocation_inside_columns("inv_old").await?, Some(off));
    assert!(!db.record_invocation_inside("inv_none", &off).await?);
    assert_eq!(db.invocation_inside_columns("inv_none").await?, None);

    // Stopped half way (tables made, version not yet written): the next open finishes it.
    sqlx::query("PRAGMA user_version = 37")
        .execute(db.pool())
        .await?;
    db.pool().close().await;
    let db = WorkspaceDb::connect(&store).await?;
    assert_eq!(db.invocation_inside_columns("inv_old").await?, Some(off));
    Ok(())
}
