//! Persistence, execution, CAS offload, and read-only HTTP routes for linked-folder
//! `check_command` test results (EPC-008 FTR-RESULTS).

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    AssetKind, AssetStore, Blake3Hash, CardId, CheckCommandEvidence, FolderAccessMode,
    LinkedFolder, NodeId, RunId, Session, SessionId, TestCaseEntry, TestIterationDelta,
    TestResultsResponse, TestRunReport, TurnId, generate_prefixed_ulid, is_safe_relative_path,
    now_utc_ms,
};
use flow_engine::{
    mask_secrets,
    test_results::{compute_test_delta, parse_test_output},
};
use sqlx::{Row, sqlite::SqliteRow};
use tokio::io::AsyncReadExt;

use crate::{
    error::{DaemonError, Spec002ApiError},
    output_probe::run_check_command_captured,
    routes::AppState,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

const CHECK_CMD_TIMEOUT: Duration =
    Duration::from_secs(flow_engine::session_engine::retest::CHECK_TIMEOUT_SECS);
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
const MAX_JUNIT_XML_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_HYDRATE_RAW_BYTES: u64 = 512 * 1024;

const SELECT_TEST_RUNS: &str = "SELECT id, session_id, run_id, card_id, turn_id, folder_id, \
    iteration, command, runner_format, exit_code, passed, parsed, total_count, passed_count, \
    failed_count, skipped_count, fixed_count, broken_count, raw_output_hash, raw_output_preview, \
    recorded_at_utc_ms FROM test_runs WHERE session_id = ?1 AND (?2 IS NULL OR card_id = ?2) \
    ORDER BY CASE WHEN ?2 IS NOT NULL THEN iteration END DESC, \
             recorded_at_utc_ms DESC, iteration DESC, id DESC";

const INSERT_TEST_RUN: &str = "INSERT INTO test_runs (id, session_id, run_id, card_id, turn_id, \
    folder_id, iteration, command, runner_format, exit_code, passed, parsed, total_count, \
    passed_count, failed_count, skipped_count, fixed_count, broken_count, raw_output_hash, \
    raw_output_preview, recorded_at_utc_ms) \
    VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)";

/// Read-only HTTP router exposing card and session test-result history.
pub fn test_results_router() -> Router<AppState> {
    Router::new()
        .route("/cards/{id}/test-results", get(get_card_test_results))
        .route(
            "/sessions/{id}/cards/{card_id}/test-results",
            get(get_session_card_test_results),
        )
        .route("/sessions/{id}/test-results", get(get_session_test_results))
}

fn check_failed(ev: &CheckCommandEvidence) -> bool {
    ev.timed_out || ev.exit_code != Some(0)
}

fn enum_str<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn parse_enum<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, DaemonError> {
    serde_json::from_value(serde_json::Value::String(s.to_owned()))
        .map_err(|e| DaemonError::Database(format!("bad test-result enum '{s}': {e}")))
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

async fn read_junit_xml(workdir: &Path, rel: &str) -> Option<String> {
    let bad_seg = |s: &str| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon");
    if !is_safe_relative_path(rel) || rel.split(['/', '\\']).any(bad_seg) {
        return None;
    }
    let full = workdir.join(rel);
    let meta = tokio::fs::symlink_metadata(&full).await.ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_JUNIT_XML_BYTES {
        return None;
    }
    let root = tokio::fs::canonicalize(workdir).await.ok()?;
    let real = tokio::fs::canonicalize(&full).await.ok()?;
    let inside = real.strip_prefix(&root).ok()?;
    if inside
        .components()
        .any(|c| c.as_os_str().to_str().is_none_or(bad_seg))
    {
        return None;
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(&real)
        .await
        .ok()?
        .take(MAX_JUNIT_XML_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    let max = usize::try_from(MAX_JUNIT_XML_BYTES).unwrap_or(usize::MAX);
    (bytes.len() <= max).then(|| String::from_utf8(bytes).ok())?
}

async fn load_entries<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    exec: E,
    run_id: &str,
) -> Result<Vec<TestCaseEntry>, DaemonError> {
    let rows: Vec<(String, String, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT test_name, state, duration_ms, message FROM test_results \
         WHERE test_run_id = ?1 ORDER BY ord ASC",
    )
    .bind(run_id)
    .fetch_all(exec)
    .await?;
    rows.into_iter()
        .map(|(name, st, dur, message)| {
            Ok(TestCaseEntry {
                name,
                state: parse_enum(&st)?,
                duration_ms: dur.and_then(|d| u64::try_from(d).ok()),
                message,
            })
        })
        .collect()
}

pub(crate) struct CheckCtx<'a> {
    pub store: &'a WorkspaceStore,
    pub session_id: &'a SessionId,
    pub run_id: &'a RunId,
    pub card_id: Option<&'a CardId>,
    pub turn_id: &'a TurnId,
    pub node_id: &'a NodeId,
}

/// Runs configured `check_command`s for a completed card or integration unit, parses JUnit XML or
/// stdout/stderr, offloads unparseable raw output to workspace CAS, and persists `test_runs` /
/// `test_results` rows inside a `BEGIN IMMEDIATE` transaction.
pub(crate) async fn run_unit_folder_checks(
    ctx: &CheckCtx<'_>,
    card_worktree: Option<&Path>,
    branch_repo: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<Option<CheckCommandEvidence>, DaemonError> {
    let CheckCtx {
        store,
        session_id,
        card_id,
        ..
    } = *ctx;
    let Some(session) = store.db().get_session(session_id, None).await? else {
        return Ok(None);
    };
    let bindings = session.folder_bindings.as_deref().unwrap_or_default();
    let folders = store
        .db()
        .list_linked_folders()
        .await
        .map_err(|e| DaemonError::Database(e.to_string()))?;
    let mut rw: Vec<_> = folders
        .into_iter()
        .filter(|f| {
            f.access == FolderAccessMode::ReadWrite
                && (bindings.is_empty() || bindings.iter().any(|b| b.folder_id == f.id))
        })
        .collect();
    if let Some(fid) = card_id.and_then(|cid| {
        session
            .cards
            .iter()
            .find(|c| &c.id == cid)
            .and_then(|c| c.folder_id.as_deref())
    }) && rw.iter().any(|f| f.id == fid)
    {
        rw.retain(|f| f.id == fid);
    }
    let runnable: Vec<(LinkedFolder, String)> = rw
        .into_iter()
        .filter_map(|f| {
            let cmd = f.check_command.as_deref()?.trim().to_owned();
            (!cmd.is_empty()).then_some((f, cmd))
        })
        .collect();
    if runnable.is_empty() {
        return Ok(None);
    }
    // The check command inherits only what the project's rules for checks pass (EPC-018).
    let root = &store.paths().workspace_root;
    let env = crate::env_policy::workspace_hook_env(data_dir, root)
        .await
        .map_err(DaemonError::Unprocessable)?;
    let mut chosen: Option<CheckCommandEvidence> = None;
    for (folder, cmd) in &runnable {
        let folder_wt = card_id
            .and_then(|cid| store.paths().card_worktree(session_id, &folder.id, cid))
            .filter(|p| p.is_dir());
        let workdir = if branch_repo.is_none_or(|r| r == folder.path.as_path()) {
            card_worktree
                .or(folder_wt.as_deref())
                .unwrap_or(&folder.path)
        } else {
            folder_wt.as_deref().unwrap_or(&folder.path)
        };
        let ev = execute_and_persist(ctx, folder, workdir, cmd, &env).await?;
        if chosen.is_none() || (check_failed(&ev) && !chosen.as_ref().is_some_and(check_failed)) {
            chosen = Some(ev);
        }
    }
    Ok(chosen)
}

/// Where a card's re-test on the combined code files its check run: the card's run (`None`:
/// it has none, and the run is not kept), turn and node, as a unit's own check does.
pub(crate) struct RetestCheck<'a> {
    pub store: &'a WorkspaceStore,
    pub session_id: &'a SessionId,
    pub run_id: Option<&'a RunId>,
    pub card_id: &'a CardId,
    pub turn_id: &'a TurnId,
    pub node_id: &'a NodeId,
}

/// Runs `folder`'s check `command` in the card's worktree `workdir` for its re-test, with the
/// environment the project's rules for checks pass, and keeps it as the card's next check run
/// in that folder (its iteration, and the fixed and broken tests against the one before). Only
/// the card's own worktree: never the person's checkout, which is not the combined code.
pub(crate) async fn run_retest_check(
    check: &RetestCheck<'_>,
    folder: &LinkedFolder,
    workdir: &Path,
    command: &str,
    data_dir: Option<&Path>,
) -> Result<CheckCommandEvidence, DaemonError> {
    let root = &check.store.paths().workspace_root;
    let env = crate::env_policy::workspace_hook_env(data_dir, root)
        .await
        .map_err(DaemonError::Unprocessable)?;
    let Some(run_id) = check.run_id else {
        let captured = run_check_command_captured(
            workdir,
            command,
            &env,
            CHECK_CMD_TIMEOUT,
            MAX_CAPTURE_BYTES,
        );
        return Ok(captured.await.0);
    };
    let ctx = CheckCtx {
        store: check.store,
        session_id: check.session_id,
        run_id,
        card_id: Some(check.card_id),
        turn_id: check.turn_id,
        node_id: check.node_id,
    };
    execute_and_persist(&ctx, folder, workdir, command, &env).await
}

async fn execute_and_persist(
    ctx: &CheckCtx<'_>,
    folder: &LinkedFolder,
    workdir: &Path,
    command: &str,
    env: &[String],
) -> Result<CheckCommandEvidence, DaemonError> {
    let (ev, raw_bytes) =
        run_check_command_captured(workdir, command, env, CHECK_CMD_TIMEOUT, MAX_CAPTURE_BYTES)
            .await;
    let exit = (!ev.timed_out).then_some(ev.exit_code).flatten();
    let xml = match folder.junit_report_path.as_deref() {
        Some(rel) => read_junit_xml(workdir, rel).await,
        None => None,
    };
    let raw_text = String::from_utf8_lossy(&raw_bytes);
    let mut parsed = parse_test_output(xml.as_deref(), &raw_text, exit);
    // Nothing of the check's output is stored or served unmasked (the log, its preview, the
    // test names and messages), as every other stored run text.
    for entry in &mut parsed.entries {
        entry.name = mask_secrets(&entry.name).into_owned();
        entry.message = entry
            .message
            .as_deref()
            .map(|m| mask_secrets(m).into_owned());
    }
    let trs_id = generate_prefixed_ulid("trs");
    let (raw_hash, raw_preview) = if !parsed.parsed && !raw_bytes.is_empty() {
        let masked = mask_secrets(&raw_text);
        let h = ctx
            .store
            .asset_store()
            .put_bytes(
                masked.as_bytes(),
                &format!("{trs_id}.log"),
                AssetKind::Log,
                "text/plain",
                ctx.node_id,
            )
            .await
            .inspect_err(|err| tracing::warn!(error = %err, %trs_id, "CAS offload failed"))
            .ok()
            .map(|a| a.hash);
        (h, truncate_utf8(&masked, MAX_PREVIEW_BYTES).to_owned())
    } else {
        (None, String::new())
    };
    let mut tx = ctx.store.db().pool().begin_with("BEGIN IMMEDIATE").await?;
    let prev: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT id, iteration, parsed FROM test_runs \
         WHERE session_id = ?1 AND ((?2 IS NULL AND card_id IS NULL) OR card_id = ?2) \
           AND folder_id = ?3 ORDER BY iteration DESC, recorded_at_utc_ms DESC, id DESC LIMIT 1",
    )
    .bind(ctx.session_id.as_str())
    .bind(ctx.card_id.map(CardId::as_str))
    .bind(&folder.id)
    .fetch_optional(&mut *tx)
    .await?;
    let iter = prev.as_ref().map_or(1, |(_, n, _)| {
        u32::try_from(*n).unwrap_or(0).saturating_add(1)
    });
    let (fixed, broken) = if let Some((pid, _, p_ok)) = &prev
        && *p_ok != 0
        && parsed.parsed
    {
        let d = compute_test_delta(&load_entries(&mut *tx, pid).await?, &parsed.entries);
        (Some(i64::from(d.fixed)), Some(i64::from(d.broken)))
    } else {
        (None, None)
    };
    let mut ins = sqlx::query(INSERT_TEST_RUN)
        .bind(&trs_id)
        .bind(ctx.session_id.as_str())
        .bind(ctx.run_id.as_str())
        .bind(ctx.card_id.map(CardId::as_str))
        .bind(ctx.turn_id.as_str())
        .bind(&folder.id)
        .bind(i64::from(iter))
        .bind(command)
        .bind(parsed.runner_format.map(enum_str))
        .bind(exit.map(i64::from));
    for v in [
        i64::from(parsed.passed),
        i64::from(parsed.parsed),
        i64::from(parsed.total_count),
        i64::from(parsed.passed_count),
        i64::from(parsed.failed_count),
        i64::from(parsed.skipped_count),
    ] {
        ins = ins.bind(v);
    }
    ins.bind(fixed)
        .bind(broken)
        .bind(raw_hash.as_ref().map(|h| h.0.as_str()))
        .bind(&raw_preview)
        .bind(now_utc_ms())
        .execute(&mut *tx)
        .await?;
    for (ord, e) in parsed.entries.iter().enumerate() {
        sqlx::query(
            "INSERT INTO test_results (test_run_id, ord, test_name, state, duration_ms, message) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&trs_id)
        .bind(i64::try_from(ord).unwrap_or(i64::MAX))
        .bind(&e.name)
        .bind(enum_str(e.state))
        .bind(e.duration_ms.and_then(|d| i64::try_from(d).ok()))
        .bind(e.message.as_deref())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ev)
}

async fn hydrate_row(
    store: &WorkspaceStore,
    row: &SqliteRow,
) -> Result<TestRunReport, DaemonError> {
    let id: String = row.try_get("id")?;
    let parsed = row.try_get::<i64, _>("parsed")? != 0;
    let delta = row
        .try_get::<Option<i64>, _>("fixed_count")?
        .zip(row.try_get::<Option<i64>, _>("broken_count")?)
        .map(|(f, b)| TestIterationDelta {
            fixed: u32::try_from(f).unwrap_or(0),
            broken: u32::try_from(b).unwrap_or(0),
        });
    let hash = row
        .try_get::<Option<String>, _>("raw_output_hash")?
        .map(Blake3Hash);
    let preview: String = row.try_get("raw_output_preview")?;
    let (entries, raw_output) = if parsed {
        (load_entries(store.db().pool(), &id).await?, None)
    } else {
        let cas = match hash.as_ref() {
            Some(h) => match store.asset_store().open_read(h).await {
                Ok(f) => {
                    let mut buf = Vec::new();
                    f.take(MAX_HYDRATE_RAW_BYTES)
                        .read_to_end(&mut buf)
                        .await
                        .ok()
                        .map(|_| String::from_utf8_lossy(&buf).into_owned())
                }
                Err(_) => None,
            },
            None => None,
        };
        (
            Vec::new(),
            cas.or_else(|| (!preview.is_empty()).then_some(preview)),
        )
    };
    let u32c = |c| Ok::<u32, DaemonError>(u32::try_from(row.try_get::<i64, _>(c)?).unwrap_or(0));
    let fmt_raw: Option<String> = row.try_get("runner_format")?;
    Ok(TestRunReport {
        id,
        session_id: SessionId::new(row.try_get::<String, _>("session_id")?),
        run_id: RunId::from(row.try_get::<String, _>("run_id")?),
        card_id: row
            .try_get::<Option<String>, _>("card_id")?
            .map(CardId::new),
        turn_id: TurnId::new(row.try_get::<String, _>("turn_id")?),
        folder_id: row.try_get("folder_id")?,
        iteration: u32c("iteration")?,
        command: row.try_get("command")?,
        runner_format: fmt_raw.as_deref().map(parse_enum).transpose()?,
        exit_code: row
            .try_get::<Option<i64>, _>("exit_code")?
            .and_then(|c| i32::try_from(c).ok()),
        passed: row.try_get::<i64, _>("passed")? != 0,
        parsed,
        total_count: u32c("total_count")?,
        passed_count: u32c("passed_count")?,
        failed_count: u32c("failed_count")?,
        skipped_count: u32c("skipped_count")?,
        delta,
        raw_output_hash: hash,
        raw_output,
        entries,
        recorded_at_utc_ms: row.try_get("recorded_at_utc_ms")?,
    })
}

/// Lists persisted [`TestRunReport`] rows for a session (or one card inside it) read-only.
pub(crate) async fn list_test_runs(
    store: &WorkspaceStore,
    session_id: &SessionId,
    card_id: Option<&CardId>,
) -> Result<Vec<TestRunReport>, DaemonError> {
    let rows = sqlx::query(SELECT_TEST_RUNS)
        .bind(session_id.as_str())
        .bind(card_id.map(CardId::as_str))
        .fetch_all(store.db().pool())
        .await?;
    let mut reports = Vec::with_capacity(rows.len());
    for row in &rows {
        reports.push(hydrate_row(store, row).await?);
    }
    Ok(reports)
}

async fn find_session_ro(
    state: &AppState,
    sid: &SessionId,
) -> ApiResult<(Arc<WorkspaceStore>, Session)> {
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let p = Some((&entry.id, entry.name.as_str()));
                Ok(store.db().get_session(&sid, p).await?.map(|s| (store, s)))
            }
        })
        .await?;
    found.into_write_result(format!("Session '{sid}' not found"))
}

async fn get_card_test_results(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<TestResultsResponse>> {
    let cid = CardId::new(id);
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let cid = cid.clone();
            async move {
                let p = Some((&entry.id, entry.name.as_str()));
                let sessions = store.db().list_sessions(p).await?;
                Ok(sessions
                    .into_iter()
                    .find(|s| s.cards.iter().any(|c| c.id == cid))
                    .map(|s| (store, s.id)))
            }
        })
        .await?;
    let (store, sid) = found.into_write_result(format!("Card '{cid}' not found"))?;
    Ok(Json(TestResultsResponse {
        runs: list_test_runs(&store, &sid, Some(&cid)).await?,
    }))
}

async fn get_session_card_test_results(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
) -> ApiResult<Json<TestResultsResponse>> {
    let (sid, cid) = (SessionId::new(id), CardId::new(card_id));
    let (store, session) = find_session_ro(&state, &sid).await?;
    if !session.cards.iter().any(|c| c.id == cid) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{cid}' not found in session '{sid}'"
        )));
    }
    Ok(Json(TestResultsResponse {
        runs: list_test_runs(&store, &sid, Some(&cid)).await?,
    }))
}

async fn get_session_test_results(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<TestResultsResponse>> {
    let sid = SessionId::new(id);
    let (store, _) = find_session_ro(&state, &sid).await?;
    Ok(Json(TestResultsResponse {
        runs: list_test_runs(&store, &sid, None).await?,
    }))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix {
        use super::super::*;
        use crate::{projects_db::WorkspaceProjectRecord, workspace_stores::WorkspaceStores};
        use flow_contracts::{DEFAULT_CORE_INSTRUCTION, TestCaseState, TestRunnerFormat};
        use flow_engine::test_results::format_test_delta;
        use tempfile::TempDir;

        type TestResult = Result<(), Box<dyn std::error::Error>>;

        async fn setup_store(
            ws: &Path,
            folders: Vec<LinkedFolder>,
            card_folder_id: Option<String>,
        ) -> Result<(Arc<WorkspaceStore>, SessionId, CardId), Box<dyn std::error::Error>> {
            let stores = WorkspaceStores::new();
            let store = stores.open(ws).await?;
            let now = now_utc_ms();
            store
                .db()
                .upsert_workspace_project(&WorkspaceProjectRecord {
                    description: String::new(),
                    asset_output_subdir: "outputs".to_owned(),
                    core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
                    linked_folders: folders,
                    settings: None,
                    updated_at_utc_ms: now,
                })
                .await?;
            let (sid, cid) = (SessionId::generate(), CardId::generate());
            let session: Session = serde_json::from_value(serde_json::json!({
                "id": sid, "project_id": null, "project_name": "Test", "title": "Test Session",
                "brief": "", "status": "Running", "yolo_enabled": false, "delivered_round": 0,
                "current_round": 1, "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
                "active_turn_id": null, "linked_run_id": null, "turns": [],
                "cards": [{
                    "id": cid, "session_id": sid, "code": "C-1", "title": "Card 1", "brief": "",
                    "column": "InProgress", "group_name": null, "folder_id": card_folder_id,
                    "tags": [], "depends_on_codes": [], "assigned_agent_name": null,
                    "author_name": "Dev", "round": 1, "iteration": 1, "max_iterations": 3,
                    "size": "M", "branch_name": null, "commits_count": 0,
                    "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0,
                    "updated_at_utc_ms": now
                }],
                "timeline": [], "assets": [], "created_at_utc_ms": now, "updated_at_utc_ms": now
            }))?;
            store.db().create_session(&session).await?;
            Ok((store, sid, cid))
        }

        fn mk_folder(
            id: &str,
            path: &Path,
            access: FolderAccessMode,
            check_command: Option<&str>,
            junit_report_path: Option<&str>,
        ) -> LinkedFolder {
            LinkedFolder {
                id: id.to_owned(),
                path: path.to_path_buf(),
                label: id.to_owned(),
                is_primary_output: access == FolderAccessMode::ReadWrite,
                access,
                is_writable_on_disk: access == FolderAccessMode::ReadWrite,
                git_branch: None,
                description: String::new(),
                default_target_branch: None,
                check_command: check_command.map(str::to_owned),
                junit_report_path: junit_report_path.map(str::to_owned),
                preview_command: None,
                preview_path: None,
                proposed_preview_command: None,
                preview_command_read_at_utc_ms: None,
                preview_first_start_warned_at_utc_ms: None,
                hooks_enabled: None,
                allow_submodule_commits: None,
                ignored_files_to_copy: None,
                is_git_repo: None,
                link_status: None,
                asset_rules: None,
            }
        }

        #[tokio::test]
        async fn junit_xml_parses_failures_first_and_rejects_symlink_escape() -> TestResult {
            let tmp = TempDir::new()?;
            let ws = std::fs::canonicalize(tmp.path())?;
            let outside = TempDir::new()?;
            let outside_xml = outside.path().join("leak.xml");
            std::fs::write(
                &outside_xml,
                r#"<testsuite><testcase name="leaked"/></testsuite>"#,
            )?;
            let cmd = concat!(
                "mkdir -p reports && cat > reports/junit.xml <<'EOF'\n",
                "<testsuite tests=\"3\">\n",
                "  <testcase classname=\"auth\" name=\"passes\" time=\"0.01\"/>\n",
                "  <testcase classname=\"auth\" name=\"skips\" time=\"0.00\"><skipped/></testcase>\n",
                "  <testcase classname=\"auth\" name=\"fails\" time=\"0.02\"><failure message=\"boom\"/></testcase>\n",
                "</testsuite>\nEOF\nexit 1"
            );
            let folder = mk_folder(
                "fld_1",
                &ws,
                FolderAccessMode::ReadWrite,
                Some(cmd),
                Some("reports/junit.xml"),
            );
            let (store, sid, cid) =
                setup_store(&ws, vec![folder], Some("fld_1".to_owned())).await?;
            let ev = run_unit_folder_checks(
                &CheckCtx {
                    store: &store,
                    session_id: &sid,
                    run_id: &RunId::from("run_j1"),
                    card_id: Some(&cid),
                    turn_id: &TurnId::new("trn_1"),
                    node_id: &NodeId::from("qa"),
                },
                Some(&ws),
                None,
                None,
            )
            .await?;
            assert_eq!(ev.as_ref().and_then(|e| e.exit_code), Some(1));

            let runs = list_test_runs(&store, &sid, Some(&cid)).await?;
            assert_eq!(runs.len(), 1);
            let r = &runs[0];
            assert_eq!(r.run_id, RunId::from("run_j1"));
            assert_eq!(r.runner_format, Some(TestRunnerFormat::JunitXml));
            assert!(!r.passed && r.parsed && r.exit_code == Some(1));
            assert_eq!(
                (
                    r.total_count,
                    r.failed_count,
                    r.passed_count,
                    r.skipped_count
                ),
                (3, 1, 1, 1)
            );
            assert_eq!(r.entries[0].state, TestCaseState::Failed);
            assert_eq!(r.entries[0].name, "auth::fails");
            assert_eq!(r.raw_output, None);

            std::fs::remove_file(ws.join("reports/junit.xml"))?;
            std::os::unix::fs::symlink(&outside_xml, ws.join("reports/junit.xml"))?;
            assert_eq!(read_junit_xml(&ws, "reports/junit.xml").await, None);
            std::fs::write(ws.join(".prometheon/leak.xml"), "<testsuite/>")?;
            std::os::unix::fs::symlink(ws.join(".prometheon"), ws.join("reports_link"))?;
            assert_eq!(read_junit_xml(&ws, "reports_link/leak.xml").await, None);
            Ok(())
        }

        #[tokio::test]
        async fn cargo_vitest_nonzero_override_and_cas_fallback() -> TestResult {
            let tmp = TempDir::new()?;
            let ws = std::fs::canonicalize(tmp.path())?;
            let cargo_nonzero = "printf 'test a::ok ... ok\\ntest b::ok ... ok\\n'; exit 1";
            let folder = mk_folder(
                "fld_1",
                &ws,
                FolderAccessMode::ReadWrite,
                Some(cargo_nonzero),
                None,
            );
            let (store, sid, cid) = setup_store(&ws, vec![folder], None).await?;
            run_unit_folder_checks(
                &CheckCtx {
                    store: &store,
                    session_id: &sid,
                    run_id: &RunId::from("run_1"),
                    card_id: Some(&cid),
                    turn_id: &TurnId::new("trn_1"),
                    node_id: &NodeId::from("dev"),
                },
                Some(&ws),
                None,
                None,
            )
            .await?;

            let vitest_ok =
                "printf '✓ src/app.test.ts (2 tests) 5ms\\n  ✓ adds 1ms\\n  ✓ subs 2ms\\n'";
            store
                .db()
                .upsert_linked_folder(&mk_folder(
                    "fld_1",
                    &ws,
                    FolderAccessMode::ReadWrite,
                    Some(vitest_ok),
                    None,
                ))
                .await?;
            run_unit_folder_checks(
                &CheckCtx {
                    store: &store,
                    session_id: &sid,
                    run_id: &RunId::from("run_2"),
                    card_id: Some(&cid),
                    turn_id: &TurnId::new("trn_1"),
                    node_id: &NodeId::from("dev"),
                },
                Some(&ws),
                None,
                None,
            )
            .await?;

            let raw_cmd = "printf 'custom unparseable verification failure\\nline two\\n'; exit 2";
            store
                .db()
                .upsert_linked_folder(&mk_folder(
                    "fld_1",
                    &ws,
                    FolderAccessMode::ReadWrite,
                    Some(raw_cmd),
                    None,
                ))
                .await?;
            run_unit_folder_checks(
                &CheckCtx {
                    store: &store,
                    session_id: &sid,
                    run_id: &RunId::from("run_3"),
                    card_id: Some(&cid),
                    turn_id: &TurnId::new("trn_1"),
                    node_id: &NodeId::from("dev"),
                },
                Some(&ws),
                None,
                None,
            )
            .await?;

            let runs = list_test_runs(&store, &sid, Some(&cid)).await?;
            assert_eq!(runs.len(), 3);
            assert_eq!(runs[0].iteration, 3);
            assert!(!runs[0].parsed && !runs[0].passed && runs[0].exit_code == Some(2));
            let cas_hash = runs[0]
                .raw_output_hash
                .as_ref()
                .ok_or("expected CAS hash")?;
            assert_eq!(
                runs[0].raw_output.as_deref(),
                Some("custom unparseable verification failure\nline two\n")
            );
            std::fs::remove_file(store.asset_store().blob_path(cas_hash)?)?;
            let hydrated_preview = list_test_runs(&store, &sid, Some(&cid)).await?;
            assert_eq!(
                hydrated_preview[0].raw_output.as_deref(),
                Some("custom unparseable verification failure\nline two\n")
            );
            assert_eq!(runs[1].iteration, 2);
            assert_eq!(runs[1].runner_format, Some(TestRunnerFormat::Vitest));
            assert!(runs[1].parsed && runs[1].passed && runs[1].passed_count == 2);
            assert_eq!(runs[2].iteration, 1);
            assert_eq!(runs[2].runner_format, Some(TestRunnerFormat::CargoTest));
            assert!(runs[2].parsed && !runs[2].passed && runs[2].passed_count == 2);
            Ok(())
        }

        #[tokio::test]
        async fn a_key_in_check_output_is_masked_in_stored_rows_and_the_cas_log() -> TestResult {
            let tmp = TempDir::new()?;
            let ws = std::fs::canonicalize(tmp.path())?;
            // The key is put together by the shell, so the stored command never holds it.
            let key = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
            let junit = concat!(
                "k=sk-proj-; mkdir -p reports && cat > reports/junit.xml <<EOF\n",
                "<testsuite tests=\"1\"><testcase classname=\"auth\" ",
                "name=\"uses ${k}abcdefghijklmnopqrstuvwxyz0123456789\">",
                "<failure message=\"saw ${k}abcdefghijklmnopqrstuvwxyz0123456789\"/>",
                "</testcase></testsuite>\nEOF\nexit 1"
            );
            let folder = |cmd| {
                let junit_path = (cmd == junit).then_some("reports/junit.xml");
                mk_folder(
                    "fld_1",
                    &ws,
                    FolderAccessMode::ReadWrite,
                    Some(cmd),
                    junit_path,
                )
            };
            let (store, sid, cid) = setup_store(&ws, vec![folder(junit)], None).await?;
            let raw = "k=sk-proj-; printf 'boot\\nOPENAI_API_KEY=%s\\n' \"${k}abcdefghijklmnopqrstuvwxyz0123456789\"; exit 2";
            for (n, cmd) in [junit, raw].into_iter().enumerate() {
                store.db().upsert_linked_folder(&folder(cmd)).await?;
                run_unit_folder_checks(
                    &CheckCtx {
                        store: &store,
                        session_id: &sid,
                        run_id: &RunId::from(format!("run_k{n}")),
                        card_id: Some(&cid),
                        turn_id: &TurnId::new("trn_1"),
                        node_id: &NodeId::from("qa"),
                    },
                    Some(&ws),
                    None,
                    None,
                )
                .await?;
            }

            let pool = store.db().pool();
            let previews: Vec<String> =
                sqlx::query_scalar("SELECT raw_output_preview FROM test_runs")
                    .fetch_all(pool)
                    .await?;
            let cases: Vec<(String, Option<String>)> =
                sqlx::query_as("SELECT test_name, message FROM test_results")
                    .fetch_all(pool)
                    .await?;
            let hashes: Vec<String> = sqlx::query_scalar(
                "SELECT raw_output_hash FROM test_runs WHERE raw_output_hash IS NOT NULL",
            )
            .fetch_all(pool)
            .await?;
            assert_eq!((previews.len(), cases.len(), hashes.len()), (2, 1, 1));
            let blob = std::fs::read(
                store
                    .asset_store()
                    .blob_path(&Blake3Hash(hashes[0].clone()))?,
            )?;
            let blob = String::from_utf8(blob)?;
            let (name, message) = &cases[0];
            let stored = [
                &previews[0],
                &previews[1],
                name,
                message.as_deref().unwrap_or_default(),
                &blob,
            ];
            for text in stored {
                assert!(!text.contains(key), "a stored check text holds the key");
            }
            assert_eq!(name, "auth::uses [secret removed]");
            assert_eq!(message.as_deref(), Some("saw [secret removed]"));
            assert!(
                blob.starts_with("boot\nOPENAI_API_KEY=[secret removed]"),
                "{blob}"
            );
            let runs = list_test_runs(&store, &sid, Some(&cid)).await?;
            assert!(
                runs.iter()
                    .all(|r| !serde_json::to_string(r).is_ok_and(|j| j.contains(key)))
            );
            Ok(())
        }

        #[tokio::test]
        async fn two_iteration_delta_reports_two_fixed_one_broke() -> TestResult {
            let tmp = TempDir::new()?;
            let ws = std::fs::canonicalize(tmp.path())?;
            let iter1 = "printf 'test t_fix_1 ... FAILED\\ntest t_fix_2 ... FAILED\\ntest t_broke ... ok\\ntest t_same ... ok\\n'; exit 1";
            let ro = mk_folder(
                "fld_ro",
                &ws,
                FolderAccessMode::ReadOnly,
                Some("exit 99"),
                None,
            );
            let rw = mk_folder(
                "fld_rw",
                &ws,
                FolderAccessMode::ReadWrite,
                Some(iter1),
                None,
            );
            let (store, sid, cid) = setup_store(&ws, vec![ro, rw], None).await?;
            run_unit_folder_checks(
                &CheckCtx {
                    store: &store,
                    session_id: &sid,
                    run_id: &RunId::from("run_i1"),
                    card_id: Some(&cid),
                    turn_id: &TurnId::new("trn_1"),
                    node_id: &NodeId::from("qa"),
                },
                Some(&ws),
                None,
                None,
            )
            .await?;

            let iter2 = "printf 'test t_fix_1 ... ok\\ntest t_fix_2 ... ok\\ntest t_broke ... FAILED\\ntest t_same ... ok\\n'; exit 1";
            store
                .db()
                .upsert_linked_folder(&mk_folder(
                    "fld_rw",
                    &ws,
                    FolderAccessMode::ReadWrite,
                    Some(iter2),
                    None,
                ))
                .await?;
            run_unit_folder_checks(
                &CheckCtx {
                    store: &store,
                    session_id: &sid,
                    run_id: &RunId::from("run_i2"),
                    card_id: Some(&cid),
                    turn_id: &TurnId::new("trn_1"),
                    node_id: &NodeId::from("qa"),
                },
                Some(&ws),
                None,
                None,
            )
            .await?;

            let runs = list_test_runs(&store, &sid, Some(&cid)).await?;
            assert_eq!(runs.len(), 2);
            assert_eq!(runs[0].iteration, 2);
            assert_eq!(
                runs[0].delta,
                Some(TestIterationDelta {
                    fixed: 2,
                    broken: 1
                })
            );
            assert_eq!(
                runs[0]
                    .delta
                    .as_ref()
                    .and_then(format_test_delta)
                    .as_deref(),
                Some("2 fixed, 1 broke")
            );
            assert_eq!(runs[1].iteration, 1);
            assert_eq!(runs[1].delta, None);
            Ok(())
        }
    }
}
