//! The Prompt Lab's own SQLite file, `<workspace>/.prometheon/plugins/<plugin id>/lab.db`:
//! experiments (with their cases and variants), cells, the user's marks, the judges' verdicts, and
//! the coach's reviews and proposals ([`super::proposals`]), each as JSON under its key. Created
//! on the first write; a read opens it read-only, takes no lock and creates nothing. Nothing is
//! written when a folder on its way, or the file itself, is a symlink. Nothing goes in the data
//! directory or the workspace store.

use std::path::{Path, PathBuf};

use flow_contracts::{
    JudgeVerdict, LabCaseId, LabCell, LabExperiment, LabExperimentId, LabMark, LabRunRef,
    LabVariantId, PluginId, WorkspacePaths,
};
use flow_engine::mask_json_text;
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{
    AssertSqlSafe, ConnectOptions, Connection, SqliteConnection, sqlite::SqliteConnectOptions,
};

use crate::error::DaemonError;

const FILE: &str = "lab.db";
/// `PRAGMA user_version` of the file; a newer file is never written. Tables only ever gain: a
/// table added later is created by the next write and leaves the version as it is, so an older
/// daemon still writes the file.
const SCHEMA_VERSION: i64 = 1;
const TABLES: [&str; 6] = [
    "experiments",
    "cells",
    "marks",
    "verdicts",
    "reviews",
    "proposals",
];

pub struct LabStore {
    path: PathBuf,
    /// The workspace's `.prometheon` folder, where the no-symlink check starts.
    prometheon: PathBuf,
}

fn cell_key(cell: &LabRunRef) -> Result<String, DaemonError> {
    Ok(format!(
        "{}\0{}",
        cell.case_id,
        serde_json::to_string(&cell.arm)?
    ))
}

impl LabStore {
    /// The file of `plugin_id` in the workspace at `root`; `None` for an unsafe plugin id.
    #[must_use]
    pub fn of(root: &Path, plugin_id: &PluginId) -> Option<Self> {
        let paths = WorkspacePaths::of(root);
        let dir = paths.plugin_data_dir(plugin_id.as_str())?;
        Some(Self {
            path: dir.join(FILE),
            prometheon: paths.root,
        })
    }

    /// Whether `.prometheon`, a folder below it on the way to the file, or the file itself is a
    /// symlink (the check the plugin data paths get elsewhere); what is not there yet is not one.
    pub async fn through_symlink(&self) -> bool {
        let Ok(below) = self.path.strip_prefix(&self.prometheon) else {
            return true;
        };
        let mut at = self.prometheon.clone();
        let mut steps = vec![at.clone()];
        for part in below.components() {
            at.push(part);
            steps.push(at.clone());
        }
        for step in steps {
            match tokio::fs::symlink_metadata(&step).await {
                Ok(meta) if meta.file_type().is_symlink() => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    }

    pub(super) async fn write(&self) -> Result<SqliteConnection, DaemonError> {
        if self.through_symlink().await {
            let msg = format!("{} is reached through a symlink", self.path.display());
            return Err(DaemonError::Unprocessable(msg));
        }
        if let Some(dir) = self.path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let opts = SqliteConnectOptions::new().filename(&self.path);
        let mut conn = opts.create_if_missing(true).connect().await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut conn)
            .await?;
        if version > SCHEMA_VERSION {
            let msg = format!("{} was written by a newer Prometheon", self.path.display());
            return Err(DaemonError::NewerStore(msg));
        }
        for table in TABLES {
            let sql = format!(
                "CREATE TABLE IF NOT EXISTS {table} (experiment_id TEXT NOT NULL, \
                 k TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY (experiment_id, k))"
            );
            sqlx::query(AssertSqlSafe(sql)).execute(&mut conn).await?;
        }
        let sql = format!("PRAGMA user_version = {SCHEMA_VERSION}");
        sqlx::query(AssertSqlSafe(sql)).execute(&mut conn).await?;
        Ok(conn)
    }

    async fn put(
        &self,
        table: &str,
        (experiment, key): (&LabExperimentId, &str),
        value: &impl Serialize,
    ) -> Result<(), DaemonError> {
        let raw_json = serde_json::to_string(value)?;
        let json = mask_json_text(&raw_json);
        let mut conn = self.write().await?;
        let sql =
            format!("INSERT OR REPLACE INTO {table} (experiment_id, k, json) VALUES (?1, ?2, ?3)");
        sqlx::query(AssertSqlSafe(sql))
            .bind(experiment.as_str())
            .bind(key)
            .bind(json.as_ref())
            .execute(&mut conn)
            .await?;
        Ok(())
    }

    /// The records of one experiment in `table`, in key order; empty when the file is not there.
    async fn list<T: DeserializeOwned>(
        &self,
        table: &str,
        experiment: &LabExperimentId,
    ) -> Result<Vec<T>, DaemonError> {
        if !tokio::fs::try_exists(&self.path).await? {
            return Ok(Vec::new());
        }
        let opts = SqliteConnectOptions::new().filename(&self.path);
        let mut conn = opts.read_only(true).connect().await?;
        let sql = format!("SELECT json FROM {table} WHERE experiment_id = ?1 ORDER BY k");
        let rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(sql))
            .bind(experiment.as_str())
            .fetch_all(&mut conn)
            .await?;
        rows.iter()
            .map(|r| serde_json::from_str(r).map_err(DaemonError::from))
            .collect()
    }

    /// Every `(first column, k, json)` row of `table`; empty when the file, or the table (a file
    /// from before it), is not there. Opened read-only, without a lock; creates nothing.
    pub(super) async fn list_all(
        &self,
        table: &str,
    ) -> Result<Vec<(String, String, String)>, DaemonError> {
        if !tokio::fs::try_exists(&self.path).await? {
            return Ok(Vec::new());
        }
        let opts = SqliteConnectOptions::new().filename(&self.path);
        let mut conn = opts.read_only(true).connect().await?;
        let sql = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1";
        let there: Option<i64> = sqlx::query_scalar(sql)
            .bind(table)
            .fetch_optional(&mut conn)
            .await?;
        if there.is_none() {
            return Ok(Vec::new());
        }
        let sql = format!("SELECT experiment_id, k, json FROM {table}");
        Ok(sqlx::query_as(AssertSqlSafe(sql))
            .fetch_all(&mut conn)
            .await?)
    }

    /// Every experiment of the file, by id; empty when the file is not there. Opened read-only,
    /// without a lock.
    pub async fn experiments(&self) -> Result<Vec<LabExperiment>, DaemonError> {
        if !tokio::fs::try_exists(&self.path).await? {
            return Ok(Vec::new());
        }
        let opts = SqliteConnectOptions::new().filename(&self.path);
        let mut conn = opts.read_only(true).connect().await?;
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT json FROM experiments ORDER BY experiment_id")
                .fetch_all(&mut conn)
                .await?;
        rows.iter()
            .map(|r| serde_json::from_str(r).map_err(DaemonError::from))
            .collect()
    }

    pub async fn save_experiment(&self, exp: &LabExperiment) -> Result<(), DaemonError> {
        self.put("experiments", (&exp.experiment_id, ""), exp).await
    }

    pub async fn experiment(
        &self,
        id: &LabExperimentId,
    ) -> Result<Option<LabExperiment>, DaemonError> {
        Ok(self.list("experiments", id).await?.into_iter().next())
    }

    pub async fn save_cell(&self, cell: &LabCell) -> Result<(), DaemonError> {
        let key = cell_key(&cell.cell)?;
        self.put("cells", (&cell.cell.experiment_id, &key), cell)
            .await
    }

    /// Keeps a cell that runs again, and in the same write removes the user's mark on it and every
    /// verdict that compared it: they were given for the output it replaces.
    pub async fn save_rerun_cell(&self, cell: &LabCell) -> Result<(), DaemonError> {
        let (key, raw_json) = (cell_key(&cell.cell)?, serde_json::to_string(cell)?);
        let json = mask_json_text(&raw_json);
        let experiment = cell.cell.experiment_id.as_str();
        let mut conn = self.write().await?;
        let mut tx = conn.begin().await?;
        sqlx::query("DELETE FROM marks WHERE experiment_id = ?1 AND k = ?2")
            .bind(experiment)
            .bind(&key)
            .execute(&mut *tx)
            .await?;
        let verdicts: Vec<(String, String)> =
            sqlx::query_as("SELECT k, json FROM verdicts WHERE experiment_id = ?1")
                .bind(experiment)
                .fetch_all(&mut *tx)
                .await?;
        for (k, v) in verdicts {
            let v: JudgeVerdict = serde_json::from_str(&v)?;
            if v.case_id == cell.cell.case_id && v.compared.contains(&cell.cell.arm) {
                sqlx::query("DELETE FROM verdicts WHERE experiment_id = ?1 AND k = ?2")
                    .bind(experiment)
                    .bind(k)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sqlx::query("INSERT OR REPLACE INTO cells (experiment_id, k, json) VALUES (?1, ?2, ?3)")
            .bind(experiment)
            .bind(key)
            .bind(json.as_ref())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn cells(&self, id: &LabExperimentId) -> Result<Vec<LabCell>, DaemonError> {
        self.list("cells", id).await
    }

    pub async fn save_mark(&self, mark: &LabMark) -> Result<(), DaemonError> {
        let key = cell_key(&mark.cell)?;
        self.put("marks", (&mark.cell.experiment_id, &key), mark)
            .await
    }

    pub async fn marks(&self, id: &LabExperimentId) -> Result<Vec<LabMark>, DaemonError> {
        self.list("marks", id).await
    }

    /// Kept beside the user's marks, never in their place.
    pub async fn save_verdict(&self, v: &JudgeVerdict) -> Result<(), DaemonError> {
        let key = format!("{}\0{}", v.case_id, serde_json::to_string(&v.compared)?);
        self.put("verdicts", (&v.experiment_id, &key), v).await
    }

    pub async fn verdicts(&self, id: &LabExperimentId) -> Result<Vec<JudgeVerdict>, DaemonError> {
        self.list("verdicts", id).await
    }

    /// Saves a changed experiment and drops what the change made stale, in one transaction:
    /// either both land or neither does.
    pub async fn save_edit(&self, exp: &LabExperiment, stale: &Stale) -> Result<(), DaemonError> {
        const CASE: &str = "$.cell.case_id";
        const ARM: &str = "$.cell.arm.variant_id";
        let id = &exp.experiment_id;
        let (deletes, value): (&[(&str, &str)], &str) = match stale {
            Stale::Nothing => (&[], ""),
            Stale::Case(case) => (
                &[("cells", CASE), ("marks", CASE), ("verdicts", "$.case_id")],
                case.as_str(),
            ),
            Stale::Variant(variant) => (
                &[
                    ("cells", ARM),
                    ("marks", ARM),
                    ("verdicts", "$.compared[0].variant_id"),
                    ("verdicts", "$.compared[1].variant_id"),
                ],
                variant.as_str(),
            ),
            Stale::Verdicts => (&[("verdicts", "$.experiment_id")], id.as_str()),
        };
        let raw_json = serde_json::to_string(exp)?;
        let json = mask_json_text(&raw_json);
        let mut conn = self.write().await?;
        let mut tx = conn.begin().await?;
        for (table, path) in deletes {
            let sql = format!(
                "DELETE FROM {table} WHERE experiment_id = ?1 AND json_extract(json, '{path}') = ?2"
            );
            sqlx::query(AssertSqlSafe(sql))
                .bind(id.as_str())
                .bind(value)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(
            "INSERT OR REPLACE INTO experiments (experiment_id, k, json) VALUES (?1, '', ?2)",
        )
        .bind(id.as_str())
        .bind(json.as_ref())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

/// What an edit made stale, dropped with it: the cells, marks and verdicts of a changed or
/// deleted case or variant, or every verdict when the rubric's criteria changed.
pub enum Stale {
    Nothing,
    Case(LabCaseId),
    Variant(LabVariantId),
    Verdicts,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_failed_save_keeps_what_it_would_have_dropped() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = LabStore::of(tmp.path(), &PluginId::new("prompt-lab")).unwrap();
        let exp: LabExperiment = serde_json::from_value(json!({"experiment_id": "lab_1",
            "name": "N", "target": {"kind": "agent_main_prompt", "agent_id": "a"},
            "variants": [], "cases": [], "scoring": {"kind": "checks_only"},
            "limits": {"max_runs": 1}, "created_at_utc_ms": 1}))
        .unwrap();
        let cell: LabCell = serde_json::from_value(json!({"cell": {"experiment_id": "lab_1",
            "case_id": "c0", "arm": {"kind": "baseline"}}, "status": {"kind": "succeeded"}}))
        .unwrap();
        store.save_experiment(&exp).await.unwrap();
        store.save_cell(&cell).await.unwrap();
        let mut conn = store.write().await.unwrap();
        sqlx::query("CREATE TRIGGER refuse BEFORE INSERT ON experiments BEGIN SELECT RAISE(ABORT, 'no'); END")
            .execute(&mut conn)
            .await
            .unwrap();
        drop(conn);
        let case = Stale::Case(LabCaseId::new("c0"));
        assert!(store.save_edit(&exp, &case).await.is_err());
        assert_eq!(store.cells(&exp.experiment_id).await.unwrap(), [cell]);
    }
}
