use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use flow_contracts::{ContractError, ContractResult, NodeId, RunId};
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

/// Crash-safe SQLite lease record tracking an active Git worktree checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeLease {
    pub id: String,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub repo_root: PathBuf,
    pub worktree_path: PathBuf,
    pub pid: i64,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

/// Pure helper computing a deterministic lease identifier for a `(run_id, node_id)` pair.
#[must_use]
pub fn lease_id_for(run_id: &RunId, node_id: &NodeId) -> String {
    format!("{}:{}", run_id.as_str(), node_id.as_str())
}

/// Returns the current wall-clock time as Unix epoch milliseconds.
#[must_use]
pub fn now_unix_ms() -> i64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn map_db_err(err: sqlx::Error) -> ContractError {
    ContractError::Database(err.to_string())
}

fn path_to_utf8<'a>(path: &'a Path, field: &str) -> ContractResult<&'a str> {
    path.to_str().ok_or_else(|| {
        ContractError::InvalidInput(format!(
            "{field} contains non-UTF-8 characters: {}",
            path.display()
        ))
    })
}

fn row_to_lease(row: &SqliteRow) -> ContractResult<WorktreeLease> {
    let id: String = row.try_get("id").map_err(map_db_err)?;
    let run_id: String = row.try_get("run_id").map_err(map_db_err)?;
    let node_id: String = row.try_get("node_id").map_err(map_db_err)?;
    let repo_root: String = row.try_get("repo_root").map_err(map_db_err)?;
    let worktree_path: String = row.try_get("worktree_path").map_err(map_db_err)?;
    let pid: i64 = row.try_get("pid").map_err(map_db_err)?;
    let created_at_ms: i64 = row.try_get("created_at_ms").map_err(map_db_err)?;
    let expires_at_ms: i64 = row.try_get("expires_at_ms").map_err(map_db_err)?;

    Ok(WorktreeLease {
        id,
        run_id: RunId::new(run_id),
        node_id: NodeId::new(node_id),
        repo_root: PathBuf::from(repo_root),
        worktree_path: PathBuf::from(worktree_path),
        pid,
        created_at_ms,
        expires_at_ms,
    })
}

/// Idempotently creates the `worktree_leases` table and supporting indexes in SQLite.
pub async fn init_worktree_leases_schema(pool: &SqlitePool) -> ContractResult<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS worktree_leases (
            id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL,
            node_id TEXT NOT NULL,
            repo_root TEXT NOT NULL,
            worktree_path TEXT NOT NULL,
            pid INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await
    .map_err(map_db_err)?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_worktree_leases_run_node
            ON worktree_leases (run_id, node_id)",
    )
    .execute(pool)
    .await
    .map_err(map_db_err)?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_worktree_leases_expires_at
            ON worktree_leases (expires_at_ms)",
    )
    .execute(pool)
    .await
    .map_err(map_db_err)?;

    Ok(())
}

/// Inserts or updates a worktree lease row atomically.
pub async fn upsert_lease(pool: &SqlitePool, lease: &WorktreeLease) -> ContractResult<()> {
    let repo_root = path_to_utf8(&lease.repo_root, "repo_root")?;
    let worktree_path = path_to_utf8(&lease.worktree_path, "worktree_path")?;

    let mut tx = pool.begin().await.map_err(map_db_err)?;

    sqlx::query(
        "DELETE FROM worktree_leases
         WHERE run_id = ?1 AND node_id = ?2 AND id != ?3",
    )
    .bind(lease.run_id.as_str())
    .bind(lease.node_id.as_str())
    .bind(&lease.id)
    .execute(&mut *tx)
    .await
    .map_err(map_db_err)?;

    sqlx::query(
        "INSERT INTO worktree_leases (
            id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(id) DO UPDATE SET
            run_id = excluded.run_id,
            node_id = excluded.node_id,
            repo_root = excluded.repo_root,
            worktree_path = excluded.worktree_path,
            pid = excluded.pid,
            created_at_ms = excluded.created_at_ms,
            expires_at_ms = excluded.expires_at_ms",
    )
    .bind(&lease.id)
    .bind(lease.run_id.as_str())
    .bind(lease.node_id.as_str())
    .bind(repo_root)
    .bind(worktree_path)
    .bind(lease.pid)
    .bind(lease.created_at_ms)
    .bind(lease.expires_at_ms)
    .execute(&mut *tx)
    .await
    .map_err(map_db_err)?;

    tx.commit().await.map_err(map_db_err)?;
    Ok(())
}

/// Fetches the active lease for a `(run_id, node_id)` pair, if present.
pub async fn get_lease(
    pool: &SqlitePool,
    run_id: &RunId,
    node_id: &NodeId,
) -> ContractResult<Option<WorktreeLease>> {
    let row = sqlx::query(
        "SELECT id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms
         FROM worktree_leases
         WHERE run_id = ?1 AND node_id = ?2
         ORDER BY created_at_ms DESC, id DESC
         LIMIT 1",
    )
    .bind(run_id.as_str())
    .bind(node_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(map_db_err)?;

    match row {
        Some(ref r) => Ok(Some(row_to_lease(r)?)),
        None => Ok(None),
    }
}

/// Deletes any lease rows associated with a `(run_id, node_id)` pair.
pub async fn delete_lease(
    pool: &SqlitePool,
    run_id: &RunId,
    node_id: &NodeId,
) -> ContractResult<()> {
    sqlx::query("DELETE FROM worktree_leases WHERE run_id = ?1 AND node_id = ?2")
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .execute(pool)
        .await
        .map_err(map_db_err)?;
    Ok(())
}

/// Deletes a lease row by its primary key `id`.
pub async fn delete_lease_by_id(pool: &SqlitePool, id: &str) -> ContractResult<()> {
    sqlx::query("DELETE FROM worktree_leases WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await
        .map_err(map_db_err)?;
    Ok(())
}

/// Lists all leases belonging to a given `run_id`.
pub async fn list_leases_for_run(
    pool: &SqlitePool,
    run_id: &RunId,
) -> ContractResult<Vec<WorktreeLease>> {
    let rows = sqlx::query(
        "SELECT id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms
         FROM worktree_leases
         WHERE run_id = ?1
         ORDER BY created_at_ms ASC, id ASC",
    )
    .bind(run_id.as_str())
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    rows.iter().map(row_to_lease).collect()
}

/// Lists all leases whose `expires_at_ms` is at or before `now_ms`.
pub async fn list_expired_leases(
    pool: &SqlitePool,
    now_ms: i64,
) -> ContractResult<Vec<WorktreeLease>> {
    let rows = sqlx::query(
        "SELECT id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms
         FROM worktree_leases
         WHERE expires_at_ms <= ?1
         ORDER BY expires_at_ms ASC, id ASC",
    )
    .bind(now_ms)
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    rows.iter().map(row_to_lease).collect()
}

/// Lists all tracked worktree leases across all runs.
pub async fn list_all_leases(pool: &SqlitePool) -> ContractResult<Vec<WorktreeLease>> {
    let rows = sqlx::query(
        "SELECT id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms
         FROM worktree_leases
         ORDER BY created_at_ms ASC, id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    rows.iter().map(row_to_lease).collect()
}
