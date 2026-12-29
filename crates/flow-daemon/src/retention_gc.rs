//! The blob sweep (EPC-018 RETENTION-05). A workspace's asset store keeps a blob while any
//! record of its store names it, and for [`BLOB_GC_GRACE_MS`] after the blob was written or
//! stored again (a dedupe hit touches it), so a write that has not recorded its reference yet
//! keeps its blob; a day when only the `assets` catalog names it (an upload whose text is saved
//! later). Run by the daemon at start and daily on the triggers tick, and by
//! `POST /api/storage/gc`; never by a GET.
//!
//! A reference is any hash in any text of the store's tables, the `assets` catalog aside
//! ([`text_hashes`]): the hash columns, the hashes inside JSON records, an agent's
//! `avatar_cas_hash` and the `cas:<hash>` picture lines of specs, comments, answers and briefs.
//! Sweeping runs in three phases:
//! 1. Read-only candidate filtering and disk `symlink_metadata` checks outside any write lock.
//! 2. Brief `BEGIN IMMEDIATE` targeted reference re-check + `DELETE FROM assets` + `tx.commit()`.
//! 3. Post-commit disk unlink (after confirming no concurrent reuse/re-insert) plus stale
//!    `assets/tmp/stage-*.tmp` cleanup.
//!
//! [`BLOB_GC_GRACE_MS`]: flow_engine::retention_rules::BLOB_GC_GRACE_MS

use std::{collections::BTreeSet, time::UNIX_EPOCH};

use flow_contracts::{AssetStore as _, Blake3Hash, BlobSweepReport};
use flow_engine::retention_rules::{BlobFacts, select_gc_eligible_blobs};
use flow_git_cas::FsAssetStore;
use futures_util::TryStreamExt as _;
use sqlx::{Row as _, SqliteConnection};

use crate::{
    error::DaemonError,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

/// Grace period (1 hour) before sweeping crashed `assets/tmp/stage-*.tmp` staging files.
const STALE_STAGING_GRACE_MS: i64 = 60 * 60 * 1_000;
/// Threshold below which Phase 2 pushes candidate hashes down via SQLite `instr()` so SQLite skips
/// transferring non-matching rows into Rust during `BEGIN IMMEDIATE`.
const SQL_PUSHDOWN_CANDIDATE_CAP: usize = 8;

/// Adds to `out` every hash `text` names: each run of exactly 64 hex digits, lower-cased. This
/// finds a whole hash column, a hash inside JSON and a `cas:<64 hex>` picture line alike; a text
/// that only happens to hold such a run keeps a blob, never loses one. Pure.
pub fn text_hashes(text: &str, out: &mut BTreeSet<String>) {
    let mut start = 0_usize;
    for (i, byte) in text.bytes().chain(*b" ").enumerate() {
        if byte.is_ascii_hexdigit() {
            continue;
        }
        if i.saturating_sub(start) == 64
            && let Some(run) = text.get(start..i)
        {
            out.insert(run.to_ascii_lowercase());
        }
        start = i.saturating_add(1);
    }
}

/// Same scan as [`text_hashes`], inserting only hashes present in `wanted` (avoids heap churn
/// during Phase 2 targeted re-verification).
fn text_hashes_matching(text: &str, wanted: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    let mut start = 0_usize;
    for (i, byte) in text.bytes().chain(*b" ").enumerate() {
        if byte.is_ascii_hexdigit() {
            continue;
        }
        if i.saturating_sub(start) == 64
            && let Some(run) = text.get(start..i)
        {
            let lower = run.to_ascii_lowercase();
            if wanted.contains(&lower) {
                out.insert(lower);
            }
        }
        start = i.saturating_add(1);
    }
}

/// `name` as an SQL identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Every hash the records of `conn`'s store name, its `assets` catalog aside.
async fn db_references(conn: &mut SqliteConnection) -> Result<BTreeSet<String>, DaemonError> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' \
         AND name NOT LIKE 'sqlite_%' AND name <> 'assets'",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut found = BTreeSet::new();
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
            .bind(&table)
            .fetch_all(&mut *conn)
            .await?;
        let texts: Vec<String> = (columns.iter().map(|c| quoted(c)))
            .map(|c| format!("CASE WHEN typeof({c}) = 'text' AND length({c}) >= 64 THEN {c} END"))
            .collect();
        if texts.is_empty() {
            continue;
        }
        let sql = format!("SELECT {} FROM {}", texts.join(", "), quoted(&table));
        let mut rows = sqlx::query(sqlx::AssertSqlSafe(sql)).fetch(&mut *conn);
        while let Some(row) = rows.try_next().await? {
            for i in 0..row.len() {
                if let Some(text) = row.try_get::<Option<String>, _>(i)? {
                    text_hashes(&text, &mut found);
                }
            }
        }
    }
    Ok(found)
}

/// Targeted version of [`db_references`] for Phase 2 (`BEGIN IMMEDIATE`): checks only whether any
/// hash in `wanted` appears in any non-`assets` table, pushing `instr(lower(col), ?)` into SQLite
/// when `wanted` is small so unrelated rows are never allocated in Rust.
async fn db_references_matching(
    conn: &mut SqliteConnection,
    wanted: &BTreeSet<String>,
) -> Result<BTreeSet<String>, DaemonError> {
    if wanted.is_empty() {
        return Ok(BTreeSet::new());
    }
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' \
         AND name NOT LIKE 'sqlite_%' AND name <> 'assets'",
    )
    .fetch_all(&mut *conn)
    .await?;
    let wanted_list: Vec<&str> = wanted.iter().map(String::as_str).collect();
    let use_pushdown = wanted_list.len() <= SQL_PUSHDOWN_CANDIDATE_CAP;
    let mut found = BTreeSet::new();
    for table in tables {
        if found.len() == wanted.len() {
            break;
        }
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
            .bind(&table)
            .fetch_all(&mut *conn)
            .await?;
        let quoted_cols: Vec<String> = columns.iter().map(|c| quoted(c)).collect();
        if quoted_cols.is_empty() {
            continue;
        }
        let texts: Vec<String> = quoted_cols
            .iter()
            .map(|c| format!("CASE WHEN typeof({c}) = 'text' AND length({c}) >= 64 THEN {c} END"))
            .collect();
        let sql = if use_pushdown {
            let mut predicates = Vec::new();
            for col in &quoted_cols {
                for idx in 1..=wanted_list.len() {
                    predicates.push(format!(
                        "(typeof({col}) = 'text' AND length({col}) >= 64 AND instr(lower({col}), ?{idx}) > 0)"
                    ));
                }
            }
            format!(
                "SELECT {} FROM {} WHERE {}",
                texts.join(", "),
                quoted(&table),
                predicates.join(" OR ")
            )
        } else {
            format!("SELECT {} FROM {}", texts.join(", "), quoted(&table))
        };
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        if use_pushdown {
            for hash in &wanted_list {
                query = query.bind(*hash);
            }
        }
        let mut rows = query.fetch(&mut *conn);
        while let Some(row) = rows.try_next().await? {
            for i in 0..row.len() {
                if let Some(text) = row.try_get::<Option<String>, _>(i)? {
                    text_hashes_matching(&text, wanted, &mut found);
                }
            }
            if found.len() == wanted.len() {
                break;
            }
        }
    }
    Ok(found)
}

/// The hashes the `assets` catalog names, lower-cased.
async fn catalog_hashes(conn: &mut SqliteConnection) -> Result<BTreeSet<String>, DaemonError> {
    let rows: Vec<String> = sqlx::query_scalar("SELECT hash FROM assets")
        .fetch_all(&mut *conn)
        .await?;
    Ok(rows.into_iter().map(|h| h.to_ascii_lowercase()).collect())
}

/// Subset of `wanted` present in `assets`, lower-cased.
async fn catalog_hashes_matching(
    conn: &mut SqliteConnection,
    wanted: &BTreeSet<String>,
) -> Result<BTreeSet<String>, DaemonError> {
    let mut found = BTreeSet::new();
    for hash in wanted {
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM assets WHERE lower(hash) = ?1 LIMIT 1")
                .bind(hash)
                .fetch_optional(&mut *conn)
                .await?;
        if exists.is_some() {
            found.insert(hash.clone());
        }
    }
    Ok(found)
}

/// The records' references and the catalog's hashes of `conn`'s store.
async fn names(
    conn: &mut SqliteConnection,
) -> Result<(BTreeSet<String>, BTreeSet<String>), DaemonError> {
    Ok((db_references(conn).await?, catalog_hashes(conn).await?))
}

/// The blobs of `blobs` (hash, last write) past the grace at `now` that `refs` does not name
/// (`refs.1`: the catalog's hashes, which have the longer grace).
fn eligible(
    blobs: impl IntoIterator<Item = (Blake3Hash, i64)>,
    refs: &(BTreeSet<String>, BTreeSet<String>),
    now: i64,
) -> Vec<Blake3Hash> {
    let facts: Vec<BlobFacts> = (blobs.into_iter())
        .map(|(hash, written_at_utc_ms)| BlobFacts {
            db_references: u64::from(refs.0.contains(hash.as_str())),
            catalogued: refs.1.contains(hash.as_str()),
            hash,
            written_at_utc_ms,
        })
        .collect();
    select_gc_eligible_blobs(&facts, now)
}

/// The blobs of `store` that no record names and that are past the grace at `now`, chosen
/// without a lock.
///
/// # Errors
/// The asset store or the store could not be read.
pub async fn plan_sweep(store: &WorkspaceStore, now: i64) -> Result<Vec<Blake3Hash>, DaemonError> {
    let blobs = store.asset_store().inner().list_blobs().await?;
    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    let refs = names(&mut *store.db().pool().acquire().await?).await?;
    let blobs = blobs.into_iter().map(|b| (b.hash, b.modified_at_utc_ms));
    Ok(eligible(blobs, &refs, now))
}

/// The size and the time of the last write of the blob `hash`, read now.
async fn blob_facts(cas: &FsAssetStore, hash: &Blake3Hash) -> Option<(u64, i64)> {
    let meta = tokio::fs::symlink_metadata(cas.blob_path(hash).ok()?)
        .await
        .ok()?;
    let written = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), i64::try_from(written.as_millis()).ok()?))
}

/// Deletes each of `candidates` ([`plan_sweep`]) that is still unnamed and past the grace at
/// `now`, using a three-phase commit-before-unlink protocol:
/// 1. Read-only pre-filter and disk `symlink_metadata` outside any write lock.
/// 2. Short `BEGIN IMMEDIATE` targeted reference re-check + `DELETE FROM assets` + `tx.commit()`.
/// 3. Post-commit disk unlink (re-verifying grace and catalog absence against concurrent reuse)
///    plus sweeping stale `assets/tmp/stage-*.tmp` files.
///
/// # Errors
/// The store could not be written or a blob's place is not a plain file of the store.
pub async fn remove_unreferenced(
    store: &WorkspaceStore,
    candidates: &[Blake3Hash],
    now: i64,
) -> Result<BlobSweepReport, DaemonError> {
    let mut report = BlobSweepReport::default();
    let cas = store.asset_store().inner();
    if candidates.is_empty() {
        if let Err(err) = cas.sweep_stale_staging(now, STALE_STAGING_GRACE_MS).await {
            tracing::warn!(error = %err, "stale CAS staging sweep failed");
        }
        return Ok(report);
    }

    // Phase 1: Read-only reference snapshot and disk metadata checks (no write lock held).
    let pre_refs = {
        let mut conn = store.db().pool().acquire().await?;
        names(&mut conn).await?
    };
    let mut phase1_candidates: Vec<(Blake3Hash, u64, i64)> = Vec::new();
    let mut seen = BTreeSet::new();
    for hash in candidates {
        if !seen.insert(hash.as_str().to_owned()) {
            continue;
        }
        let Some((size, written)) = blob_facts(cas, hash).await else {
            continue;
        };
        if !eligible([(hash.clone(), written)], &pre_refs, now).is_empty() {
            phase1_candidates.push((hash.clone(), size, written));
        }
    }

    // Phase 2: Short `BEGIN IMMEDIATE` targeted re-check + `DELETE FROM assets` + commit FIRST.
    let mut committed_deletes: Vec<(Blake3Hash, u64)> = Vec::new();
    if !phase1_candidates.is_empty() {
        let wanted: BTreeSet<String> = phase1_candidates
            .iter()
            .map(|(h, _, _)| h.as_str().to_ascii_lowercase())
            .collect();
        let mut tx = store.db().pool().begin_with("BEGIN IMMEDIATE").await?;
        let tx_refs = (
            db_references_matching(&mut tx, &wanted).await?,
            catalog_hashes_matching(&mut tx, &wanted).await?,
        );
        for (hash, size, written) in phase1_candidates {
            if eligible([(hash.clone(), written)], &tx_refs, now).is_empty() {
                continue;
            }
            sqlx::query("DELETE FROM assets WHERE lower(hash) = ?1")
                .bind(hash.as_str().to_ascii_lowercase())
                .execute(&mut *tx)
                .await?;
            committed_deletes.push((hash, size));
        }
        tx.commit().await?;
    }

    // Phase 3: Post-commit disk unlink (only after SQLite commit succeeded) + stale staging sweep.
    let empty_refs = (BTreeSet::new(), BTreeSet::new());
    for (hash, size) in committed_deletes {
        let Some((fresh_size, fresh_written)) = blob_facts(cas, &hash).await else {
            continue;
        };
        if eligible([(hash.clone(), fresh_written)], &empty_refs, now).is_empty() {
            // A concurrent `put_bytes` dedupe hit refreshed the blob's mtime after commit.
            continue;
        }
        let recatalogued: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM assets WHERE lower(hash) = ?1 LIMIT 1")
                .bind(hash.as_str().to_ascii_lowercase())
                .fetch_optional(store.db().pool())
                .await?;
        if recatalogued.is_some() {
            continue;
        }
        if cas.delete_blob(&hash).await? {
            report.add(BlobSweepReport {
                blobs_removed: 1,
                bytes_removed: fresh_size.max(size),
            });
        }
    }
    if let Err(err) = cas.sweep_stale_staging(now, STALE_STAGING_GRACE_MS).await {
        tracing::warn!(error = %err, "stale CAS staging sweep failed");
    }
    Ok(report)
}

/// Sweeps every known workspace at `now`: a workspace that cannot be read or written is logged
/// and skipped. Only a workspace with something to remove is opened for writing, and any
/// workspace opened solely for GC is released afterwards so GC never retains `.writer.lock`.
pub async fn sweep_known_workspaces(state: &AppState, now: i64) -> BlobSweepReport {
    let mut total = BlobSweepReport::default();
    for entry in state.db.list_workspaces().await.unwrap_or_default() {
        let Ok(WorkspaceLookup::Open(read)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let was_writable = read.is_writable();
        let canonical_root = read.paths().workspace_root.clone();
        let plan = Box::pin(plan_sweep(&read, now)).await;
        let has_stale_staging = read
            .asset_store()
            .inner()
            .has_stale_staging(now, STALE_STAGING_GRACE_MS)
            .await
            .unwrap_or(false);
        drop(read);
        let candidates = match plan {
            Ok(candidates) if candidates.is_empty() && !has_stale_staging => continue,
            Ok(candidates) => candidates,
            Err(err) => {
                tracing::warn!(workspace = %entry.root_path.display(), error = %err,
                    "unreferenced blobs not planned");
                continue;
            }
        };
        let swept = match state.workspaces.open(&canonical_root).await {
            Ok(store) => {
                let res = Box::pin(remove_unreferenced(&store, &candidates, now)).await;
                drop(store);
                if !was_writable {
                    state.workspaces.release_unused(&canonical_root).await;
                }
                res
            }
            Err(err) => Err(err),
        };
        match swept {
            Ok(report) => total.add(report),
            Err(err) => tracing::warn!(workspace = %entry.root_path.display(), error = %err,
                "unreferenced blobs not swept"),
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use flow_contracts::{AssetKind, NodeId, now_utc_ms};

    use super::*;
    use crate::workspace_stores::WorkspaceStores;

    #[tokio::test]
    async fn remove_unreferenced_never_unlinks_blob_when_commit_is_blocked()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tokio::fs::canonicalize(tmp.path()).await?;
        let stores = WorkspaceStores::new();
        let store = stores.open(&ws).await?;
        let node = NodeId::new("gc_test");
        let handle = store
            .asset_store()
            .put_bytes(
                b"rollback-protected-blob",
                "keep.bin",
                AssetKind::Log,
                "application/octet-stream",
                &node,
            )
            .await?;
        let two_days = Duration::from_hours(48);
        let old = SystemTime::now()
            .checked_sub(two_days)
            .unwrap_or(UNIX_EPOCH);
        std::fs::File::open(store.asset_store().blob_path(&handle.hash)?)?.set_modified(old)?;

        // Install a BEFORE DELETE trigger on `assets` that aborts Phase 2 before `tx.commit()`.
        sqlx::raw_sql(
            "CREATE TRIGGER abort_assets_delete BEFORE DELETE ON assets \
             BEGIN SELECT RAISE(ABORT, 'simulated commit failure'); END;",
        )
        .execute(store.db().pool())
        .await?;

        let err =
            remove_unreferenced(&store, std::slice::from_ref(&handle.hash), now_utc_ms()).await;
        assert!(err.is_err(), "Phase 2 trigger must abort transaction");
        assert!(
            store.asset_store().blob_path(&handle.hash).is_ok(),
            "CAS blob must NEVER be unlinked on disk before tx.commit() succeeds"
        );
        let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM assets WHERE hash = ?1")
            .bind(handle.hash.as_str())
            .fetch_one(store.db().pool())
            .await?;
        assert_eq!(row_count, 1, "assets row must remain rolled back intact");
        drop(store);
        stores.close_all().await;
        Ok(())
    }

    #[tokio::test]
    async fn remove_unreferenced_sweeps_stale_staging_and_release_unused_frees_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tokio::fs::canonicalize(tmp.path()).await?;
        let paths = flow_contracts::WorkspacePaths::of(&ws);
        let stores = WorkspaceStores::new();
        let store = stores.open(&ws).await?;
        let tmp_dir = paths.assets.join("tmp");
        tokio::fs::create_dir_all(&tmp_dir).await?;
        let stale = tmp_dir.join("stage-999-1-0.tmp");
        tokio::fs::write(&stale, b"crashed-upload").await?;
        let old = SystemTime::now()
            .checked_sub(Duration::from_hours(2))
            .unwrap_or(UNIX_EPOCH);
        std::fs::File::open(&stale)?.set_modified(old)?;

        let report = remove_unreferenced(&store, &[], now_utc_ms()).await?;
        assert_eq!(report.blobs_removed, 0);
        assert!(!stale.exists(), "stale stage-*.tmp must be swept during GC");

        drop(store);
        assert!(
            stores.release_unused(&ws).await,
            "release_unused must close idle store after GC"
        );
        // External process can acquire the directory lock immediately after release.
        let lock = crate::lock::acquire_dir_lock(&paths.root)?;
        lock.release();
        Ok(())
    }
}
