//! The Prompt Lab's own SQLite file, `<workspace>/.prometheon/plugins/<plugin id>/lab.db`:
//! experiments (with their cases and variants), cells, the user's marks and the judges' verdicts,
//! each as JSON under its key. Created on the first write; a read opens it read-only, takes no
//! lock and creates nothing. Nothing goes in the data directory or the workspace store.

use std::path::{Path, PathBuf};

use flow_contracts::{
    JudgeVerdict, LabCaseId, LabCell, LabExperiment, LabExperimentId, LabMark, LabRunRef,
    LabVariantId, PluginId, WorkspacePaths,
};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{AssertSqlSafe, ConnectOptions, SqliteConnection, sqlite::SqliteConnectOptions};

use crate::error::DaemonError;

const FILE: &str = "lab.db";
/// `PRAGMA user_version` of the file; a newer file is never written. Tables only ever gain.
const SCHEMA_VERSION: i64 = 1;
const TABLES: [&str; 4] = ["experiments", "cells", "marks", "verdicts"];

pub struct LabStore {
    path: PathBuf,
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
        let dir = WorkspacePaths::of(root).plugin_data_dir(plugin_id.as_str())?;
        Some(Self {
            path: dir.join(FILE),
        })
    }

    async fn write(&self) -> Result<SqliteConnection, DaemonError> {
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
        let json = serde_json::to_string(value)?;
        let mut conn = self.write().await?;
        let sql =
            format!("INSERT OR REPLACE INTO {table} (experiment_id, k, json) VALUES (?1, ?2, ?3)");
        sqlx::query(AssertSqlSafe(sql))
            .bind(experiment.as_str())
            .bind(key)
            .bind(json)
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

    /// Drops the cells, marks and verdicts of one case, made from its older text.
    pub async fn forget_case(
        &self,
        id: &LabExperimentId,
        case: &LabCaseId,
    ) -> Result<(), DaemonError> {
        let cell = "$.cell.case_id";
        self.forget(id, [cell, cell, "$.case_id", "$.case_id"], case.as_str())
            .await
    }

    /// Drops the cells, marks and verdicts of one variant, made from its older text.
    pub async fn forget_variant(
        &self,
        id: &LabExperimentId,
        variant: &LabVariantId,
    ) -> Result<(), DaemonError> {
        let cell = "$.cell.arm.variant_id";
        let compared = ["$.compared[0].variant_id", "$.compared[1].variant_id"];
        let paths = [cell, cell, compared[0], compared[1]];
        self.forget(id, paths, variant.as_str()).await
    }

    /// Deletes the cells, marks and verdicts (twice, one per compared arm) whose JSON holds
    /// `value` at the given path; nothing is created when the file is not there.
    async fn forget(
        &self,
        id: &LabExperimentId,
        paths: [&str; 4],
        value: &str,
    ) -> Result<(), DaemonError> {
        if !tokio::fs::try_exists(&self.path).await? {
            return Ok(());
        }
        let mut conn = self.write().await?;
        for (table, path) in ["cells", "marks", "verdicts", "verdicts"]
            .into_iter()
            .zip(paths)
        {
            let sql = format!(
                "DELETE FROM {table} WHERE experiment_id = ?1 AND json_extract(json, '{path}') = ?2"
            );
            sqlx::query(AssertSqlSafe(sql))
                .bind(id.as_str())
                .bind(value)
                .execute(&mut conn)
                .await?;
        }
        Ok(())
    }
}
