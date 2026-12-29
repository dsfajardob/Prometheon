//! Cleans the texts a workspace stored before masking (FTR-MASKING), once, at the write open that
//! upgrades its store under the folder lock (a read open never does). Files first: a blob that
//! holds a key-shaped value goes, so does the raw log of an invocation whose answer or reasoning
//! the mask changes, and the text files of runs and rounds are masked in place (run logs, the
//! files handed to a node, a session's round files). Then the rows of [`RUN_TEXT_TABLES`]
//! are masked, a batch per transaction with the place reached, and references to blobs that are
//! gone are cleared. Then `VACUUM`, the pre-upgrade copies go and one event gives the numbers.
//! Cut patches, code diffs and locked documents are never touched. A stopped or failed cleaning
//! goes on at the next write open; the store stays usable meanwhile.

use std::{
    borrow::Cow,
    collections::BTreeSet,
    io::ErrorKind,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AssetStore as _, Blake3Hash, NewEvent, NodeId, RunId, SessionEvent, SessionId, WorkspacePaths,
};
use flow_engine::{MaskedStream, mask_json_text, mask_secrets, replay_keys::inputs_dir};
use flow_git_cas::FsAssetStore;
use futures_util::TryStreamExt;
use serde_json::Value;
use sqlx::{AssertSqlSafe, Row, SqlitePool, sqlite::SqliteRow};
use tokio::io::AsyncWriteExt;

use crate::{
    db::WORKSPACE_SCHEMA_VERSION, error::DaemonError, event_store::WorkspaceEventStore,
    orphan_reaper::SYSTEM_CLEANUP_SESSION_ID, storage_compat,
};

/// The tables that hold the texts of runs, those the store masks where it writes them: every
/// text value of their rows is masked. `session_gate_decisions` is not one: a decision is a
/// person's (refused with a key) and the table is append-only.
pub const RUN_TEXT_TABLES: &str = "invocations tool_calls events agent_messages artifacts \
    node_runs runs sessions session_gates session_checkpoints review_comments builder_messages \
    builder_drafts builder_chats sub_runs run_processes chat_messages user_questions trial_runs \
    cut_runs assets session_rounds dashboard_points unpinned_kpis usage_records";
const BATCH: u64 = 200;
/// The ending of the file a masked file is written to before it is renamed over it.
const TMP_SUFFIX: &str = ".masked.tmp";
/// The blobs that hold a row's text past its first 64 KB, raw logs aside.
const BLOB_SQL: &str = "SELECT prompt_blob_hash FROM invocations \
    UNION SELECT reasoning_blob_hash FROM invocations \
    UNION SELECT output_blob_hash FROM invocations \
    UNION SELECT CAST(json_extract(p.value, '$.blob_hash') AS TEXT) FROM invocations i, \
      json_each(CASE WHEN json_valid(i.prompt_records_json) THEN i.prompt_records_json \
      ELSE '[]' END) p WHERE p.type = 'object' \
    UNION SELECT args_blob_hash FROM tool_calls UNION SELECT result_blob_hash FROM tool_calls \
    UNION SELECT blake3_hash FROM artifacts WHERE offloaded = 1 AND artifact_type <> 'code_diff' \
    UNION SELECT prompt_blob_hash FROM sub_runs UNION SELECT result_blob_hash FROM sub_runs \
    UNION SELECT transcript_blob_hash FROM sub_runs";
/// An invocation's raw log and a node's sealed log.
const LOG_SQL: &str = "SELECT log_blob_hash FROM invocations \
    UNION SELECT CAST(json_extract(log_asset_json, '$.hash') AS TEXT) FROM node_runs \
    WHERE json_valid(log_asset_json)";
/// Bytes put back into the user's files: cut patches, code diffs and locked documents.
const KEEP_SQL: &str = "SELECT patch_asset_hash FROM cut_runs \
    UNION SELECT blake3_hash FROM artifacts WHERE artifact_type = 'code_diff' \
    UNION SELECT CAST(json_extract(p.value, '$.content_hash') AS TEXT) FROM sessions s, \
      json_each(CASE WHEN json_valid(s.session_json) THEN s.session_json ELSE '{}' END, \
      '$.protected_documents') p WHERE p.type = 'object'";

/// Where a cleaning stops early, as a daemon stopped there leaves it (for tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrubStop {
    Never,
    AfterFiles,
    /// After this many rows of the tables.
    AfterRows(u64),
}

/// Cleans the store at `store_db` (open as `pool`, under the folder lock) unless it is done; a
/// store created now (`fresh`) holds nothing from before and is only marked done. Never fails the
/// open: a cleaning that cannot finish says so in its event and goes on at the next write open.
pub async fn run(pool: &SqlitePool, store_db: &Path, fresh: bool, stop: ScrubStop) {
    let state = sqlx::query_scalar::<_, String>("SELECT state FROM old_text_scrub WHERE id = 1")
        .fetch_optional(pool)
        .await;
    let result = match state {
        Ok(None) => return,
        Ok(Some(state)) if state == "done" => return,
        Ok(Some(_)) if fresh => set_state(pool, "done").await,
        Ok(Some(state)) => clean(pool, store_db, state, stop).await,
        Err(err) => Err(err.into()),
    };
    if let Err(err) = result {
        tracing::warn!(error = %err, "the texts stored before masking are not all cleaned yet");
        if let Err(err) = log_event(pool, false).await {
            tracing::warn!(error = %err, "the unfinished cleaning could not be logged");
        }
    }
}

/// Whether the store open as `pool` (read-only will do) still has old texts to clean: its
/// cleaning began and is not done. A store without the cleaning's row has none.
pub async fn pending(pool: &SqlitePool) -> bool {
    let state = sqlx::query_scalar::<_, String>("SELECT state FROM old_text_scrub WHERE id = 1")
        .fetch_optional(pool)
        .await;
    matches!(state, Ok(Some(state)) if state != "done")
}

async fn clean(
    pool: &SqlitePool,
    store_db: &Path,
    mut state: String,
    stop: ScrubStop,
) -> Result<(), DaemonError> {
    // Only a store at its workspace's place has files to clean; elsewhere (tests) rows only.
    let paths = (store_db.parent().and_then(Path::parent))
        .map(WorkspacePaths::of)
        .filter(|paths| paths.store_db == store_db);
    if state == "files" {
        if let Some(paths) = &paths {
            clean_files(pool, paths).await?;
        }
        set_state(pool, "rows").await?;
        if stop == ScrubStop::AfterFiles {
            return Ok(());
        }
        "rows".clone_into(&mut state);
    }
    if state == "rows" {
        let budget = match stop {
            ScrubStop::AfterRows(rows) => Some(rows),
            ScrubStop::Never | ScrubStop::AfterFiles => None,
        };
        if !clean_rows(pool, paths.as_ref(), budget).await? {
            return Ok(());
        }
        set_state(pool, "finish").await?;
    }
    // Updated rows leave their old bytes in free pages and in the write-ahead log.
    sqlx::query("VACUUM").execute(pool).await?;
    let busy: i64 = sqlx::query_scalar("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(pool)
        .await?;
    if busy != 0 {
        return Err(DaemonError::Internal(
            "the store's write-ahead log was in use".into(),
        ));
    }
    if paths.is_some() {
        let schema = u32::try_from(WORKSPACE_SCHEMA_VERSION).unwrap_or(u32::MAX);
        storage_compat::remove_backups_older_than(store_db, schema).await?;
    }
    log_event(pool, true).await
}

async fn set_state(pool: &SqlitePool, state: &str) -> Result<(), DaemonError> {
    sqlx::query("UPDATE old_text_scrub SET state = ?1 WHERE id = 1")
        .bind(state)
        .execute(pool)
        .await?;
    Ok(())
}

async fn bump(pool: &SqlitePool, count: &'static str) -> Result<(), DaemonError> {
    let sql = format!("UPDATE old_text_scrub SET {count} = {count} + 1 WHERE id = 1");
    sqlx::query(AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

/// Logs the counts in the workspace's system session; a finished cleaning is marked done in the
/// same transaction, so its event is written once.
async fn log_event(pool: &SqlitePool, finished: bool) -> Result<(), DaemonError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT records_changed, logs_changed, logs_removed, blobs_removed FROM old_text_scrub \
         WHERE id = 1",
    )
    .fetch_one(&mut *tx)
    .await?;
    let count = |idx: usize| -> Result<u32, DaemonError> {
        Ok(u32::try_from(row.try_get::<i64, _>(idx)?).unwrap_or(u32::MAX))
    };
    let event = SessionEvent::OldTextsCleaned {
        records_changed: count(0)?,
        logs_changed: count(1)?,
        logs_removed: count(2)?,
        blobs_removed: count(3)?,
        finished,
    };
    let session = SessionId::new(SYSTEM_CLEANUP_SESSION_ID);
    WorkspaceEventStore::insert(&mut tx, NewEvent::session(session, None, event))
        .await
        .map_err(DaemonError::Contract)?;
    if finished {
        sqlx::query("UPDATE old_text_scrub SET state = 'done' WHERE id = 1")
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The bytes with each key-shaped value replaced by the mark; `None` when they hold none.
fn masked_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut stream = MaskedStream::default();
    let mut out = stream.push(bytes);
    out.extend(stream.finish());
    stream.take_removed().then_some(out)
}

/// The blob's file and whether it holds a key-shaped value; `None` when it is not there.
async fn blob(store: &FsAssetStore, hash: &str) -> Result<Option<(PathBuf, bool)>, DaemonError> {
    let Ok(path) = store.blob_path(&Blake3Hash::new(hash)) else {
        return Ok(None);
    };
    let key = masked_bytes(&tokio::fs::read(&path).await?).is_some();
    Ok(Some((path, key)))
}

/// Deletes a blob's file and its `assets` row, and counts it.
async fn remove_blob(
    pool: &SqlitePool,
    path: &Path,
    hash: &str,
    count: &'static str,
) -> Result<(), DaemonError> {
    allow_removal(path);
    tokio::fs::remove_file(path).await?;
    sqlx::query("DELETE FROM assets WHERE hash = ?1")
        .bind(hash)
        .execute(pool)
        .await?;
    bump(pool, count).await
}

/// A stored blob is read-only, which Windows keeps from being deleted.
#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn allow_removal(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(windows))]
fn allow_removal(_path: &Path) {}

async fn hashes(pool: &SqlitePool, sql: &'static str) -> Result<BTreeSet<String>, DaemonError> {
    let found: Vec<Option<String>> = sqlx::query_scalar(sql).fetch_all(pool).await?;
    Ok(found.into_iter().flatten().collect())
}

async fn clean_files(pool: &SqlitePool, paths: &WorkspacePaths) -> Result<(), DaemonError> {
    let store = FsAssetStore::new(&paths.assets);
    let keep = hashes(pool, KEEP_SQL).await?;
    // A missing answer or reasoning blob was deleted by a cleaning stopped half way: changed too.
    let mut changed_logs = BTreeSet::new();
    let mut rows = sqlx::query_as::<_, (String, String, Option<String>, Option<String>)>(
        "SELECT log_blob_hash, COALESCE(final_text, '') || char(10) || COALESCE(reasoning_text, \
         ''), output_blob_hash, reasoning_blob_hash FROM invocations WHERE log_blob_hash IS NOT NULL",
    )
    .fetch(pool);
    while let Some((log, texts, answer_blob, reasoning_blob)) = rows.try_next().await? {
        let mut changed = matches!(mask_secrets(&texts), Cow::Owned(_));
        for hash in [&answer_blob, &reasoning_blob].into_iter().flatten() {
            changed |= blob(&store, hash).await?.is_none_or(|(_, key)| key);
        }
        if changed {
            changed_logs.insert(log);
        }
    }
    drop(rows);
    for hash in hashes(pool, BLOB_SQL).await?.difference(&keep) {
        if let Some((path, true)) = blob(&store, hash).await? {
            remove_blob(pool, &path, hash, "blobs_removed").await?;
        }
    }
    for hash in hashes(pool, LOG_SQL).await?.difference(&keep) {
        if let Some((path, key)) = blob(&store, hash).await?
            && (key || changed_logs.contains(hash))
        {
            remove_blob(pool, &path, hash, "logs_removed").await?;
        }
    }
    mask_run_files(pool, paths).await
}

async fn is_dir(path: &Path) -> std::io::Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => Ok(meta.is_dir()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Masks in place the text files that runs and rounds leave: each run's `logs`, the files handed
/// to its nodes (`scratch/<node>/.flow-inputs`) and each session's round files. Links are never
/// followed. A file that holds a key and is read-only stops the cleaning.
async fn mask_run_files(pool: &SqlitePool, paths: &WorkspacePaths) -> Result<(), DaemonError> {
    let mut dirs = Vec::new();
    for run in sub_dirs(&paths.runs).await? {
        let run = RunId::new(run);
        dirs.extend(paths.run_logs_dir(&run));
        let Some(scratch) = paths.run_scratch_root(&run) else {
            continue;
        };
        for node in sub_dirs(&scratch).await? {
            let node = paths.run_scratch_dir(&run, &NodeId::new(node));
            dirs.extend(node.as_deref().map(inputs_dir));
        }
    }
    for session in sub_dirs(&paths.sessions_dir()).await? {
        let session = SessionId::new(session);
        let Some(rounds) = paths.session_rounds_dir(&session) else {
            continue;
        };
        for round in sub_dirs(&rounds).await? {
            if let Ok(round) = round.parse::<NonZeroU32>() {
                dirs.extend(paths.session_round_dir(&session, round));
            }
        }
    }
    for dir in dirs {
        for file in files_under(&dir).await? {
            mask_file(pool, &file).await?;
        }
    }
    Ok(())
}

/// The names of the folders in `dir`, links left out; none when `dir` is not a folder.
async fn sub_dirs(dir: &Path) -> Result<Vec<String>, DaemonError> {
    let mut names = Vec::new();
    if !is_dir(dir).await? {
        return Ok(names);
    }
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_dir() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(names)
}

/// The regular files under `dir` and its folders; links are never followed.
async fn files_under(dir: &Path) -> Result<Vec<PathBuf>, DaemonError> {
    let (mut files, mut stack) = (Vec::new(), Vec::new());
    if is_dir(dir).await? {
        stack.push(dir.to_path_buf());
    }
    while let Some(at) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&at).await?;
        while let Some(entry) = entries.next_entry().await? {
            let kind = entry.file_type().await?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() && !entry.file_name().to_string_lossy().ends_with(TMP_SUFFIX) {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}

/// The bytes of a file with each key-shaped value replaced by the mark, a JSON file still JSON;
/// `None` when they hold none.
fn masked_file(bytes: &[u8]) -> Option<Vec<u8>> {
    match std::str::from_utf8(bytes) {
        Ok(text) => match mask_json_text(text) {
            Cow::Owned(masked) => Some(masked.into_bytes()),
            Cow::Borrowed(_) => None,
        },
        Err(_) => masked_bytes(bytes),
    }
}

/// Masks one file: written whole to a new file beside it (a link or a file already there is
/// taken away first, never written through) and renamed over it.
async fn mask_file(pool: &SqlitePool, path: &Path) -> Result<(), DaemonError> {
    let meta = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    let Some(masked) = masked_file(&tokio::fs::read(path).await?) else {
        return Ok(());
    };
    if meta.permissions().readonly() {
        let why = "a run file that holds a key cannot be written";
        return Err(std::io::Error::new(ErrorKind::PermissionDenied, why).into());
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(());
    };
    let tmp = dir.join(format!(".{}{TMP_SUFFIX}", name.to_string_lossy()));
    match tokio::fs::remove_file(&tmp).await {
        Err(err) if err.kind() != ErrorKind::NotFound => return Err(err.into()),
        Ok(()) | Err(_) => {}
    }
    let mut out = (tokio::fs::OpenOptions::new().write(true).create_new(true))
        .open(&tmp)
        .await?;
    out.write_all(&masked).await?;
    out.sync_all().await?;
    drop(out);
    tokio::fs::set_permissions(&tmp, meta.permissions()).await?;
    tokio::fs::rename(&tmp, path).await?;
    bump(pool, "logs_changed").await
}

/// Masks the rows of [`RUN_TEXT_TABLES`] from where the last call stopped, a batch per
/// transaction with the place reached; `false` when it stopped after `budget` rows.
async fn clean_rows(
    pool: &SqlitePool,
    paths: Option<&WorkspacePaths>,
    mut budget: Option<u64>,
) -> Result<bool, DaemonError> {
    let assets = paths.map(|paths| FsAssetStore::new(&paths.assets));
    let gone = |hash: &str| {
        (assets.as_ref()).is_some_and(|store| store.blob_path(&Blake3Hash::new(hash)).is_err())
    };
    let (at, rowid): (Option<String>, i64) =
        sqlx::query_as("SELECT cursor_table, cursor_rowid FROM old_text_scrub WHERE id = 1")
            .fetch_one(pool)
            .await?;
    let found = at.and_then(|at| {
        RUN_TEXT_TABLES
            .split_whitespace()
            .position(|table| table == at)
    });
    let (start, mut after) = found.map_or((0, 0), |idx| (idx, rowid));
    for (idx, table) in RUN_TEXT_TABLES.split_whitespace().enumerate().skip(start) {
        if idx != start {
            after = 0;
        }
        let cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
            .bind(table)
            .fetch_all(pool)
            .await?;
        if cols.is_empty() {
            continue;
        }
        let texts = (cols.iter())
            .map(|col| {
                let col = format!("\"{}\"", col.replace('"', "\"\""));
                format!("CASE WHEN typeof({col}) = 'text' THEN {col} END")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let (offloaded, only) = if table == "artifacts" {
            (
                ", CASE WHEN offloaded = 1 THEN blake3_hash END",
                " AND artifact_type <> 'code_diff'",
            )
        } else {
            ("", "")
        };
        let select = format!(
            "SELECT rowid, {texts}{offloaded} FROM \"{table}\" WHERE rowid > ?1{only} \
             ORDER BY rowid LIMIT ?2"
        );
        loop {
            let limit = budget.map_or(BATCH, |left| left.min(BATCH));
            if limit == 0 {
                return Ok(false);
            }
            let rows = sqlx::query(AssertSqlSafe(select.clone()))
                .bind(after)
                .bind(i64::try_from(limit).unwrap_or(i64::MAX))
                .fetch_all(pool)
                .await?;
            let mut tx = pool.begin().await?;
            let mut changed = 0_i64;
            for row in &rows {
                after = row.try_get(0)?;
                let (sets, values) = row_changes(table, &cols, row, &gone)?;
                if sets.is_empty() {
                    continue;
                }
                let sql = format!("UPDATE \"{table}\" SET {} WHERE rowid = ?", sets.join(", "));
                let mut update = sqlx::query(AssertSqlSafe(sql));
                for value in values {
                    update = update.bind(value);
                }
                update.bind(after).execute(&mut *tx).await?;
                changed += 1;
            }
            sqlx::query(
                "UPDATE old_text_scrub SET cursor_table = ?1, cursor_rowid = ?2, \
                 records_changed = records_changed + ?3 WHERE id = 1",
            )
            .bind(table)
            .bind(after)
            .bind(changed)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            let done = u64::try_from(rows.len()).unwrap_or(u64::MAX);
            budget = budget.map(|left| left.saturating_sub(done));
            if done < limit {
                break;
            }
        }
    }
    Ok(true)
}

/// The `SET` terms for `row` and the values they bind; none when it stays as it is.
fn row_changes(
    table: &str,
    cols: &[String],
    row: &SqliteRow,
    gone: &impl Fn(&str) -> bool,
) -> Result<(Vec<String>, Vec<Option<String>>), DaemonError> {
    let (mut sets, mut values) = (Vec::new(), Vec::new());
    for (idx, col) in cols.iter().enumerate() {
        let Some(text) = row.try_get::<Option<String>, _>(idx + 1)? else {
            continue;
        };
        let new = match (table, col.as_str()) {
            (_, name) if name.ends_with("_blob_hash") && gone(&text) => Some(None),
            ("node_runs", "log_asset_json") if log_asset_gone(&text, gone) => Some(None),
            ("invocations", "prompt_records_json") => {
                let cleared = clear_part_refs(&text, gone);
                mask_text(cleared.as_deref().unwrap_or(&text))
                    .or(cleared)
                    .map(Some)
            }
            _ => mask_text(&text).map(Some),
        };
        if let Some(value) = new {
            sets.push(format!("\"{}\" = ?", col.replace('"', "\"\"")));
            values.push(value);
        }
    }
    if table == "artifacts"
        && let Some(hash) = row.try_get::<Option<String>, _>(cols.len() + 1)?
        && gone(&hash)
    {
        sets.push("offloaded = 0".to_owned());
    }
    Ok((sets, values))
}

/// `text` masked; `None` when it holds no key-shaped value. A JSON text stays JSON
/// ([`mask_json_text`]).
fn mask_text(text: &str) -> Option<String> {
    match mask_json_text(text) {
        Cow::Owned(masked) => Some(masked),
        Cow::Borrowed(_) => None,
    }
}

/// The prompt records with each part's reference to a blob that is gone taken out.
fn clear_part_refs(text: &str, gone: &impl Fn(&str) -> bool) -> Option<String> {
    let mut parts: Value = serde_json::from_str(text).ok()?;
    let mut cleared = false;
    for part in (parts.as_array_mut()?.iter_mut()).filter_map(Value::as_object_mut) {
        if part
            .get("blob_hash")
            .and_then(Value::as_str)
            .is_some_and(gone)
        {
            part.remove("blob_hash");
            cleared = true;
        }
    }
    cleared.then(|| parts.to_string())
}

fn log_asset_gone(text: &str, gone: &impl Fn(&str) -> bool) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|asset| asset.get("hash")?.as_str().map(gone))
        .unwrap_or(false)
}
