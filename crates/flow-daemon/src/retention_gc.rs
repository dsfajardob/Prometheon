#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
//! The candidates are chosen without a lock; inside one write transaction the references are
//! read again and each candidate's age checked again right before its delete, and its catalog
//! row goes in that transaction.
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

/// The hashes the `assets` catalog names, lower-cased.
async fn catalog_hashes(conn: &mut SqliteConnection) -> Result<BTreeSet<String>, DaemonError> {
    let rows: Vec<String> = sqlx::query_scalar("SELECT hash FROM assets")
        .fetch_all(&mut *conn)
        .await?;
    Ok(rows.into_iter().map(|h| h.to_ascii_lowercase()).collect())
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
/// `now`, both checked again inside one write transaction right before its delete; its
/// `assets` row goes in that transaction.
///
/// # Errors
/// The store could not be written or a blob's place is not a plain file of the store.
pub async fn remove_unreferenced(
    store: &WorkspaceStore,
    candidates: &[Blake3Hash],
    now: i64,
) -> Result<BlobSweepReport, DaemonError> {
    let mut report = BlobSweepReport::default();
    if candidates.is_empty() {
        return Ok(report);
    }
    let cas = store.asset_store().inner();
    let mut tx = store.db().pool().begin_with("BEGIN IMMEDIATE").await?;
    let refs = names(&mut tx).await?;
    for hash in candidates {
        let Some((size, written)) = blob_facts(cas, hash).await else {
            continue;
        };
        if eligible([(hash.clone(), written)], &refs, now).is_empty() {
            continue;
        }
        sqlx::query("DELETE FROM assets WHERE hash = ?1")
            .bind(hash.as_str())
            .execute(&mut *tx)
            .await?;
        if cas.delete_blob(hash).await? {
            report.add(BlobSweepReport {
                blobs_removed: 1,
                bytes_removed: size,
            });
        }
    }
    tx.commit().await?;
    Ok(report)
}

/// Sweeps every known workspace at `now`: a workspace that cannot be read or written is logged
/// and skipped. Only a workspace with something to remove is opened for writing.
pub async fn sweep_known_workspaces(state: &AppState, now: i64) -> BlobSweepReport {
    let mut total = BlobSweepReport::default();
    for entry in state.db.list_workspaces().await.unwrap_or_default() {
        let Ok(WorkspaceLookup::Open(read)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let swept = match Box::pin(plan_sweep(&read, now)).await {
            Ok(candidates) if candidates.is_empty() => continue,
            Ok(candidates) => match state.workspaces.open(&entry.root_path).await {
                Ok(store) => Box::pin(remove_unreferenced(&store, &candidates, now)).await,
                Err(err) => Err(err),
            },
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
