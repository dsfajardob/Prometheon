use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    AgentId, ArtifactRecord, ArtifactType, AssetHandle, AssetKind, AssetStore, BackupContentCounts,
    Blake3Hash, BreakReason, CardId, CommitAuthorMode, ComposedSystemPrompt, ContractError,
    ContractResult, DeliveryPolicy, EventStore, FlowGraph, FlowId, FlowSummary, FlowValue,
    LabReviewId, LabRunRef, NewEvent, NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus,
    OutputCheckResult, PortId, ProjectId, QuotaStatus, RunDetailsResponse, RunEvent, RunId,
    RunResultBranch, RunStatus, RunSummary, Session, SessionEvent, SessionId, TimelineSpanKind,
    TokenUsage, TrialRunSummary, TrialRunView, TurnId, WorkspacePaths, generate_prefixed_ulid,
    now_utc_ms,
};
use flow_engine::{mask_json_text, mask_secrets};
use flow_git_cas::{FsAssetStore, init_worktree_leases_schema};
use sqlx::{
    Connection, Row, SqliteConnection, SqlitePool,
    sqlite::{
        SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous,
    },
};

use crate::{
    error::DaemonError,
    event_store::WorkspaceEventStore,
    old_text_scrub::{self, ScrubStop},
    storage_compat,
};

const DB_FILENAME: &str = "state.db";
const DEFAULT_MAX_CONNECTIONS: u32 = 8;
const WORKSPACE_MAX_CONNECTIONS: u32 = 2;
const WORKSPACE_IDLE_TIMEOUT_SECS: u64 = 30;
const BUSY_TIMEOUT_SECS: u64 = 5;
const MIGRATION_0002_PROJECTS_AGENTS: &str = include_str!("../migrations/0002_projects_agents.sql");
const MIGRATION_0003_SESSIONS_TURNS: &str = include_str!("../migrations/0003_sessions_turns.sql");
const MIGRATION_0004_WORKSPACE_STORE: &str = include_str!("../migrations/0004_workspace_store.sql");
const MIGRATION_0007_CUSTOM_PROGRAMS: &str = include_str!("../migrations/0007_custom_programs.sql");
const MIGRATION_0008_SCOPED_OVERRIDES: &str =
    include_str!("../migrations/0008_scoped_overrides.sql");
const MIGRATION_0009_BUILDER: &str = include_str!("../migrations/0009_builder.sql");
const MIGRATION_EPC003_PROJECT_SETTINGS: &str =
    include_str!("../migrations/epc003_project_settings.sql");
const MIGRATION_EPC003_FOLDER_LINKS: &str = include_str!("../migrations/epc003_folder_links.sql");
const MIGRATION_EPC003_SPEC_DOCUMENTS: &str =
    include_str!("../migrations/epc003_spec_documents.sql");
const MIGRATION_EPC003_NODE_COMPOSED_PROMPT: &str =
    include_str!("../migrations/epc003_node_composed_prompt.sql");
const MIGRATION_0010_ARTIFACTS: &str = include_str!("../migrations/0010_artifacts.sql");
const MIGRATION_EPC005_TOOL_CALLS: &str = include_str!("../migrations/epc005_tool_calls.sql");
const MIGRATION_0012_INVOCATIONS: &str = include_str!("../migrations/0012_invocations.sql");
const MIGRATION_0013_CONVERSATIONS: &str = include_str!("../migrations/0013_conversations.sql");
const MIGRATION_0014_LIMIT_EVENTS: &str = include_str!("../migrations/0014_limit_events.sql");
const MIGRATION_0015_INVOCATION_OUTPUT: &str =
    include_str!("../migrations/0015_invocation_output.sql");
const MIGRATION_0016_CONVERSATION_AGENTS_TURNS: &str =
    include_str!("../migrations/0016_conversation_agents_turns.sql");
const MIGRATION_0017_INVOCATION_MOVES: &str =
    include_str!("../migrations/0017_invocation_moves.sql");
const MIGRATION_0018_AGENT_LOOP_GUARD: &str =
    include_str!("../migrations/0018_agent_loop_guard.sql");
const MIGRATION_EPC004_SESSION_LAUNCH: &str =
    include_str!("../migrations/epc004_session_launch.sql");
const MIGRATION_EPC004_SESSION_CHECKPOINTS: &str =
    include_str!("../migrations/epc004_session_checkpoints.sql");
const MIGRATION_EPC004_SESSION_GATES: &str = include_str!("../migrations/epc004_session_gates.sql");
const MIGRATION_EPC004_PAUSE_CUT_RUNS: &str =
    include_str!("../migrations/epc004_pause_cut_runs.sql");
const MIGRATION_EPC004_RECOVERY_SETTINGS: &str =
    include_str!("../migrations/epc004_recovery_settings.sql");
const MIGRATION_EPC004_TRIGGERS: &str = include_str!("../migrations/epc004_triggers.sql");
const MIGRATION_EPC004_TRIGGER_LAUNCH: &str =
    include_str!("../migrations/epc004_trigger_launch.sql");
const MIGRATION_EPC023_BUILDER_CLI: &str = include_str!("../migrations/epc023_builder_cli.sql");
const MIGRATION_EPC009_CARD_CODE_HIGH: &str =
    include_str!("../migrations/epc009_card_code_high.sql");
const MIGRATION_EPC009_GIT_DELIVERY: &str = include_str!("../migrations/epc009_git_delivery.sql");
const MIGRATION_EPC009_FIRST_VERSION: &str = include_str!("../migrations/epc009_first_version.sql");
const MIGRATION_EPC007_CARD_RUN_INTERVALS: &str =
    include_str!("../migrations/epc007_card_run_intervals.sql");
const MIGRATION_EPC018_PROCESSES: &str = include_str!("../migrations/epc018_processes.sql");
const MIGRATION_EPC012_DASHBOARD_POINTS: &str =
    include_str!("../migrations/epc012_dashboard_points.sql");
const MIGRATION_EPC008_CARD_FILE_VIEWS: &str =
    include_str!("../migrations/epc008_card_file_views.sql");
const MIGRATION_EPC008_REVIEW_COMMENTS: &str =
    include_str!("../migrations/epc008_review_comments.sql");
const MIGRATION_EPC012_EVENT_SCOPE: &str = "\
ALTER TABLE events ADD COLUMN turn_id TEXT; \
ALTER TABLE events ADD COLUMN card_id TEXT; \
ALTER TABLE events ADD COLUMN node_id TEXT; \
ALTER TABLE events ADD COLUMN invocation_id TEXT; \
ALTER TABLE events ADD COLUMN top_session_id TEXT; \
ALTER TABLE events ADD COLUMN session_path_json TEXT; \
CREATE INDEX IF NOT EXISTS idx_events_invocation_id ON events(invocation_id, seq); \
ALTER TABLE invocations ADD COLUMN final_text TEXT; \
ALTER TABLE invocations ADD COLUMN log_blob_hash TEXT";
const MIGRATION_EPC012_INVOCATIONS: &str = include_str!("../migrations/epc012_invocations.sql");
const MIGRATION_EPC018_ENV_AUDIT: &str = include_str!("../migrations/epc018_env_audit.sql");
const MIGRATION_EPC011_SESSION_CHATS: &str = include_str!("../migrations/epc011_session_chats.sql");
const MIGRATION_EPC011_QUESTIONS: &str = include_str!("../migrations/epc011_questions.sql");
const MIGRATION_EPC011_EVENTS_KIND_INDEX: &str =
    include_str!("../migrations/epc011_events_kind_index.sql");
const MIGRATION_EPC012_SUB_RUNS: &str = include_str!("../migrations/epc012_sub_runs.sql");
const MIGRATION_EPC006_REPLAY_KEYS: &str = include_str!("../migrations/epc006_replay_keys.sql");
const MIGRATION_EPC006_SESSION_ROUNDS: &str =
    include_str!("../migrations/epc006_session_rounds.sql");
const MIGRATION_EPC018_OLD_TEXT_SCRUB: &str =
    include_str!("../migrations/epc018_old_text_scrub.sql");
const MIGRATION_EPC008_TEST_RESULTS: &str = include_str!("../migrations/epc008_test_results.sql");
const MIGRATION_EPC008_FOLDER_PREVIEW: &str =
    include_str!("../migrations/epc008_folder_preview.sql");
const MIGRATION_EPC012_PROJECT_DASHBOARD: &str =
    include_str!("../migrations/epc012_project_dashboard.sql");
const MIGRATION_EPC011_SEARCH_INDEX: &str = include_str!("../migrations/search_index.sql");
const MIGRATION_EPC010_CONTEXT_FILES: &str = include_str!("../migrations/epc010_context_files.sql");
const MIGRATION_EPC013_USAGE_RECORDS: &str = include_str!("../migrations/epc013_usage_records.sql");
const MIGRATION_EPC013_PRICING: &str = include_str!("../migrations/epc013_pricing.sql");
const MIGRATION_EPC013_PLAN_WINDOWS: &str = include_str!("../migrations/epc013_plan_windows.sql");
const MIGRATION_EPC013_USAGE_KEPT: &str = include_str!("../migrations/epc013_usage_kept.sql");
const MIGRATION_EPC021_PROMPT_PARTS: &str = include_str!("../migrations/epc021_prompt_parts.sql");
const MIGRATION_EPC018_RETENTION: &str = include_str!("../migrations/epc018_retention.sql");
const MIGRATION_EPC013_CONSULT_ASKER: &str = include_str!("../migrations/epc013_consult_asker.sql");
/// A run's cost is frozen once set (FTR-PRICING): its own statement, as a trigger body holds `;`.
const USAGE_COST_FROZEN_TRIGGER: &str = "CREATE TRIGGER IF NOT EXISTS usage_records_cost_frozen
    BEFORE UPDATE OF cost_usd, cost_source, price_date, billing_class, cost_partial ON usage_records
    WHEN OLD.cost_source IS NOT NULL AND (NEW.cost_usd IS NOT OLD.cost_usd
        OR NEW.cost_source IS NOT OLD.cost_source OR NEW.price_date IS NOT OLD.price_date
        OR NEW.billing_class IS NOT OLD.billing_class OR NEW.cost_partial IS NOT OLD.cost_partial)
    BEGIN SELECT RAISE(ABORT, 'a run''s cost does not change once it is set'); END";
const MIGRATION_EPC006_CHANGE_SETS: &str = include_str!("../migrations/epc006_change_sets.sql");
const MIGRATION_EPC006_CHILD_SESSIONS: &str =
    include_str!("../migrations/epc006_child_sessions.sql");
const MIGRATION_EPC006_HANDOVERS: &str = include_str!("../migrations/epc006_handovers.sql");
const MIGRATION_EPC006_SESSION_MEASURES_TREE: &str =
    include_str!("../migrations/epc006_session_measures_tree.sql");
const MIGRATION_EPC015_ASSET_WORK: &str = include_str!("../migrations/epc015_asset_work.sql");
const MIGRATION_EPC015_ASSET_COLLECTION: &str =
    include_str!("../migrations/epc015_asset_collection.sql");
const MIGRATION_EPC015_ART_DIRECTION: &str = include_str!("../migrations/epc015_art_direction.sql");
const MIGRATION_EPC015_MEDIA_REVIEW: &str = include_str!("../migrations/epc015_media_review.sql");

/// Current workspace `store.db` schema version recorded in `PRAGMA user_version`.
/// Bump this constant whenever a migration is added to `run_workspace_migrations`.
pub const WORKSPACE_SCHEMA_VERSION: i64 = 67;
/// Current app `state.db` schema version recorded in `PRAGMA user_version` (0: written before the
/// app index was versioned). Bump it with each numbered step added to `run_daemon_migrations`.
pub const DAEMON_SCHEMA_VERSION: u32 = 3;

/// Returns the current wall-clock timestamp in Unix epoch milliseconds.
#[must_use]
pub fn now_unix_ms() -> u64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |d| d.as_millis());
    u64::try_from(millis).unwrap_or(u64::MAX)
}

#[must_use]
fn u64_to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[must_use]
fn i64_to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

#[must_use]
fn usize_to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[must_use]
fn i64_to_u32(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

/// Pure serialization of [`RunStatus`] to its canonical SQLite text representation.
#[must_use]
pub const fn run_status_to_str(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "Queued",
        RunStatus::Running => "Running",
        RunStatus::Succeeded => "Succeeded",
        RunStatus::Failed => "Failed",
        RunStatus::Cancelled => "Cancelled",
        RunStatus::Interrupted => "Interrupted",
    }
}

/// Pure parser from SQLite text representation to [`RunStatus`].
pub fn run_status_from_str(raw: &str) -> Result<RunStatus, DaemonError> {
    match raw {
        "Queued" => Ok(RunStatus::Queued),
        "Running" => Ok(RunStatus::Running),
        "Succeeded" => Ok(RunStatus::Succeeded),
        "Failed" => Ok(RunStatus::Failed),
        "Cancelled" => Ok(RunStatus::Cancelled),
        "Interrupted" => Ok(RunStatus::Interrupted),
        other => Err(DaemonError::Database(format!(
            "unrecognized RunStatus in database: '{other}'"
        ))),
    }
}

/// Pure serialization of [`NodeRunStatus`] to its canonical SQLite text representation.
#[must_use]
pub const fn node_run_status_to_str(status: NodeRunStatus) -> &'static str {
    match status {
        NodeRunStatus::Pending => "Pending",
        NodeRunStatus::Running => "Running",
        NodeRunStatus::Succeeded => "Succeeded",
        NodeRunStatus::Skipped => "Skipped",
        NodeRunStatus::Failed => "Failed",
        NodeRunStatus::Cancelled => "Cancelled",
        NodeRunStatus::RolledBack => "RolledBack",
    }
}

/// Pure parser from SQLite text representation to [`NodeRunStatus`].
pub fn node_run_status_from_str(raw: &str) -> Result<NodeRunStatus, DaemonError> {
    match raw {
        "Pending" => Ok(NodeRunStatus::Pending),
        "Running" => Ok(NodeRunStatus::Running),
        "Succeeded" => Ok(NodeRunStatus::Succeeded),
        "Skipped" => Ok(NodeRunStatus::Skipped),
        "Failed" => Ok(NodeRunStatus::Failed),
        "Cancelled" => Ok(NodeRunStatus::Cancelled),
        "RolledBack" => Ok(NodeRunStatus::RolledBack),
        other => Err(DaemonError::Database(format!(
            "unrecognized NodeRunStatus in database: '{other}'"
        ))),
    }
}

/// Pure serialization of [`AssetKind`] to its canonical SQLite text representation.
#[must_use]
pub const fn asset_kind_to_str(kind: AssetKind) -> &'static str {
    kind.as_str()
}

/// Pure parser from SQLite text representation to [`AssetKind`]. It never fails: a name this
/// build does not know is read as [`AssetKind::Binary`].
pub fn asset_kind_from_str(raw: &str) -> Result<AssetKind, DaemonError> {
    Ok(AssetKind::from_name(raw))
}

async fn connect_wal_pool(
    db_path: &Path,
    max_connections: u32,
    idle_timeout: Option<Duration>,
) -> Result<SqlitePool, DaemonError> {
    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(BUSY_TIMEOUT_SECS));

    Ok(SqlitePoolOptions::new()
        .min_connections(0)
        .max_connections(max_connections)
        .idle_timeout(idle_timeout)
        .connect_with(options)
        .await?)
}

/// App-level SQLite WAL index rooted at `{data_dir}/state.db`, holding only the list of known
/// workspaces, the indexes of flow and global agent definitions and the app-wide holds.
#[derive(Clone, Debug)]
pub struct DaemonDb {
    pool: SqlitePool,
}

impl DaemonDb {
    /// Opens (or creates) `{data_dir}/state.db` in WAL mode and runs idempotent app-level schema
    /// migrations (`flows`, `workspaces`, global `agent_profiles`, `agent_ui_metadata`).
    ///
    /// A data folder this creates is made private (0700; an existing one keeps its mode, so
    /// `--data-dir ~` never changes the home folder) and `state.db` 0600. A `state.db` stamped newer
    /// than [`DAEMON_SCHEMA_VERSION`] is refused before anything is written to it; an older one
    /// is backed up beside itself first and restored if a migration fails.
    pub async fn connect(data_dir: &Path) -> Result<Self, DaemonError> {
        storage_compat::create_private_dirs(data_dir)?;
        let db_path = data_dir.join(DB_FILENAME);
        let stored = storage_compat::check_store_version(&db_path, DAEMON_SCHEMA_VERSION).await?;
        storage_compat::prepare_private_sqlite_file(&db_path)?;
        let pool = connect_wal_pool(&db_path, DEFAULT_MAX_CONNECTIONS, None).await?;
        storage_compat::migrate_with_backup(
            &pool,
            &db_path,
            stored,
            DAEMON_SCHEMA_VERSION,
            run_daemon_migrations,
        )
        .await?;
        Ok(Self { pool })
    }

    /// Returns a reference to the underlying `SqlitePool`.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Lists all persisted flow summaries ordered by most recently updated first, each with
    /// when it was archived as its indexed graph says.
    pub async fn list_flows(&self) -> Result<Vec<FlowSummary>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, name, description, node_count, edge_count, updated_at_ms,
                    CASE WHEN json_valid(graph_json)
                         THEN json_extract(graph_json, '$.ui_meta.archived_at_utc_ms') END
                        AS archived_at_utc_ms
             FROM flows
             ORDER BY updated_at_ms DESC, id ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        rows.iter().map(row_to_flow_summary).collect()
    }

    /// Loads a full [`FlowGraph`] by [`FlowId`], or `None` if absent.
    pub async fn get_flow(&self, id: &FlowId) -> Result<Option<FlowGraph>, DaemonError> {
        let row = sqlx::query("SELECT graph_json FROM flows WHERE id = ?1")
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await?;

        match row {
            Some(r) => {
                let graph_json: String = r.try_get("graph_json")?;
                Ok(Some(flow_engine::authored_graph_from_json(&graph_json)?))
            }
            None => Ok(None),
        }
    }

    /// Lists persisted `(flow_id, content_hash)` pairs for definition-index reconciliation.
    pub async fn list_flow_hashes(&self) -> Result<BTreeMap<String, Option<String>>, DaemonError> {
        let rows = sqlx::query("SELECT id, content_hash FROM flows")
            .fetch_all(&self.pool)
            .await?;
        let mut out = BTreeMap::new();
        for row in rows {
            out.insert(row.try_get("id")?, row.try_get("content_hash")?);
        }
        Ok(out)
    }

    /// Inserts or updates a validated [`FlowGraph`] alongside its source file `content_hash`.
    pub async fn upsert_flow_with_hash(
        &self,
        graph: &FlowGraph,
        content_hash: &str,
    ) -> Result<FlowSummary, DaemonError> {
        let graph_json = serde_json::to_string(graph)?;
        let node_count = usize_to_u32(graph.nodes.len());
        let edge_count = usize_to_u32(graph.edges.len());
        let updated_at_ms = now_unix_ms();

        sqlx::query(
            "INSERT INTO flows (
                id, name, description, graph_json, node_count, edge_count, updated_at_ms, content_hash
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                description = excluded.description,
                graph_json = excluded.graph_json,
                node_count = excluded.node_count,
                edge_count = excluded.edge_count,
                updated_at_ms = excluded.updated_at_ms,
                content_hash = excluded.content_hash",
        )
        .bind(graph.id.as_str())
        .bind(&graph.name)
        .bind(&graph.description)
        .bind(&graph_json)
        .bind(i64::from(node_count))
        .bind(i64::from(edge_count))
        .bind(u64_to_i64(updated_at_ms))
        .bind(content_hash)
        .execute(&self.pool)
        .await?;

        Ok(FlowSummary {
            id: graph.id.clone(),
            name: graph.name.clone(),
            description: graph.description.clone(),
            node_count,
            edge_count,
            updated_at_ms,
            current_version_id: None,
            session_count: None,
            last_run_at_utc_ms: None,
            archived_at_utc_ms: graph.ui_meta.as_ref().and_then(|m| m.archived_at_utc_ms),
            deleted_at_utc_ms: None,
        })
    }

    /// Stamps `content_hash` on an existing flow row without altering `graph_json` or timestamps.
    pub async fn set_flow_content_hash(
        &self,
        flow_id: &FlowId,
        content_hash: &str,
    ) -> Result<(), DaemonError> {
        sqlx::query("UPDATE flows SET content_hash = ?1 WHERE id = ?2")
            .bind(content_hash)
            .bind(flow_id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Deletes a persisted flow by [`FlowId`], returning `true` if a row was removed.
    pub async fn delete_flow(&self, flow_id: &FlowId) -> Result<bool, sqlx::Error> {
        let result = sqlx::query("DELETE FROM flows WHERE id = ?1")
            .bind(flow_id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Created flows with unreviewed `NodeKind::Code` scripts (`reviewed: false`), with how many
    /// such scripts each holds and when the flow was last updated.
    pub async fn flows_with_unread_code(
        &self,
    ) -> Result<Vec<flow_engine::attention::UnreadCodeFact>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, name, updated_at_ms, graph_json FROM flows
             WHERE graph_json LIKE '%\"reviewed\":false%'
             ORDER BY updated_at_ms DESC, id ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut facts = Vec::new();
        for row in rows {
            let id: String = row.try_get("id")?;
            let graph_json: String = row.try_get("graph_json")?;
            let graph = match flow_engine::authored_graph_from_json(&graph_json) {
                Ok(graph) => graph,
                Err(err) => {
                    tracing::warn!(flow = %id, error = %err, "unreadable flow skipped in Needs you");
                    continue;
                }
            };
            let count = graph
                .nodes
                .iter()
                .filter(|n| {
                    matches!(
                        n.kind,
                        NodeKind::Code {
                            reviewed: false,
                            ..
                        }
                    )
                })
                .count();
            let Some(unread) = std::num::NonZeroU32::new(usize_to_u32(count)) else {
                continue;
            };
            facts.push(flow_engine::attention::UnreadCodeFact {
                flow_id: FlowId::new(id),
                flow_name: row.try_get("name")?,
                unread,
                since_utc_ms: row.try_get("updated_at_ms")?,
            });
        }
        Ok(facts)
    }
}

/// Per-workspace SQLite WAL store rooted at `<workspace>/.prometheon/store.db`
/// (`WorkspacePaths::store_db`), holding sessions, turns, cards, runs, node runs, assets,
/// worktree leases, specs, and project instructions.
#[derive(Clone, Debug)]
pub struct WorkspaceDb {
    pool: SqlitePool,
    event_store: Arc<WorkspaceEventStore>,
    /// Behind one pointer: a clone stays small, and so do the futures that hold one.
    opened: Arc<OpenedStore>,
}

#[derive(Debug)]
struct OpenedStore {
    /// The `store.db` file this store was opened from.
    store_db_path: PathBuf,
    /// Set on a store written by a newer Prometheon (opened read-only): the upgrade guidance.
    newer_store: Option<String>,
}

impl WorkspaceDb {
    /// Opens (or creates) `<workspace>/.prometheon/store.db` in WAL mode and runs idempotent
    /// workspace store schema migrations.
    ///
    /// Like [`DaemonDb::connect`], a newer store is refused untouched and an older one is backed
    /// up beside itself before its upgrade. The store is 0600; folders it creates are 0700. An
    /// upgraded store then has the texts it held from before masking cleaned, once
    /// ([`crate::old_text_scrub`]).
    pub async fn connect(store_db_path: &Path) -> Result<Self, DaemonError> {
        Self::connect_scrubbing(store_db_path, ScrubStop::Never).await
    }

    /// [`Self::connect`] whose cleaning of old texts stops at `stop`, as a daemon stopped there
    /// leaves it (for tests).
    #[doc(hidden)]
    pub async fn connect_scrubbing(
        store_db_path: &Path,
        stop: ScrubStop,
    ) -> Result<Self, DaemonError> {
        if let Some(parent) = store_db_path.parent() {
            storage_compat::create_private_dirs(parent)?;
        }
        let app_schema = u32::try_from(WORKSPACE_SCHEMA_VERSION)
            .map_err(|err| DaemonError::Internal(err.to_string()))?;
        let stored = storage_compat::check_store_version(store_db_path, app_schema).await?;
        storage_compat::prepare_private_sqlite_file(store_db_path)?;
        let pool = connect_wal_pool(
            store_db_path,
            WORKSPACE_MAX_CONNECTIONS,
            Some(Duration::from_secs(WORKSPACE_IDLE_TIMEOUT_SECS)),
        )
        .await?;
        storage_compat::migrate_with_backup(
            &pool,
            store_db_path,
            stored,
            app_schema,
            run_workspace_migrations,
        )
        .await?;
        old_text_scrub::run(&pool, store_db_path, stored.is_none(), stop).await;
        let event_store = Arc::new(WorkspaceEventStore::new(pool.clone()));
        Ok(Self {
            pool,
            event_store,
            opened: Arc::new(OpenedStore {
                store_db_path: store_db_path.to_path_buf(),
                newer_store: None,
            }),
        })
    }

    /// Opens an existing `<workspace>/.prometheon/store.db` strictly read-only without running
    /// migrations or modifying the database file. Returns `Ok(None)` when `PRAGMA user_version`
    /// is older than [`WORKSPACE_SCHEMA_VERSION`] so callers can upgrade on a write open. A store
    /// written by a newer Prometheon opens read-only too; only a write open refuses it.
    pub async fn connect_readonly(store_db_path: &Path) -> Result<Option<Self>, DaemonError> {
        let options = SqliteConnectOptions::new()
            .filename(store_db_path)
            .read_only(true)
            .busy_timeout(Duration::from_secs(BUSY_TIMEOUT_SECS));
        let pool = SqlitePoolOptions::new()
            .min_connections(0)
            .max_connections(WORKSPACE_MAX_CONNECTIONS)
            .idle_timeout(Some(Duration::from_secs(WORKSPACE_IDLE_TIMEOUT_SECS)))
            .connect_with(options)
            .await?;
        let version: i64 = match sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&pool)
            .await
        {
            Ok(v) => v,
            Err(err) => {
                pool.close().await;
                return Err(err.into());
            }
        };
        if version < WORKSPACE_SCHEMA_VERSION {
            pool.close().await;
            return Ok(None);
        }
        let newer_store = match (
            u32::try_from(version),
            u32::try_from(WORKSPACE_SCHEMA_VERSION),
        ) {
            (Ok(stored), Ok(app)) => {
                storage_compat::newer_store_message(store_db_path, stored, app)
            }
            (Err(_), _) | (_, Err(_)) => None,
        };
        if let Some(message) = &newer_store {
            tracing::warn!(store = %store_db_path.display(), "{message}");
        }
        let event_store = Arc::new(WorkspaceEventStore::new(pool.clone()));
        Ok(Some(Self {
            pool,
            event_store,
            opened: Arc::new(OpenedStore {
                store_db_path: store_db_path.to_path_buf(),
                newer_store,
            }),
        }))
    }

    /// The upgrade guidance when this store was written by a newer Prometheon and is open
    /// read-only; `None` for a store this version can write.
    #[must_use]
    pub fn newer_store(&self) -> Option<&str> {
        self.opened.newer_store.as_deref()
    }

    /// Marks every `Queued` or `Running` run not in `active_run_ids` as `Failed` with `reason`
    /// and appends one terminal [`RunEvent::RunStateChanged`] event for each.
    ///
    /// Appends the terminal event before updating `runs` so an event-append failure leaves the
    /// row non-terminal and eligible for retry on the next write open.
    pub async fn fail_orphaned_runs(
        &self,
        active_run_ids: &HashSet<RunId>,
        reason: &str,
    ) -> Result<Vec<RunId>, DaemonError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM runs WHERE status IN ('Queued', 'Running') ORDER BY started_at_ms ASC, id ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let masked_reason = mask_secrets(reason);
        let mut failed = Vec::new();
        for run_id in rows.into_iter().map(RunId::new) {
            if active_run_ids.contains(&run_id) {
                continue;
            }
            let finished_at_ms = now_unix_ms();
            let event = RunEvent::RunStateChanged {
                run_id: run_id.clone(),
                status: RunStatus::Failed,
                timestamp_unix_ms: finished_at_ms,
                error: Some(masked_reason.as_ref().to_owned()),
            };
            self.event_store
                .append(NewEvent::run(run_id.clone(), None, event))
                .await
                .map_err(DaemonError::Contract)?;

            let res = sqlx::query(
                "UPDATE runs SET status = ?1, finished_at_ms = ?2, error = ?3 \
                 WHERE id = ?4 AND status IN ('Queued', 'Running')",
            )
            .bind(run_status_to_str(RunStatus::Failed))
            .bind(u64_to_i64(finished_at_ms))
            .bind(masked_reason.as_ref())
            .bind(run_id.as_str())
            .execute(&self.pool)
            .await?;

            if res.rows_affected() > 0 {
                failed.push(run_id);
            }
        }
        Ok(failed)
    }

    /// Returns a reference to the underlying `SqlitePool`.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Returns the workspace's durable [`WorkspaceEventStore`].
    #[must_use]
    pub fn event_store(&self) -> &Arc<WorkspaceEventStore> {
        &self.event_store
    }

    /// The paths of this store's workspace, when the store sits where [`WorkspacePaths`] puts
    /// it (`None` for a store opened from anywhere else).
    pub(crate) fn workspace_paths(&self) -> Option<WorkspacePaths> {
        let at = &self.opened.store_db_path;
        let paths = WorkspacePaths::of(at.parent()?.parent()?);
        (&paths.store_db == at).then_some(paths)
    }

    /// Inserts a new run snapshot row and initializes `Pending` rows in `node_runs` for all nodes.
    pub async fn insert_run(
        &self,
        run_id: &RunId,
        flow: &FlowGraph,
        status: RunStatus,
        started_at_ms: u64,
    ) -> Result<(), DaemonError> {
        let raw_snapshot_json = serde_json::to_string(flow)?;
        let flow_snapshot_json = mask_json_text(&raw_snapshot_json);
        let healthy_quota_json = serde_json::to_string(&QuotaStatus::Healthy)?;
        let empty_outputs_json = "{}";

        let mut tx = self.pool.begin().await?;

        sqlx::query(
            "INSERT INTO runs (
                id, flow_id, flow_snapshot_json, status, started_at_ms,
                finished_at_ms, input_tokens, output_tokens, error
             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 0, 0, NULL)",
        )
        .bind(run_id.as_str())
        .bind(flow.id.as_str())
        .bind(flow_snapshot_json.as_ref())
        .bind(run_status_to_str(status))
        .bind(u64_to_i64(started_at_ms))
        .execute(&mut *tx)
        .await?;

        for node in &flow.nodes {
            if matches!(node.kind, NodeKind::End {}) {
                continue;
            }
            sqlx::query(
                "INSERT INTO node_runs (
                    run_id, node_id, status, iteration, input_tokens, output_tokens,
                    quota_json, break_reason_json, outputs_json, log_asset_json, error
                 ) VALUES (?1, ?2, ?3, 0, 0, 0, ?4, NULL, ?5, NULL, NULL)
                 ON CONFLICT(run_id, node_id, iteration) DO NOTHING",
            )
            .bind(run_id.as_str())
            .bind(node.id.as_str())
            .bind(node_run_status_to_str(NodeRunStatus::Pending))
            .bind(&healthy_quota_json)
            .bind(empty_outputs_json)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    /// Persists pre-composed per-node system prompts onto initialized `node_runs` rows.
    pub async fn set_run_composed_prompts(
        &self,
        run_id: &RunId,
        composed_prompts: &BTreeMap<NodeId, ComposedSystemPrompt>,
    ) -> Result<(), DaemonError> {
        if composed_prompts.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for (node_id, prompt) in composed_prompts {
            let raw_json = serde_json::to_string(prompt)?;
            let json = mask_json_text(&raw_json);
            sqlx::query(
                "UPDATE node_runs SET composed_prompt_json = ?1
                 WHERE run_id = ?2 AND node_id = ?3 AND iteration = 0",
            )
            .bind(json.as_ref())
            .bind(run_id.as_str())
            .bind(node_id.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Updates a run's non-terminal lifecycle status (e.g., `Queued -> Running`).
    pub async fn update_run_status(
        &self,
        run_id: &RunId,
        status: RunStatus,
        error: Option<&str>,
    ) -> Result<(), DaemonError> {
        let masked_err = error.map(mask_secrets);
        sqlx::query("UPDATE runs SET status = ?1, error = ?2 WHERE id = ?3")
            .bind(run_status_to_str(status))
            .bind(masked_err.as_deref())
            .bind(run_id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Updates cumulative token usage on a run row during live execution.
    pub async fn update_run_tokens(
        &self,
        run_id: &RunId,
        total_tokens: TokenUsage,
    ) -> Result<(), DaemonError> {
        sqlx::query("UPDATE runs SET input_tokens = ?1, output_tokens = ?2 WHERE id = ?3")
            .bind(u64_to_i64(total_tokens.input_tokens))
            .bind(u64_to_i64(total_tokens.output_tokens))
            .bind(run_id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Persists terminal run status, completion timestamp, cumulative tokens, optional error,
    /// and optional published Git result branches.
    pub async fn update_run_terminal(
        &self,
        run_id: &RunId,
        status: RunStatus,
        finished_at_ms: u64,
        total_tokens: TokenUsage,
        error: Option<&str>,
        result_branches: Option<&[RunResultBranch]>,
    ) -> Result<(), DaemonError> {
        let result_branches_json = match result_branches.filter(|b| !b.is_empty()) {
            Some(branches) => Some(mask_json_text(&serde_json::to_string(branches)?).into_owned()),
            None => None,
        };
        let masked_err = error.map(mask_secrets);
        sqlx::query(
            "UPDATE runs
             SET status = ?1,
                 finished_at_ms = ?2,
                 input_tokens = ?3,
                 output_tokens = ?4,
                 error = ?5,
                 result_branches_json = ?6
             WHERE id = ?7",
        )
        .bind(run_status_to_str(status))
        .bind(u64_to_i64(finished_at_ms))
        .bind(u64_to_i64(total_tokens.input_tokens))
        .bind(u64_to_i64(total_tokens.output_tokens))
        .bind(masked_err.as_deref())
        .bind(result_branches_json.as_deref())
        .bind(run_id.as_str())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Upserts a single node's execution snapshot inside `node_runs`.
    pub async fn upsert_node_run(
        &self,
        run_id: &RunId,
        snapshot: &NodeExecutionSnapshot,
    ) -> Result<(), DaemonError> {
        let quota_json =
            mask_json_text(&serde_json::to_string(&snapshot.quota_status)?).into_owned();
        let break_reason_json = match &snapshot.break_reason {
            Some(reason) => Some(mask_json_text(&serde_json::to_string(reason)?).into_owned()),
            None => None,
        };
        let outputs_json = mask_json_text(&serde_json::to_string(&snapshot.outputs)?).into_owned();
        let log_asset_json = match &snapshot.log_asset {
            Some(asset) => Some(mask_json_text(&serde_json::to_string(asset)?).into_owned()),
            None => None,
        };
        let composed_prompt_json = snapshot
            .composed_prompt
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .map(|raw| mask_json_text(&raw).into_owned());
        let masked_error = snapshot.error.as_deref().map(mask_secrets);

        sqlx::query(
            "INSERT INTO node_runs (
                run_id, node_id, status, iteration, input_tokens, output_tokens,
                quota_json, break_reason_json, outputs_json, log_asset_json, error,
                composed_prompt_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(run_id, node_id, iteration) DO UPDATE SET
                status = excluded.status,
                input_tokens = excluded.input_tokens,
                output_tokens = excluded.output_tokens,
                quota_json = excluded.quota_json,
                break_reason_json = excluded.break_reason_json,
                outputs_json = excluded.outputs_json,
                log_asset_json = excluded.log_asset_json,
                error = excluded.error,
                composed_prompt_json = COALESCE(excluded.composed_prompt_json, node_runs.composed_prompt_json)",
        )
        .bind(run_id.as_str())
        .bind(snapshot.node_id.as_str())
        .bind(node_run_status_to_str(snapshot.status))
        .bind(i64::from(snapshot.iteration))
        .bind(u64_to_i64(snapshot.token_usage.input_tokens))
        .bind(u64_to_i64(snapshot.token_usage.output_tokens))
        .bind(&quota_json)
        .bind(break_reason_json.as_deref())
        .bind(&outputs_json)
        .bind(log_asset_json.as_deref())
        .bind(masked_error.as_deref())
        .bind(composed_prompt_json.as_deref())
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Loads the complete [`RunDetailsResponse`] (summary + all node snapshots) for a run.
    pub async fn get_run_details(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunDetailsResponse>, DaemonError> {
        let run_row = sqlx::query(
            "SELECT id, flow_id, status, started_at_ms, finished_at_ms, input_tokens, output_tokens,
                    result_branches_json
             FROM runs
             WHERE id = ?1",
        )
        .bind(run_id.as_str())
        .fetch_optional(&self.pool)
        .await?;

        let Some(run_row) = run_row else {
            return Ok(None);
        };

        let summary = row_to_run_summary(&run_row)?;
        let result_branches_raw: Option<String> = run_row.try_get("result_branches_json")?;
        let result_branches: Option<Vec<RunResultBranch>> = match result_branches_raw {
            Some(raw) => {
                let parsed: Vec<RunResultBranch> = serde_json::from_str(&raw)?;
                (!parsed.is_empty()).then_some(parsed)
            }
            None => None,
        };

        let node_rows = sqlx::query(
            "SELECT nr.node_id, nr.status, nr.iteration, totals.input_tokens, totals.output_tokens,
                    nr.quota_json, nr.break_reason_json, nr.outputs_json, nr.log_asset_json,
                    nr.error, nr.composed_prompt_json
             FROM node_runs nr
             JOIN (
                 SELECT node_id, MAX(iteration) AS max_iter,
                        SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens
                 FROM node_runs WHERE run_id = ?1 GROUP BY node_id
             ) totals ON totals.node_id = nr.node_id AND totals.max_iter = nr.iteration
             WHERE nr.run_id = ?1
             ORDER BY nr.node_id ASC",
        )
        .bind(run_id.as_str())
        .fetch_all(&self.pool)
        .await?;

        let nodes = node_rows
            .iter()
            .map(row_to_node_snapshot)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(RunDetailsResponse {
            summary,
            nodes,
            result_branches,
        }))
    }

    /// The nodes of `run_ids` whose latest iteration is running now, in one query.
    pub async fn running_nodes(
        &self,
        run_ids: &[RunId],
    ) -> Result<Vec<(RunId, NodeId)>, DaemonError> {
        if run_ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<&str> = run_ids.iter().map(RunId::as_str).collect();
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT nr.run_id, nr.node_id FROM node_runs nr
             WHERE nr.run_id IN (SELECT value FROM json_each(?1)) AND nr.status = ?2
               AND nr.iteration = (SELECT MAX(iteration) FROM node_runs
                                   WHERE run_id = nr.run_id AND node_id = nr.node_id)
             ORDER BY nr.run_id, nr.node_id",
        )
        .bind(serde_json::to_string(&ids)?)
        .bind(node_run_status_to_str(NodeRunStatus::Running))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(run, node)| (RunId::new(run), NodeId(node)))
            .collect())
    }

    /// Returns `true` if a run record with `run_id` exists in this workspace store.
    pub async fn run_exists(&self, run_id: &RunId) -> Result<bool, DaemonError> {
        let row = sqlx::query("SELECT 1 AS present FROM runs WHERE id = ?1 LIMIT 1")
            .bind(run_id.as_str())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// Aggregates read-only per-flow session counts and latest run timestamps (`started_at_ms`
    /// or `finished_at_ms`) from this workspace store without mutating any state.
    pub async fn collect_flow_usage(
        &self,
    ) -> Result<(BTreeMap<String, u32>, BTreeMap<String, u64>), DaemonError> {
        let mut session_counts: BTreeMap<String, u32> = BTreeMap::new();
        let live = "SELECT session_json FROM sessions WHERE deleted_at_utc_ms IS NULL";
        let session_rows: Vec<(String,)> = sqlx::query_as(live).fetch_all(&self.pool).await?;
        for (raw,) in session_rows {
            if let Some((_, _, flow_ids)) = extract_session_flow_ids(&raw) {
                for fid in flow_ids {
                    let count = session_counts.entry(fid).or_insert(0);
                    *count = count.saturating_add(1);
                }
            }
        }

        let mut last_runs: BTreeMap<String, u64> = BTreeMap::new();
        let run_rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT flow_id, MAX(CASE WHEN finished_at_ms IS NOT NULL AND finished_at_ms > started_at_ms THEN finished_at_ms ELSE started_at_ms END) AS last_run_ms
             FROM runs
             GROUP BY flow_id",
        )
        .fetch_all(&self.pool)
        .await?;
        for (flow_id, last_run_ms) in run_rows {
            let ts = i64_to_u64(last_run_ms);
            last_runs
                .entry(flow_id)
                .and_modify(|prev| *prev = (*prev).max(ts))
                .or_insert(ts);
        }

        Ok((session_counts, last_runs))
    }

    /// Lists `(session_id, session_title)` pairs for sessions in this workspace store whose JSON
    /// references `flow_id` via `flow_id` or `flow_template_id`; a deleted session is left out.
    pub async fn list_sessions_referencing_flow(
        &self,
        flow_id: &FlowId,
    ) -> Result<Vec<(String, String)>, DaemonError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, session_json FROM sessions WHERE deleted_at_utc_ms IS NULL
             ORDER BY updated_at_utc_ms DESC, id ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut matches = Vec::new();
        for (row_id, raw) in rows {
            if let Some((parsed_id, title, flow_ids)) = extract_session_flow_ids(&raw)
                && flow_ids.contains(flow_id.as_str())
            {
                let id = if parsed_id.is_empty() {
                    row_id
                } else {
                    parsed_id
                };
                let label = if title.trim().is_empty() {
                    id.clone()
                } else {
                    title
                };
                matches.push((id, label));
            }
        }
        Ok(matches)
    }

    pub async fn insert_trial_run(
        &self,
        id: &RunId,
        aid: &AgentId,
        brief: &str,
    ) -> Result<(), DaemonError> {
        let masked_brief = mask_secrets(brief);
        let sql = "INSERT INTO trial_runs (run_id, agent_id, brief, output_check_json) VALUES (?1, ?2, ?3, NULL)";
        sqlx::query(sql)
            .bind(id.as_str())
            .bind(aid.as_str())
            .bind(masked_brief.as_ref())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Marks a trial as the run of one Prompt Lab cell.
    pub async fn set_trial_lab(&self, id: &RunId, lab: &LabRunRef) -> Result<(), DaemonError> {
        let raw = serde_json::to_string(lab)?;
        let masked = mask_json_text(&raw);
        sqlx::query("UPDATE trial_runs SET lab_json = ?1 WHERE run_id = ?2")
            .bind(masked.as_ref())
            .bind(id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Marks a trial as the one run of a Prompt Lab review.
    pub async fn set_trial_review(
        &self,
        id: &RunId,
        review: &LabReviewId,
    ) -> Result<(), DaemonError> {
        sqlx::query("UPDATE trial_runs SET review_id = ?1 WHERE run_id = ?2")
            .bind(review.as_str())
            .bind(id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_trial_output_check(
        &self,
        id: &RunId,
        check: &OutputCheckResult,
    ) -> Result<(), DaemonError> {
        let raw = serde_json::to_string(check)?;
        let masked = mask_json_text(&raw);
        sqlx::query("UPDATE trial_runs SET output_check_json = ?1 WHERE run_id = ?2")
            .bind(masked.as_ref())
            .bind(id.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_trial_run_view(
        &self,
        id: &RunId,
    ) -> Result<Option<TrialRunView>, DaemonError> {
        let sql = "SELECT agent_id, brief, output_check_json FROM trial_runs WHERE run_id = ?1";
        let row: Option<(String, String, Option<String>)> = sqlx::query_as(sql)
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await?;
        let (Some((aid, brief, raw)), Some(run)) = (row, self.get_run_details(id).await?) else {
            return Ok(None);
        };
        let output_check = raw.map(|s| serde_json::from_str(&s)).transpose()?;
        Ok(Some(TrialRunView {
            agent_id: AgentId::new(aid),
            brief,
            run,
            output_check,
        }))
    }

    pub async fn list_agent_trial_runs(
        &self,
        agent_id: &AgentId,
    ) -> Result<Vec<TrialRunSummary>, DaemonError> {
        type Row8 = (
            String,
            String,
            i64,
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let sql =
            "SELECT t.run_id, r.status, r.started_at_ms, r.finished_at_ms, t.output_check_json, t.lab_json,
                   t.review_id, t.plugin_json FROM trial_runs t JOIN runs r ON r.id = t.run_id
                   WHERE t.agent_id = ?1 ORDER BY r.started_at_ms DESC, t.rowid DESC";
        let rows: Vec<Row8> = sqlx::query_as(sql)
            .bind(agent_id.as_str())
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(|(rid, st, started, finished, raw, lab, review, plugin)| {
                let chk = raw
                    .map(|s| serde_json::from_str::<OutputCheckResult>(&s))
                    .transpose()?;
                Ok(TrialRunSummary {
                    run_id: RunId::new(rid),
                    agent_id: agent_id.clone(),
                    status: run_status_from_str(&st)?,
                    started_at_ms: i64_to_u64(started),
                    finished_at_ms: finished.map(i64_to_u64),
                    passed: chk.as_ref().map(flow_engine::contract_met),
                    lab: lab.and_then(|s| serde_json::from_str(&s).ok()),
                    review: review.map(LabReviewId::new),
                    plugin: plugin.and_then(|s| serde_json::from_str(&s).ok()),
                })
            })
            .collect()
    }

    /// Persists an [`AssetHandle`]'s metadata row into the `assets` table (idempotent on `hash`).
    pub async fn insert_asset(&self, handle: &AssetHandle) -> Result<(), DaemonError> {
        let created_at_ms = now_unix_ms();
        let filename = mask_secrets(&handle.filename);

        sqlx::query(
            "INSERT INTO assets (
                hash, kind, mime, size_bytes, filename, producer_node, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(hash) DO NOTHING",
        )
        .bind(handle.hash.as_str())
        .bind(asset_kind_to_str(handle.kind))
        .bind(&handle.mime)
        .bind(u64_to_i64(handle.size_bytes))
        .bind(filename.as_ref())
        .bind(handle.producer_node.as_str())
        .bind(u64_to_i64(created_at_ms))
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Records a [`TimelineSpanKind::InstructionUpdated`] row in `session_timeline_spans` for
    /// every active (`Running`, `NeedsYou`, `Paused`) session of `project_id` in this workspace,
    /// returning metadata needed to append durable workspace events.
    pub async fn record_instruction_updated_for_active_sessions(
        &self,
        project_id: &ProjectId,
        ts_utc_ms: i64,
    ) -> Result<Vec<(SessionId, Option<RunId>, DeliveryPolicy, CommitAuthorMode)>, DaemonError>
    {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, session_json
             FROM sessions
             WHERE status IN ('Running', 'NeedsYou', 'Paused')
             ORDER BY updated_at_utc_ms DESC, id ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut matched = Vec::new();
        let mut tx = self.pool.begin().await?;
        for (row_id, raw_json) in rows {
            let session: Session = serde_json::from_str(&raw_json)?;
            if session
                .project_id
                .as_ref()
                .is_some_and(|pid| pid != project_id)
            {
                continue;
            }
            let session_id = if session.id.as_str().is_empty() {
                SessionId::new(row_id)
            } else {
                session.id.clone()
            };
            sqlx::query(
                "INSERT INTO session_timeline_spans (
                    id, session_id, agent_name, turn_id, card_code, kind, label,
                    start_utc_ms, end_utc_ms
                 ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8)",
            )
            .bind(generate_prefixed_ulid("spn"))
            .bind(session_id.as_str())
            .bind("Project")
            .bind(session.active_turn_id.as_ref().map(|t| t.as_str()))
            .bind(timeline_span_kind_to_str(
                TimelineSpanKind::InstructionUpdated,
            ))
            .bind("Project core instruction updated")
            .bind(ts_utc_ms)
            .bind(ts_utc_ms)
            .execute(&mut *tx)
            .await?;

            matched.push((
                session_id,
                session.linked_run_id,
                session.delivery_policy,
                session.commit_author_mode,
            ));
        }
        tx.commit().await?;
        Ok(matched)
    }

    /// Retrieves persisted metadata for a CAS asset hash, if recorded in the `assets` table.
    pub async fn get_asset_metadata(
        &self,
        hash: &Blake3Hash,
    ) -> Result<Option<AssetHandle>, DaemonError> {
        let row = sqlx::query(
            "SELECT hash, kind, mime, size_bytes, filename, producer_node
             FROM assets
             WHERE hash = ?1",
        )
        .bind(hash.as_str())
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some(ref r) => Ok(Some(row_to_asset_handle(r)?)),
            None => Ok(None),
        }
    }
}

async fn run_daemon_migrations(pool: &SqlitePool) -> Result<(), DaemonError> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS flows (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT NOT NULL,
            graph_json TEXT NOT NULL,
            node_count INTEGER NOT NULL,
            edge_count INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            content_hash TEXT
        )",
    )
    .execute(pool)
    .await?;

    sqlx::raw_sql(MIGRATION_0002_PROJECTS_AGENTS)
        .execute(pool)
        .await?;

    sqlx::raw_sql(MIGRATION_0003_SESSIONS_TURNS)
        .execute(pool)
        .await?;

    for (probe_sql, alter_sql) in [
        (
            "SELECT 1 FROM pragma_table_info('flows') WHERE name = 'content_hash'",
            "ALTER TABLE flows ADD COLUMN content_hash TEXT",
        ),
        (
            "SELECT 1 FROM pragma_table_info('agent_profiles') WHERE name = 'content_hash'",
            "ALTER TABLE agent_profiles ADD COLUMN content_hash TEXT",
        ),
        (
            "SELECT 1 FROM pragma_table_info('agent_profiles') WHERE name = 'library_item_id'",
            "ALTER TABLE agent_profiles ADD COLUMN library_item_id TEXT",
        ),
        // Step 2 (EPC-013 CONSUMPTION): a removed project keeps its entry, marked, so its
        // store's usage is still summed until it is forgotten for good.
        (
            "SELECT 1 FROM pragma_table_info('workspaces') WHERE name = 'removed_at_utc_ms'",
            "ALTER TABLE workspaces ADD COLUMN removed_at_utc_ms INTEGER",
        ),
        // Step 3 (EPC-018 FIX-018-D): the branches chosen at the removal, for its purge.
        (
            "SELECT 1 FROM pragma_table_info('workspaces') WHERE name = 'removed_delete_branches_json'",
            "ALTER TABLE workspaces ADD COLUMN removed_delete_branches_json TEXT",
        ),
    ] {
        let present: Option<i64> = sqlx::query_scalar(probe_sql).fetch_optional(pool).await?;
        if present.is_none() {
            sqlx::query(alter_sql).execute(pool).await?;
        }
    }
    apply_additive_migration(pool, MIGRATION_0018_AGENT_LOOP_GUARD).await?;
    // App-wide holds that outlive a restart: `triggers` while the emergency stop holds them.
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS app_holds (
            name TEXT PRIMARY KEY,
            since_utc_ms INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    // Version 1 is the idempotent baseline above; step 2 is the projects' removed mark; step 3
    // the branches chosen at a project's removal.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {DAEMON_SCHEMA_VERSION}"
    )))
    .execute(pool)
    .await?;

    Ok(())
}

async fn run_workspace_migrations(pool: &SqlitePool) -> Result<(), DaemonError> {
    sqlx::raw_sql(MIGRATION_0004_WORKSPACE_STORE)
        .execute(pool)
        .await?;

    let has_result_branches: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('runs') WHERE name = 'result_branches_json'",
    )
    .fetch_optional(pool)
    .await?;
    if has_result_branches.is_none() {
        sqlx::query("ALTER TABLE runs ADD COLUMN result_branches_json TEXT")
            .execute(pool)
            .await?;
    }

    migrate_node_runs_primary_key(pool).await?;

    init_worktree_leases_schema(pool).await?;

    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS trial_runs (
            run_id TEXT PRIMARY KEY, agent_id TEXT NOT NULL, brief TEXT NOT NULL, output_check_json TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_trial_runs_agent_id ON trial_runs(agent_id);",
    )
    .execute(pool)
    .await?;

    sqlx::raw_sql(MIGRATION_0007_CUSTOM_PROGRAMS)
        .execute(pool)
        .await?;

    let has_library_item_id: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('agent_profiles') WHERE name = 'library_item_id'",
    )
    .fetch_optional(pool)
    .await?;
    if has_library_item_id.is_none() {
        sqlx::query("ALTER TABLE agent_profiles ADD COLUMN library_item_id TEXT")
            .execute(pool)
            .await?;
    }

    sqlx::raw_sql(MIGRATION_0008_SCOPED_OVERRIDES)
        .execute(pool)
        .await?;
    sqlx::raw_sql(MIGRATION_0009_BUILDER).execute(pool).await?;

    apply_additive_migration(pool, MIGRATION_EPC003_PROJECT_SETTINGS).await?;
    apply_additive_migration(pool, MIGRATION_EPC003_FOLDER_LINKS).await?;
    apply_additive_migration(pool, MIGRATION_EPC003_SPEC_DOCUMENTS).await?;
    apply_additive_migration(pool, MIGRATION_EPC003_NODE_COMPOSED_PROMPT).await?;
    apply_additive_migration(pool, MIGRATION_0010_ARTIFACTS).await?;
    apply_additive_migration(pool, MIGRATION_EPC005_TOOL_CALLS).await?;
    apply_additive_migration(pool, MIGRATION_0012_INVOCATIONS).await?;
    apply_additive_migration(pool, MIGRATION_0013_CONVERSATIONS).await?;
    apply_additive_migration(pool, MIGRATION_0014_LIMIT_EVENTS).await?;
    apply_additive_migration(pool, MIGRATION_0015_INVOCATION_OUTPUT).await?;
    apply_additive_migration(pool, MIGRATION_0016_CONVERSATION_AGENTS_TURNS).await?;
    apply_additive_migration(pool, MIGRATION_0017_INVOCATION_MOVES).await?;
    apply_additive_migration(pool, MIGRATION_0018_AGENT_LOOP_GUARD).await?;
    apply_additive_migration(pool, MIGRATION_EPC004_SESSION_LAUNCH).await?;
    apply_additive_migration(pool, MIGRATION_EPC004_SESSION_CHECKPOINTS).await?;
    // Its triggers hold `;` inside BEGIN … END, so it runs whole rather than split.
    sqlx::raw_sql(MIGRATION_EPC004_SESSION_GATES)
        .execute(pool)
        .await?;
    apply_additive_migration(pool, MIGRATION_EPC004_PAUSE_CUT_RUNS).await?;
    apply_additive_migration(pool, MIGRATION_EPC004_RECOVERY_SETTINGS).await?;
    sqlx::raw_sql(MIGRATION_EPC004_TRIGGERS)
        .execute(pool)
        .await?;
    let rebuilt: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('trigger_runs') WHERE name = 'launch_json'",
    )
    .fetch_optional(pool)
    .await?;
    if rebuilt.is_none() {
        let mut tx = pool.begin().await?;
        sqlx::raw_sql(MIGRATION_EPC004_TRIGGER_LAUNCH)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    apply_additive_migration(pool, MIGRATION_EPC023_BUILDER_CLI).await?;
    apply_additive_migration(pool, MIGRATION_EPC009_CARD_CODE_HIGH).await?;
    apply_additive_migration(pool, MIGRATION_EPC009_GIT_DELIVERY).await?;
    apply_additive_migration(pool, MIGRATION_EPC009_FIRST_VERSION).await?;
    // The Prompt Lab cell a trial ran for (`TrialRunSummary::lab`), as JSON (step 30).
    apply_additive_migration(pool, "ALTER TABLE trial_runs ADD COLUMN lab_json TEXT").await?;
    // When each card's runs started and ended (step 31; it was written as 30 on the EPC-007
    // branch while `dev` took 30 for the Prompt Lab column: both are additive and run on every
    // store older than 32).
    apply_additive_migration(pool, MIGRATION_EPC007_CARD_RUN_INTERVALS).await?;
    // Tracked work processes for orphan cleanup (step 32; bumped above EPC-007's 31 on merge).
    apply_additive_migration(pool, MIGRATION_EPC018_PROCESSES).await?;
    // Round dashboard points, session pins, and 20-round unpinned KPI window (step 33).
    apply_additive_migration(pool, MIGRATION_EPC012_DASHBOARD_POINTS).await?;
    // EPC-008's two steps: written as 32 and 33 on its own branch, 34 and 35 once Line B's two
    // steps above had taken those numbers on `dev`.
    // The files of a card's diff marked viewed, with the patch hash seen (step 34).
    apply_additive_migration(pool, MIGRATION_EPC008_CARD_FILE_VIEWS).await?;
    // Line-anchored inline diff review comments on a card (step 35).
    apply_additive_migration(pool, MIGRATION_EPC008_REVIEW_COMMENTS).await?;
    // Durable event scope/nested-session columns and joined invocation stream columns (step 36).
    apply_additive_migration(pool, MIGRATION_EPC012_EVENT_SCOPE).await?;
    // Per-iteration invocation inspection snapshots, CAS blob refs, and compat views (step 37).
    apply_additive_migration(pool, MIGRATION_EPC012_INVOCATIONS).await?;
    // The environment audit of each invocation, names only (EPC-018 FTR-ENVIRONMENT, step 38).
    apply_additive_migration(pool, MIGRATION_EPC018_ENV_AUDIT).await?;
    // A session's chat threads and messages (EPC-011 FTR-CHAT, step 39).
    apply_additive_migration(pool, MIGRATION_EPC011_SESSION_CHATS).await?;
    // The questions agents ask the person and their answers (EPC-011 FTR-QUESTIONS, step 40).
    apply_additive_migration(pool, MIGRATION_EPC011_QUESTIONS).await?;
    // Indexes for Needs you and What happened reads (EPC-011 FTR-ATTENTION, step 41).
    apply_additive_migration(pool, MIGRATION_EPC011_EVENTS_KIND_INDEX).await?;
    // The Prompt Lab review a trial ran for (`TrialRunSummary::review`) (step 42; written as 38
    // on the EPC-014 branch while `dev` took 38 to 41 for EPC-018 and EPC-011).
    apply_additive_migration(pool, "ALTER TABLE trial_runs ADD COLUMN review_id TEXT").await?;
    // The sub-agents a CLI started inside one invocation and the processes kept below a run
    // (EPC-012 FTR-INSIDE, step 43; written as 38 on its own branch).
    apply_additive_migration(pool, MIGRATION_EPC012_SUB_RUNS).await?;
    // The run key and the handoff hash of a recorded node (EPC-006 FTR-KEYS, step 44; written
    // as 38 on the epic branch while `dev` took 38 to 43).
    apply_additive_migration(pool, MIGRATION_EPC006_REPLAY_KEYS).await?;
    // One row per round of a session (EPC-006 FTR-ROUND, step 45; written as 39 on the epic
    // branch).
    apply_additive_migration(pool, MIGRATION_EPC006_SESSION_ROUNDS).await?;
    // Where the cleaning of the texts stored before masking stands (EPC-018 FTR-MASKING, step 46;
    // written as 44 on its own branch).
    apply_additive_migration(pool, MIGRATION_EPC018_OLD_TEXT_SCRUB).await?;
    // Per-folder JUnit path plus test_runs and test_results tables (EPC-008 FTR-RESULTS, step 47;
    // written as 36 on lane-b).
    apply_additive_migration(pool, MIGRATION_EPC008_TEST_RESULTS).await?;
    // Per-folder preview settings and approval timestamps (EPC-008 FTR-PREVIEW, step 48; written
    // as 37 on lane-b).
    apply_additive_migration(pool, MIGRATION_EPC008_FOLDER_PREVIEW).await?;
    // Project dashboard tiles and per-session measures (EPC-012 FTR-PROJECTDASH, step 49).
    apply_additive_migration(pool, MIGRATION_EPC012_PROJECT_DASHBOARD).await?;
    // Change sets of steps without a card, and step comments' turn and round (EPC-006
    // FTR-CHANGES, step 50; written as 40 on the feature branch, then 47 and 49 at the syncs).
    apply_additive_migration(pool, MIGRATION_EPC006_CHANGE_SETS).await?;
    // A child session's link to its parent and its tree (EPC-006 FTR-NESTED, step 51; written as
    // 47 on the epic branch while `dev` took 47 to 49).
    apply_additive_migration(pool, MIGRATION_EPC006_CHILD_SESSIONS).await?;
    // What each child session handed its parent's flow step (EPC-006 FTR-HANDOVER, step 52;
    // written as 48 on the epic branch).
    apply_additive_migration(pool, MIGRATION_EPC006_HANDOVERS).await?;
    // The top session of a session's tree on its kept numbers (EPC-006 close, step 53).
    apply_additive_migration(pool, MIGRATION_EPC006_SESSION_MEASURES_TREE).await?;
    // The search index of the workspace and the triggers that keep it current (EPC-011
    // FTR-SEARCH, step 54; written as 50 on lane-b).
    apply_additive_migration(pool, MIGRATION_EPC011_SEARCH_INDEX).await?;
    crate::search_db::install(pool).await?;
    // A project's context files (EPC-010 FTR-FILES, step 55; written as 51 on the feature).
    apply_additive_migration(pool, MIGRATION_EPC010_CONTEXT_FILES).await?;
    // One usage record per finished invocation (EPC-013 FTR-USAGE, step 56; written as 55 on
    // the task). A store from before it gets the records of its invocations once.
    let before: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await?;
    apply_additive_migration(pool, MIGRATION_EPC013_USAGE_RECORDS).await?;
    if before < 56 {
        crate::usage_db::backfill_from_invocations(pool).await?;
    }
    // Each usage record's frozen cost and the sessions' own cost limits (EPC-013 FTR-PRICING,
    // step 57).
    apply_additive_migration(pool, MIGRATION_EPC013_PRICING).await?;
    // Replaced, not kept: a store an earlier build took to this step holds an older text.
    (sqlx::query("DROP TRIGGER IF EXISTS usage_records_cost_frozen").execute(pool)).await?;
    sqlx::query(USAGE_COST_FROZEN_TRIGGER).execute(pool).await?;
    // EPC-015's four steps, 58 to 61, follow PRICING's 57. All four are additive and run on every
    // store below the app's number, so a store that already has them is unchanged. METER on
    // Line B takes 62.
    // Asset tries and picture requests (EPC-015 FTR-ASSET, step 58; written as 38 on its feature
    // branch, then 48, 54 and 56 at the `dev` syncs).
    apply_additive_migration(pool, MIGRATION_EPC015_ASSET_WORK).await?;
    // The catalog of collected files and a linked folder's asset rules (EPC-015 FTR-ASSETPATH,
    // step 59; written as 49, then 55 and 57, after ASSET's step).
    apply_additive_migration(pool, MIGRATION_EPC015_ASSET_COLLECTION).await?;
    // The project's optional art direction, one singleton row per workspace (EPC-015 FTR-ART,
    // step 60; written as 50 on its feature branch, after ASSETPATH's 49). It reads no table of
    // another step.
    apply_additive_migration(pool, MIGRATION_EPC015_ART_DIRECTION).await?;
    // Media review: a review comment's asset and its place in it, and the candidate swaps a
    // send-back applies (EPC-015 FTR-MEDIA, step 61; written as 50 on its feature branch). It
    // adds columns to `review_comments` (steps 37 and 50), and its rows name assets of the
    // catalog (59) and tries (58); who uses an asset also reads the art direction (60).
    apply_additive_migration(pool, MIGRATION_EPC015_MEDIA_REVIEW).await?;
    // The plan windows the CLIs of this workspace's runs printed, 60 days of readings and the
    // limits they hit (EPC-013 FTR-METER, step 62, after epic 015's 58-61). It reads no table of
    // those steps.
    apply_additive_migration(pool, MIGRATION_EPC013_PLAN_WINDOWS).await?;
    // The dashboard's folder and trigger of a usage record with their indexes, and the day
    // totals of deleted sessions (EPC-013 FTR-CONSUMPTION, step 63). Nothing is
    // summed ahead: every figure is summed on request.
    apply_additive_migration(pool, MIGRATION_EPC013_USAGE_KEPT).await?;
    // The tokens each source put into an invocation's prompts, one row per part (EPC-021
    // FTR-SEEN, step 64, after CONSUMPTION's 63). It reads no table of another step.
    apply_additive_migration(pool, MIGRATION_EPC021_PROMPT_PARTS).await?;
    // The archive and soft-delete marks of sessions and the project (EPC-018 FTR-RETENTION,
    // step 65, after SEEN's 64).
    apply_additive_migration(pool, MIGRATION_EPC018_RETENTION).await?;
    // The asking agent on a consult's own usage record (EPC-013 FTR-USAGE, step 66; 63 to 65
    // are other lines' steps). One column, read with a fallback to the asker's record.
    apply_additive_migration(pool, MIGRATION_EPC013_CONSULT_ASKER).await?;
    // The plugin host API's own tables: run batches, their runs and proposals, the same for
    // every plugin, and the plugin a trial run was started for (Line C C4, step 67).
    apply_additive_migration(pool, crate::plugin_host_db::MIGRATION_C4_PLUGIN_HOST).await?;

    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {WORKSPACE_SCHEMA_VERSION}"
    )))
    .execute(pool)
    .await?;

    Ok(())
}

async fn apply_additive_migration(
    pool: &SqlitePool,
    migration_sql: &'static str,
) -> Result<(), DaemonError> {
    for stmt in migration_sql
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((before_add, after_add)) = stmt.split_once("ADD COLUMN ")
            && let Some(table_name) = before_add.split_whitespace().last()
            && let Some(col_name) = after_add.split_whitespace().next()
        {
            let present: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")
                    .bind(table_name)
                    .bind(col_name)
                    .fetch_optional(pool)
                    .await?;
            if present.is_none() {
                sqlx::query(stmt).execute(pool).await?;
            }
        } else {
            sqlx::query(stmt).execute(pool).await?;
        }
    }
    Ok(())
}

async fn migrate_node_runs_primary_key(pool: &SqlitePool) -> Result<(), DaemonError> {
    let iteration_pk: Option<i64> = sqlx::query_scalar(
        "SELECT pk FROM pragma_table_info('node_runs') WHERE name = 'iteration'",
    )
    .fetch_optional(pool)
    .await?;

    if iteration_pk != Some(0) {
        return Ok(());
    }

    let mut tx = pool.begin().await?;
    sqlx::query(
        "CREATE TABLE node_runs_v2 (
            run_id TEXT NOT NULL,
            node_id TEXT NOT NULL,
            status TEXT NOT NULL,
            iteration INTEGER NOT NULL,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            quota_json TEXT NOT NULL,
            break_reason_json TEXT,
            outputs_json TEXT NOT NULL,
            log_asset_json TEXT,
            error TEXT,
            PRIMARY KEY (run_id, node_id, iteration)
        )",
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO node_runs_v2 (
            run_id, node_id, status, iteration, input_tokens, output_tokens,
            quota_json, break_reason_json, outputs_json, log_asset_json, error
         )
         SELECT
            run_id, node_id, status, iteration, input_tokens, output_tokens,
            quota_json, break_reason_json, outputs_json, log_asset_json, error
         FROM node_runs",
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query("DROP TABLE node_runs")
        .execute(&mut *tx)
        .await?;
    sqlx::query("ALTER TABLE node_runs_v2 RENAME TO node_runs")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    sqlx::raw_sql(MIGRATION_0009_BUILDER).execute(pool).await?;

    Ok(())
}

#[derive(serde::Deserialize)]
struct SessionFlowRef {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    flow_id: Option<String>,
    #[serde(default)]
    flow_template_id: Option<String>,
}

fn extract_session_flow_ids(raw: &str) -> Option<(String, String, HashSet<String>)> {
    let parsed: SessionFlowRef = serde_json::from_str(raw).ok()?;
    let mut flow_ids = HashSet::new();
    for candidate in [parsed.flow_id, parsed.flow_template_id]
        .into_iter()
        .flatten()
    {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            flow_ids.insert(trimmed.to_owned());
        }
    }
    Some((parsed.id, parsed.title, flow_ids))
}

fn row_to_flow_summary(row: &SqliteRow) -> Result<FlowSummary, DaemonError> {
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("name")?;
    let description: String = row.try_get("description")?;
    let node_count: i64 = row.try_get("node_count")?;
    let edge_count: i64 = row.try_get("edge_count")?;
    let updated_at_ms: i64 = row.try_get("updated_at_ms")?;
    let archived_at_utc_ms: Option<i64> = row.try_get("archived_at_utc_ms")?;

    Ok(FlowSummary {
        id: FlowId::new(id),
        name,
        description,
        node_count: i64_to_u32(node_count),
        edge_count: i64_to_u32(edge_count),
        updated_at_ms: i64_to_u64(updated_at_ms),
        current_version_id: None,
        session_count: None,
        last_run_at_utc_ms: None,
        archived_at_utc_ms,
        deleted_at_utc_ms: None,
    })
}

pub(crate) fn row_to_run_summary(row: &SqliteRow) -> Result<RunSummary, DaemonError> {
    let id: String = row.try_get("id")?;
    let flow_id: String = row.try_get("flow_id")?;
    let status_raw: String = row.try_get("status")?;
    let started_at_ms: i64 = row.try_get("started_at_ms")?;
    let finished_at_ms: Option<i64> = row.try_get("finished_at_ms")?;
    let input_tokens: i64 = row.try_get("input_tokens")?;
    let output_tokens: i64 = row.try_get("output_tokens")?;

    Ok(RunSummary {
        run_id: RunId::new(id),
        flow_id: FlowId::new(flow_id),
        status: run_status_from_str(&status_raw)?,
        started_at_ms: i64_to_u64(started_at_ms),
        finished_at_ms: finished_at_ms.map(i64_to_u64),
        total_tokens: TokenUsage {
            input_tokens: i64_to_u64(input_tokens),
            output_tokens: i64_to_u64(output_tokens),
        },
    })
}

fn timeline_span_kind_to_str(kind: TimelineSpanKind) -> &'static str {
    match kind {
        TimelineSpanKind::Work => "Work",
        TimelineSpanKind::QuestionAnswer => "QuestionAnswer",
        TimelineSpanKind::Retry => "Retry",
        TimelineSpanKind::FallbackModel => "FallbackModel",
        TimelineSpanKind::Stuck => "Stuck",
        TimelineSpanKind::CodeNode => "CodeNode",
        TimelineSpanKind::GateWait => "GateWait",
        TimelineSpanKind::InstructionUpdated => "InstructionUpdated",
        TimelineSpanKind::QueueWait => "QueueWait",
    }
}

pub(crate) fn row_to_node_snapshot(row: &SqliteRow) -> Result<NodeExecutionSnapshot, DaemonError> {
    let node_id: String = row.try_get("node_id")?;
    let status_raw: String = row.try_get("status")?;
    let iteration: i64 = row.try_get("iteration")?;
    let input_tokens: i64 = row.try_get("input_tokens")?;
    let output_tokens: i64 = row.try_get("output_tokens")?;
    let quota_json: String = row.try_get("quota_json")?;
    let break_reason_json: Option<String> = row.try_get("break_reason_json")?;
    let outputs_json: String = row.try_get("outputs_json")?;
    let log_asset_json: Option<String> = row.try_get("log_asset_json")?;
    let error: Option<String> = row.try_get("error")?;
    let composed_prompt_json: Option<String> = row.try_get("composed_prompt_json")?;

    let quota_status: QuotaStatus = serde_json::from_str(&quota_json)?;
    let break_reason: Option<BreakReason> = match break_reason_json {
        Some(raw) => Some(serde_json::from_str(&raw)?),
        None => None,
    };
    let outputs: BTreeMap<PortId, FlowValue> = serde_json::from_str(&outputs_json)?;
    let log_asset: Option<AssetHandle> = match log_asset_json {
        Some(raw) => Some(serde_json::from_str(&raw)?),
        None => None,
    };
    let composed_prompt: Option<ComposedSystemPrompt> = match composed_prompt_json {
        Some(raw) => Some(serde_json::from_str(&raw)?),
        None => None,
    };

    Ok(NodeExecutionSnapshot {
        node_id: NodeId::new(node_id),
        status: node_run_status_from_str(&status_raw)?,
        iteration: i64_to_u32(iteration),
        token_usage: TokenUsage {
            input_tokens: i64_to_u64(input_tokens),
            output_tokens: i64_to_u64(output_tokens),
        },
        quota_status,
        break_reason,
        outputs,
        log_asset,
        error,
        composed_prompt,
    })
}

fn row_to_asset_handle(row: &SqliteRow) -> Result<AssetHandle, DaemonError> {
    let hash: String = row.try_get("hash")?;
    let kind_raw: String = row.try_get("kind")?;
    let mime: String = row.try_get("mime")?;
    let size_bytes: i64 = row.try_get("size_bytes")?;
    let filename: String = row.try_get("filename")?;
    let producer_node: String = row.try_get("producer_node")?;

    Ok(AssetHandle {
        hash: Blake3Hash::new(hash),
        kind: asset_kind_from_str(&kind_raw)?,
        mime,
        size_bytes: i64_to_u64(size_bytes),
        filename,
        producer_node: NodeId::new(producer_node),
    })
}

pub type AssetSavedFuture = Pin<Box<dyn Future<Output = ContractResult<()>> + Send>>;
pub type AssetSavedCallback = Arc<dyn Fn(AssetHandle) -> AssetSavedFuture + Send + Sync>;

/// Session scope attached to [`SessionEvent::ArtifactCreated`] events from [`PersistingAssetStore`].
#[derive(Clone, Debug)]
pub struct ArtifactEventScope {
    pub session_id: SessionId,
    pub run_id: Option<RunId>,
    pub turn_id: TurnId,
    pub card_id: Option<CardId>,
    pub invocation_id: Option<String>,
    pub iteration: u32,
}

pub(crate) const fn artifact_type_for_asset_kind(kind: AssetKind) -> ArtifactType {
    match kind {
        AssetKind::Image => ArtifactType::Image,
        AssetKind::Log => ArtifactType::LogBundle,
        AssetKind::Code => ArtifactType::CodeDiff,
        AssetKind::Text => ArtifactType::Document,
        AssetKind::Video
        | AssetKind::Model3d
        | AssetKind::Binary
        | AssetKind::Audio
        | AssetKind::Font
        | AssetKind::Scene
        | AssetKind::Data => ArtifactType::Attachment,
    }
}

/// [`AssetStore`] wrapper around [`FsAssetStore`] persisting `assets` rows and running `on_saved`.
#[derive(Clone)]
pub struct PersistingAssetStore {
    inner: FsAssetStore,
    db: WorkspaceDb,
    on_saved: Option<AssetSavedCallback>,
    /// The app data folder whose settings hold `cost_limits.artifact_limit_bytes`, read at each
    /// artifact saved; `None`: the 200 MB default.
    limit_from: Option<PathBuf>,
}

impl fmt::Debug for PersistingAssetStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersistingAssetStore")
            .field("inner", &self.inner)
            .field("has_on_saved", &self.on_saved.is_some())
            .finish()
    }
}

impl PersistingAssetStore {
    #[must_use]
    pub fn new(assets_dir: impl AsRef<Path>, db: WorkspaceDb) -> Self {
        Self {
            inner: FsAssetStore::new(assets_dir),
            db,
            on_saved: None,
            limit_from: None,
        }
    }

    #[must_use]
    pub fn without_on_saved(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            db: self.db.clone(),
            on_saved: None,
            limit_from: self.limit_from.clone(),
        }
    }

    /// Reads the artifact size limit from the app settings in `data_dir` (FTR-PRICING).
    #[must_use]
    pub fn with_limit_from(mut self, data_dir: Option<PathBuf>) -> Self {
        self.limit_from = data_dir;
        self
    }

    /// Refuses an artifact over the limit (raw logs are records, not artifacts).
    async fn check_size(&self, size: u64, name: &str, kind: AssetKind) -> ContractResult<()> {
        if kind == AssetKind::Log {
            return Ok(());
        }
        let max = match &self.limit_from {
            Some(dir) => (crate::settings::read_user_settings(dir).await.ok())
                .and_then(|s| s.cost_limits)
                .map_or(flow_contracts::DEFAULT_ARTIFACT_LIMIT_BYTES, |l| {
                    l.artifact_limit_bytes
                }),
            None => flow_contracts::DEFAULT_ARTIFACT_LIMIT_BYTES,
        };
        if size <= max {
            return Ok(());
        }
        let mb = |bytes: u64| bytes.div_ceil(1024 * 1024);
        Err(ContractError::InvalidInput(format!(
            "'{name}' is {} MB, over the {} MB artifact limit in Settings.",
            mb(size),
            mb(max)
        )))
    }

    #[must_use]
    pub fn with_on_saved<F, Fut>(mut self, on_saved: F) -> Self
    where
        F: Fn(AssetHandle) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ContractResult<()>> + Send + 'static,
    {
        self.on_saved = Some(Arc::new(move |handle| Box::pin(on_saved(handle))));
        self
    }

    /// Publishes [`SessionEvent::ArtifactCreated`] to [`WorkspaceEventStore`] whenever an asset saves.
    /// Sealed raw log blobs ([`AssetKind::Log`]) are excluded so invocation log sealing never emits
    /// spurious artifact events.
    #[must_use]
    pub fn with_artifact_events(self, scope: ArtifactEventScope) -> Self {
        let events = Arc::clone(self.db.event_store());
        self.with_on_saved(move |h| {
            let (events, s) = (Arc::clone(&events), scope.clone());
            async move {
                if h.kind == flow_contracts::AssetKind::Log {
                    return Ok(());
                }
                let artifact = ArtifactRecord {
                    id: generate_prefixed_ulid("art"),
                    session_id: s.session_id.clone(),
                    turn_id: s.turn_id.clone(),
                    card_id: s.card_id.clone(),
                    chat_id: None,
                    invocation_id: s.invocation_id.clone(),
                    producer: h.producer_node.as_str().to_owned(),
                    iteration: s.iteration,
                    name: h.filename.clone(),
                    relative_path: format!("assets/{}", h.filename),
                    artifact_type: artifact_type_for_asset_kind(h.kind),
                    mime: h.mime,
                    blake3_hash: h.hash,
                    size_bytes: h.size_bytes,
                    created_at_utc_ms: now_utc_ms(),
                };
                let mut ev = NewEvent::session(
                    s.session_id,
                    s.run_id,
                    SessionEvent::ArtifactCreated { artifact },
                )
                .with_turn(s.turn_id)
                .with_node(h.producer_node);
                if let Some(c) = s.card_id {
                    ev = ev.with_card(c);
                }
                if let Some(inv) = s.invocation_id {
                    ev = ev.with_invocation(inv);
                }
                events.append(ev).await.map(|_| ())
            }
        })
    }

    async fn persist_saved(&self, handle: AssetHandle) -> ContractResult<AssetHandle> {
        self.db
            .insert_asset(&handle)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        if let Some(on_saved) = &self.on_saved {
            on_saved(handle.clone()).await?;
        }
        Ok(handle)
    }

    #[must_use]
    pub fn inner(&self) -> &FsAssetStore {
        &self.inner
    }
}

#[async_trait]
impl AssetStore for PersistingAssetStore {
    async fn put_file(
        &self,
        path: &Path,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        let size = tokio::fs::metadata(path).await?.len();
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.check_size(size, &name, kind).await?;
        self.persist_saved(self.inner.put_file(path, kind, mime, producer).await?)
            .await
    }

    async fn put_file_bounded(
        &self,
        source_path: &Path,
        max_bytes: u64,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        self.persist_saved(
            self.inner
                .put_file_bounded(source_path, max_bytes, kind, mime, producer)
                .await?,
        )
        .await
    }

    async fn put_bytes(
        &self,
        bytes: &[u8],
        filename: &str,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.check_size(size, filename, kind).await?;
        self.persist_saved(
            self.inner
                .put_bytes(bytes, filename, kind, mime, producer)
                .await?,
        )
        .await
    }

    async fn open_read(&self, hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
        self.inner.open_read(hash).await
    }

    fn blob_path(&self, hash: &Blake3Hash) -> ContractResult<PathBuf> {
        self.inner.blob_path(hash)
    }

    async fn materialize(&self, hash: &Blake3Hash, dest_path: &Path) -> ContractResult<()> {
        self.inner.materialize(hash, dest_path).await
    }
}

/// Metadata read from a workspace SQLite snapshot without mutating the database.
#[derive(Clone, Debug, Default)]
pub(crate) struct WorkspaceSnapshotMeta {
    pub schema_version: u32,
    pub counts: BackupContentCounts,
    pub checkpoints: Vec<serde_json::Value>,
}

fn utf8_dest(dest: &Path) -> Result<String, DaemonError> {
    dest.to_str()
        .map(str::to_owned)
        .ok_or_else(|| DaemonError::BadRequest(format!("non-UTF-8 path '{}'", dest.display())))
}

/// Writes a WAL-safe standalone SQLite snapshot from `pool` into `dest` (`0600`).
pub(crate) async fn vacuum_into_path(pool: &SqlitePool, dest: &Path) -> Result<(), DaemonError> {
    sqlx::query("VACUUM INTO ?1")
        .bind(utf8_dest(dest)?)
        .execute(pool)
        .await?;
    storage_compat::make_file_private(dest)?;
    Ok(())
}

/// Takes a WAL-safe SQLite snapshot of `source` into `dest` (`0600`).
pub(crate) async fn snapshot_sqlite_file(source: &Path, dest: &Path) -> Result<(), DaemonError> {
    let opts = SqliteConnectOptions::new()
        .filename(source)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(BUSY_TIMEOUT_SECS));
    let mut conn = SqliteConnection::connect_with(&opts).await?;
    let res = sqlx::query("VACUUM INTO ?1")
        .bind(utf8_dest(dest)?)
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;
    res?;
    storage_compat::make_file_private(dest)?;
    Ok(())
}

/// Opens `db_path` read-only to read schema version, counts, and checkpoint summaries.
pub(crate) async fn read_workspace_snapshot_meta(
    db_path: &Path,
) -> Result<WorkspaceSnapshotMeta, DaemonError> {
    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .read_only(true)
        .busy_timeout(Duration::from_secs(BUSY_TIMEOUT_SECS));
    let mut conn = SqliteConnection::connect_with(&opts).await?;
    let out = async {
        let raw_v: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut conn).await?;
        let schema_version = u32::try_from(raw_v)
            .map_err(|_| DaemonError::Database(format!("invalid schema version {raw_v}")))?;
        let tables: HashSet<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
                .fetch_all(&mut conn)
                .await?
                .into_iter()
                .collect();
        let mut c = [0_u32; 5];
        for (slot, (tbl, sql)) in c.iter_mut().zip([
            ("sessions", "SELECT COUNT(*) FROM sessions"),
            ("runs", "SELECT COUNT(*) FROM runs"),
            ("agent_profiles", "SELECT COUNT(*) FROM agent_profiles"),
            ("project_specs", "SELECT COUNT(*) FROM project_specs"),
            ("assets", "SELECT COUNT(*) FROM assets"),
        ]) {
            if tables.contains(tbl) {
                *slot = i64_to_u32(sqlx::query_scalar(sql).fetch_one(&mut conn).await?);
            }
        }
        let mut cards: u32 = 0;
        if tables.contains("sessions") {
            for raw in sqlx::query_scalar::<_, String>("SELECT session_json FROM sessions")
                .fetch_all(&mut conn)
                .await?
            {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
                    && let Some(a) = v.get("cards").and_then(serde_json::Value::as_array)
                {
                    cards = cards.saturating_add(usize_to_u32(a.len()));
                }
            }
        }
        let mut checkpoints = Vec::new();
        if tables.contains("session_checkpoints") {
            let sql = "SELECT session_id, turn_id, card_id, attempt, state, updated_at_utc_ms \
                       FROM session_checkpoints ORDER BY updated_at_utc_ms, session_id, turn_id, card_id, attempt";
            for r in sqlx::query(sql).fetch_all(&mut conn).await? {
                checkpoints.push(serde_json::json!({
                    "session_id": r.try_get::<String, _>(0)?, "turn_id": r.try_get::<String, _>(1)?,
                    "card_id": r.try_get::<String, _>(2)?, "attempt": r.try_get::<i64, _>(3)?,
                    "state": r.try_get::<String, _>(4)?, "updated_at_utc_ms": r.try_get::<i64, _>(5)?,
                }));
            }
        }
        Ok::<_, DaemonError>(WorkspaceSnapshotMeta {
            schema_version,
            counts: BackupContentCounts {
                sessions: c[0], runs: c[1], cards, agents: c[2], documents: c[3], assets: c[4],
            },
            checkpoints,
        })
    }
    .await;
    let _ = conn.close().await;
    out
}

/// A second connection to the store at `path` holding its write lock (`BEGIN IMMEDIATE`) until
/// it runs `COMMIT`: a writer outside the pool, for tests of what waits for it.
#[cfg(test)]
pub(crate) async fn hold_store_write_lock(
    path: &Path,
) -> Result<sqlx::SqliteConnection, sqlx::Error> {
    use sqlx::ConnectOptions as _;
    let mut conn = SqliteConnectOptions::new().filename(path).connect().await?;
    sqlx::query("BEGIN IMMEDIATE").execute(&mut conn).await?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        FlowNode, NodeKind, NodePosition, WorkspacePaths, default_ports_for_kind,
    };
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn enum_str_round_trips() -> Result<(), DaemonError> {
        for status in [
            RunStatus::Queued,
            RunStatus::Running,
            RunStatus::Succeeded,
            RunStatus::Failed,
            RunStatus::Cancelled,
            RunStatus::Interrupted,
        ] {
            assert_eq!(run_status_from_str(run_status_to_str(status))?, status);
        }

        for status in [
            NodeRunStatus::Pending,
            NodeRunStatus::Running,
            NodeRunStatus::Succeeded,
            NodeRunStatus::Skipped,
            NodeRunStatus::Failed,
            NodeRunStatus::Cancelled,
            NodeRunStatus::RolledBack,
        ] {
            assert_eq!(
                node_run_status_from_str(node_run_status_to_str(status))?,
                status
            );
        }

        for kind in AssetKind::ALL {
            assert_eq!(asset_kind_from_str(asset_kind_to_str(kind))?, kind);
        }
        assert_eq!(asset_kind_from_str("Hologram")?, AssetKind::Binary);

        Ok(())
    }

    #[tokio::test]
    async fn wal_schema_and_persisting_asset_store_work() -> Result<(), Box<dyn std::error::Error>>
    {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_paths = WorkspacePaths::of(ws_tmp.path());
        let ws_db = WorkspaceDb::connect(&ws_paths.store_db).await?;

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(db.pool())
            .await?;
        assert_eq!(journal_mode.to_lowercase(), "wal");

        let ws_journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(ws_journal_mode.to_lowercase(), "wal");

        let (inputs, outputs) = default_ports_for_kind(&NodeKind::Input {
            value: FlowValue::Text("hello".to_owned()),
        });
        let graph = FlowGraph {
            id: FlowId::from("flow-db-test"),
            name: "DB Test".to_owned(),
            description: "Persisted flow".to_owned(),
            nodes: vec![FlowNode {
                id: NodeId::from("in_1"),
                label: "Input".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::Input {
                    value: FlowValue::Text("hello".to_owned()),
                },
                inputs,
                outputs,
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };

        let summary = db.upsert_flow_with_hash(&graph, "hash_v1").await?;
        assert_eq!(summary.node_count, 1);
        assert_eq!(db.list_flows().await?.len(), 1);
        assert_eq!(db.get_flow(&graph.id).await?, Some(graph.clone()));

        let store = PersistingAssetStore::new(&ws_paths.assets, ws_db.clone());
        let handle = store
            .put_bytes(
                b"hello cas",
                "note.txt",
                AssetKind::Text,
                "text/plain",
                &NodeId::from("in_1"),
            )
            .await?;
        let fetched = ws_db.get_asset_metadata(&handle.hash).await?;
        assert_eq!(fetched, Some(handle));

        // A bounded put writes its row as `put_file` does; a refused one writes none.
        let file = ws_tmp.path().join("hero.png");
        tokio::fs::write(&file, b"bounded bytes").await?;
        let node = NodeId::from("in_1");
        let kept = store
            .put_file_bounded(&file, 13, AssetKind::Image, "image/png", &node)
            .await?;
        assert_eq!(ws_db.get_asset_metadata(&kept.hash).await?, Some(kept));
        tokio::fs::write(&file, b"bounded bytes, now longer").await?;
        let refused = store
            .put_file_bounded(&file, 13, AssetKind::Image, "image/png", &node)
            .await;
        assert!(refused.is_err());
        let longer = Blake3Hash::new(
            blake3::hash(b"bounded bytes, now longer")
                .to_hex()
                .to_string(),
        );
        assert_eq!(ws_db.get_asset_metadata(&longer).await?, None);

        Ok(())
    }

    #[tokio::test]
    async fn migrates_legacy_node_runs_in_place_and_keeps_each_iteration()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        if let Some(parent) = store_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Simulate a workspace store created before FND-40: old `(run_id, node_id)` PK and no `events` table.
        let legacy_pool = connect_wal_pool(&store_path, 1, None).await?;
        sqlx::raw_sql(
            "CREATE TABLE runs (
                id TEXT PRIMARY KEY,
                flow_id TEXT NOT NULL,
                flow_snapshot_json TEXT NOT NULL,
                status TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                finished_at_ms INTEGER,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                error TEXT
             );
             CREATE TABLE node_runs (
                run_id TEXT NOT NULL,
                node_id TEXT NOT NULL,
                status TEXT NOT NULL,
                iteration INTEGER NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                quota_json TEXT NOT NULL,
                break_reason_json TEXT,
                outputs_json TEXT NOT NULL,
                log_asset_json TEXT,
                error TEXT,
                PRIMARY KEY (run_id, node_id)
             );
             INSERT INTO runs VALUES ('run-legacy', 'flow-1', '{}', 'Succeeded', 100, 200, 50, 25, NULL);
             INSERT INTO node_runs VALUES ('run-legacy', 'worker', 'Succeeded', 1, 50, 25, '\"Healthy\"', NULL, '{\"out\":{\"Text\":\"iter1\"}}', NULL, NULL);",
        )
        .execute(&legacy_pool)
        .await?;
        legacy_pool.close().await;

        let ws_db = WorkspaceDb::connect(&store_path).await?;
        let events_table_present: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'events'",
        )
        .fetch_one(ws_db.pool())
        .await?;
        assert_eq!(events_table_present, 1);

        let run_id = RunId::from("run-legacy");
        ws_db
            .upsert_node_run(
                &run_id,
                &NodeExecutionSnapshot {
                    node_id: NodeId::from("worker"),
                    status: NodeRunStatus::Succeeded,
                    iteration: 2,
                    token_usage: TokenUsage {
                        input_tokens: 70,
                        output_tokens: 35,
                    },
                    quota_status: QuotaStatus::Healthy,
                    break_reason: None,
                    outputs: BTreeMap::from([(
                        PortId::from("out"),
                        FlowValue::Text("iter2".to_owned()),
                    )]),
                    log_asset: None,
                    error: None,
                    composed_prompt: None,
                },
            )
            .await?;

        let stored_iters: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT iteration, input_tokens FROM node_runs WHERE run_id = 'run-legacy' AND node_id = 'worker' ORDER BY iteration ASC",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert_eq!(stored_iters, vec![(1, 50), (2, 70)]);

        let details = ws_db
            .get_run_details(&run_id)
            .await?
            .ok_or("missing run-legacy details")?;
        assert_eq!(details.nodes.len(), 1);
        assert_eq!(details.nodes[0].iteration, 2);
        assert_eq!(
            details.nodes[0].token_usage,
            TokenUsage {
                input_tokens: 120,
                output_tokens: 60,
            }
        );
        assert_eq!(
            details.nodes[0].outputs.get(&PortId::from("out")),
            Some(&FlowValue::Text("iter2".to_owned()))
        );

        Ok(())
    }

    #[tokio::test]
    async fn fail_orphaned_runs_keeps_run_non_terminal_when_event_append_fails_and_retries()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        let flow = FlowGraph {
            id: FlowId::from("flw-orphan-retry"),
            name: "Retry".to_owned(),
            description: String::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            ui_meta: None,
        };
        let run_id = RunId::from("run-orphan-retry");
        ws_db
            .insert_run(&run_id, &flow, RunStatus::Running, 100)
            .await?;

        sqlx::query("CREATE TRIGGER block_events BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'disk full'); END")
            .execute(ws_db.pool())
            .await?;
        assert!(
            ws_db
                .fail_orphaned_runs(&HashSet::new(), "daemon stopped")
                .await
                .is_err()
        );
        let status: String = sqlx::query_scalar("SELECT status FROM runs WHERE id = ?1")
            .bind(run_id.as_str())
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(
            status, "Running",
            "run must remain non-terminal when event append fails"
        );

        sqlx::query("DROP TRIGGER block_events")
            .execute(ws_db.pool())
            .await?;
        let failed = ws_db
            .fail_orphaned_runs(&HashSet::new(), "daemon stopped")
            .await?;
        assert_eq!(failed, vec![run_id.clone()]);
        let status_after: String = sqlx::query_scalar("SELECT status FROM runs WHERE id = ?1")
            .bind(run_id.as_str())
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(status_after, "Failed");
        let events = ws_db
            .event_store()
            .replay(
                &flow_contracts::EventFilter {
                    session_id: None,
                    run_id: Some(run_id),
                },
                0,
                10,
            )
            .await?;
        assert_eq!(events.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn plan_window_tables_are_workspace_records_and_refuse_a_share_over_100()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        let tables = "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
            AND name IN ('plan_windows', 'plan_readings', 'provider_limit_events')";
        let in_store: i64 = sqlx::query_scalar(tables).fetch_one(ws_db.pool()).await?;
        let in_app: i64 = sqlx::query_scalar(tables).fetch_one(db.pool()).await?;
        assert_eq!(
            (in_store, in_app),
            (3, 0),
            "HC8: plan windows are workspace records"
        );
        let reading = "INSERT INTO plan_readings \
            (harness_id, window_key, label, used_percent, read_at_utc_ms, source) \
            VALUES ('ClaudeCode', '5h', '5-hour', ?, 1, 'stream')";
        sqlx::query(reading)
            .bind(42.5)
            .execute(ws_db.pool())
            .await?;
        assert!(
            sqlx::query(reading)
                .bind(120.0)
                .execute(ws_db.pool())
                .await
                .is_err()
        );
        let pruned_by_time: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM pragma_index_info('idx_plan_readings_read_at') WHERE name = 'read_at_utc_ms'",
        )
        .fetch_optional(ws_db.pool())
        .await?;
        assert_eq!(pruned_by_time, Some(1));
        Ok(())
    }

    #[tokio::test]
    async fn custom_programs_migration_is_workspace_only_and_idempotent()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;

        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_paths = WorkspacePaths::of(ws_tmp.path());
        let ws_db = WorkspaceDb::connect(&ws_paths.store_db).await?;

        // Reconnect both stores to verify idempotent migrations.
        drop(db);
        drop(ws_db);
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&ws_paths.store_db).await?;

        let daemon_invocations: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'invocations'",
        )
        .fetch_one(db.pool())
        .await?;
        assert_eq!(
            daemon_invocations, 0,
            "HC8: invocations telemetry belongs only in WorkspaceDb"
        );

        let ws_invocations: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'invocations'",
        )
        .fetch_one(ws_db.pool())
        .await?;
        assert_eq!(ws_invocations, 1);

        let daemon_col: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM pragma_table_info('agent_profiles') WHERE name = 'library_item_id'",
        )
        .fetch_optional(db.pool())
        .await?;
        assert_eq!(daemon_col, Some(1));

        let ws_col: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM pragma_table_info('agent_profiles') WHERE name = 'library_item_id'",
        )
        .fetch_optional(ws_db.pool())
        .await?;
        assert_eq!(ws_col, Some(1));

        let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(user_version, WORKSPACE_SCHEMA_VERSION);
        Ok(())
    }

    #[tokio::test]
    async fn limit_events_persist_across_reopen() -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::query(
            "INSERT INTO limit_events (id, harness_id, why, reset_at_utc_ms, next_try_at_utc_ms,
             tries, active, created_at_utc_ms, updated_at_utc_ms)
             VALUES ('lim_1', 'Codex', 'quota', 500, 400, 2, 1, 100, 200)",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let reopened = WorkspaceDb::connect(&store_path).await?;
        let row: (String, String, Option<i64>, i64, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT harness_id, why, reset_at_utc_ms, next_try_at_utc_ms, tries, active,
             created_at_utc_ms, updated_at_utc_ms FROM limit_events WHERE id = 'lim_1'",
        )
        .fetch_one(reopened.pool())
        .await?;
        assert_eq!(
            row,
            (
                "Codex".to_owned(),
                "quota".to_owned(),
                Some(500),
                400,
                2,
                1,
                100,
                200
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn workspace_migration_creates_project_agent_overrides_and_bumps_version()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;

        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(version, WORKSPACE_SCHEMA_VERSION);

        let table_present: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'project_agent_overrides'",
        )
        .fetch_one(ws_db.pool())
        .await?;
        assert_eq!(table_present, 1);

        let index_present: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_project_agent_overrides_agent_id'",
        )
        .fetch_one(ws_db.pool())
        .await?;
        assert_eq!(index_present, 1);

        // Re-running migrations on an already-migrated DB must stay idempotent.
        run_workspace_migrations(ws_db.pool()).await?;

        sqlx::query(
            "INSERT INTO project_agent_overrides (scope_key, agent_id, override_json, revision, updated_at_utc_ms)
             VALUES ('__all__', NULL, '{}', 1, 1000)",
        )
        .execute(ws_db.pool())
        .await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_agent_overrides")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(count, 1);

        let docs_col: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM pragma_table_info('project_spec_versions') WHERE name = 'documents_json'",
        )
        .fetch_optional(ws_db.pool())
        .await?;
        assert_eq!(docs_col, Some(1));

        for col in ["spec_id", "spec_version"] {
            let present: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM pragma_table_info('sessions') WHERE name = ?1")
                    .bind(col)
                    .fetch_optional(ws_db.pool())
                    .await?;
            assert_eq!(present, Some(1), "missing sessions.{col}");
        }

        Ok(())
    }

    #[tokio::test]
    async fn session_launch_migration_keeps_legacy_rows_and_indexes_prior_launches()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        if let Some(parent) = store_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        // A store written before launch snapshots: sessions rows hold only `session_json`.
        let legacy_pool = connect_wal_pool(&store_path, 1, None).await?;
        sqlx::raw_sql(MIGRATION_0004_WORKSPACE_STORE)
            .execute(&legacy_pool)
            .await?;
        sqlx::query(
            "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
             VALUES ('ses_old', 'Running', '{\"project_id\":\"prj_1\",\"flow_id\":\"flow_a\"}', 10, 20)",
        )
        .execute(&legacy_pool)
        .await?;
        legacy_pool.close().await;

        let ws_db = WorkspaceDb::connect(&store_path).await?;
        let row: (String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT session_json, project_id, flow_id, launch_snapshot_json
             FROM sessions WHERE id = 'ses_old'",
        )
        .fetch_one(ws_db.pool())
        .await?;
        assert_eq!(
            row,
            (
                r#"{"project_id":"prj_1","flow_id":"flow_a"}"#.to_owned(),
                Some("prj_1".to_owned()),
                Some("flow_a".to_owned()),
                None
            )
        );
        let index_columns: Vec<(String, i64)> = sqlx::query_as(
            "SELECT name, desc FROM pragma_index_xinfo('idx_sessions_project_flow_created')
             WHERE key = 1 ORDER BY seqno",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert_eq!(
            index_columns,
            vec![
                ("project_id".to_owned(), 0),
                ("flow_id".to_owned(), 0),
                ("created_at_utc_ms".to_owned(), 1)
            ]
        );
        // Opening again re-runs the additive migration without touching the row.
        run_workspace_migrations(ws_db.pool()).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(count, 1);
        Ok(())
    }

    #[tokio::test]
    async fn session_checkpoints_are_keyed_by_session_turn_card_and_attempt()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        let checkpoint: flow_contracts::SessionCheckpoint = serde_json::from_str(
            r#"{"session_id":"ses_1","turn_id":"trn_1","card_id":"crd_1","attempt":1,
                "state":"succeeded","output_validation":[],"updated_at_utc_ms":9}"#,
        )?;
        let json = serde_json::to_string(&checkpoint)?;
        // (card, attempt, expected insert result): a whole-step unit uses card_id ''.
        for (card_id, attempt, inserted) in [
            ("crd_1", 1, true),
            ("crd_1", 2, true),
            ("", 1, true),
            ("crd_1", 1, false),
            ("", 1, false),
        ] {
            let result = sqlx::query(
                "INSERT INTO session_checkpoints (session_id, turn_id, card_id, attempt, state,
                 checkpoint_json, updated_at_utc_ms) VALUES ('ses_1', 'trn_1', ?1, ?2, 'succeeded', ?3, 9)",
            )
            .bind(card_id)
            .bind(attempt)
            .bind(&json)
            .execute(ws_db.pool())
            .await;
            assert_eq!(result.is_ok(), inserted, "{card_id} attempt {attempt}");
        }
        let stored: String = sqlx::query_scalar(
            "SELECT checkpoint_json FROM session_checkpoints
             WHERE session_id = 'ses_1' AND turn_id = 'trn_1' AND card_id = 'crd_1' AND attempt = 1",
        )
        .fetch_one(ws_db.pool())
        .await?;
        assert_eq!(
            serde_json::from_str::<flow_contracts::SessionCheckpoint>(&stored)?,
            checkpoint
        );
        // Re-running the migrations keeps the rows.
        run_workspace_migrations(ws_db.pool()).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_checkpoints")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(count, 3);
        Ok(())
    }

    #[tokio::test]
    async fn session_gate_decisions_are_append_only_and_one_per_version()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        let pool = ws_db.pool();
        sqlx::query(
            "INSERT INTO session_gates (gate_id, session_id, kind, version, gate_json,
             updated_at_utc_ms) VALUES ('gat_1', 'ses_1', 'select_items', 1, '{}', 9)",
        )
        .execute(pool)
        .await?;
        sqlx::query("UPDATE session_gates SET version = 2, is_open = 0 WHERE gate_id = 'gat_1'")
            .execute(pool)
            .await?;
        // (statement, expected to succeed): one decision per gate version, never changed.
        for (sql, ok) in [
            (
                "INSERT INTO session_gate_decisions VALUES ('gat_1', 'ses_1', 1, '{}', 9)",
                true,
            ),
            (
                "INSERT INTO session_gate_decisions VALUES ('gat_1', 'ses_1', 1, '{}', 10)",
                false,
            ),
            (
                "INSERT INTO session_gate_decisions VALUES ('gat_1', 'ses_1', 0, '{}', 10)",
                false,
            ),
            (
                "UPDATE session_gate_decisions SET decision_json = '[]'",
                false,
            ),
            ("DELETE FROM session_gate_decisions", false),
        ] {
            assert_eq!(sqlx::query(sql).execute(pool).await.is_ok(), ok, "{sql}");
        }
        // Re-running the migrations keeps the rows and the guards.
        run_workspace_migrations(pool).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_gate_decisions")
            .fetch_one(pool)
            .await?;
        assert_eq!(count, 1);
        assert!(
            sqlx::query("DELETE FROM session_gate_decisions")
                .execute(pool)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn cut_runs_keep_what_resume_needs_once_per_attempt()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        let pool = ws_db.pool();
        // (statement, expected to succeed): one row per run, node and attempt from 1.
        for (sql, ok) in [
            (
                "INSERT INTO cut_runs VALUES ('ses_1', 'run_1', 'n1', 1, 'cli-7', 'abc', 'pause', 9)",
                true,
            ),
            (
                "INSERT INTO cut_runs VALUES ('ses_1', 'run_1', 'n1', 1, NULL, NULL, 'user_stop', 10)",
                false,
            ),
            (
                "INSERT INTO cut_runs VALUES ('ses_1', 'run_1', 'n1', 0, NULL, NULL, 'pause', 10)",
                false,
            ),
            (
                "INSERT INTO cut_runs VALUES ('ses_1', 'run_1', 'n1', 2, NULL, NULL, 'user_stop', 10)",
                true,
            ),
        ] {
            assert_eq!(sqlx::query(sql).execute(pool).await.is_ok(), ok, "{sql}");
        }
        run_workspace_migrations(pool).await?;
        let row: (Option<String>, Option<String>, String) = sqlx::query_as(
            "SELECT cli_session_id, patch_asset_hash, cut_reason FROM cut_runs
             WHERE session_id = 'ses_1' AND attempt = 1",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(
            row,
            (
                Some("cli-7".to_owned()),
                Some("abc".to_owned()),
                "pause".to_owned()
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn recovery_notices_keep_one_notice_per_session() -> Result<(), Box<dyn std::error::Error>>
    {
        let ws_tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        let pool = ws_db.pool();
        // (statement, expected to succeed): one notice per session, a 0/1 triggers flag.
        for (sql, ok) in [
            (
                r#"INSERT INTO recovery_notices VALUES ('ses_1', '{"reason":"restart"}', 9, 1, NULL)"#,
                true,
            ),
            (
                r#"INSERT INTO recovery_notices VALUES ('ses_1', '{"reason":"user"}', 10, 0, NULL)"#,
                false,
            ),
            (
                r#"INSERT INTO recovery_notices VALUES ('ses_2', '{"reason":"restart"}', 10, 2, NULL)"#,
                false,
            ),
        ] {
            assert_eq!(sqlx::query(sql).execute(pool).await.is_ok(), ok, "{sql}");
        }
        run_workspace_migrations(pool).await?;
        let row: (String, i64, i64) = sqlx::query_as(
            "SELECT pause_reason_json, stopped_at_utc_ms, triggers_suspended
             FROM recovery_notices WHERE resolved_at_utc_ms IS NULL",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(row, (r#"{"reason":"restart"}"#.to_owned(), 9, 1));
        Ok(())
    }

    #[tokio::test]
    async fn trigger_runs_keep_one_firing_per_key_across_restarts()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let store_db = WorkspacePaths::of(ws_tmp.path()).store_db;
        let run_1 = "INSERT INTO trigger_runs VALUES ('trg_1', 'slot-1', 'started', 'ses_1', NULL, 9, '{}')";
        {
            let ws_db = WorkspaceDb::connect(&store_db).await?;
            // (statement, expected to succeed): local kinds only, a ceiling of at least 1,
            // one firing per trigger and key.
            for (sql, ok) in [
                (
                    "INSERT INTO triggers VALUES ('trg_1', 'prj_1', 'Nightly', 1, 'schedule', 3, '{}', 1, 1)",
                    true,
                ),
                (
                    "INSERT INTO triggers VALUES ('trg_2', 'prj_1', 'Mail', 1, 'webhook', 3, '{}', 1, 1)",
                    false,
                ),
                (
                    "INSERT INTO triggers VALUES ('trg_3', 'prj_1', 'Unbounded', 1, 'local_call', 0, '{}', 1, 1)",
                    false,
                ),
                (run_1, true),
                (
                    "INSERT INTO trigger_runs VALUES ('trg_1', 'slot-2', 'missed', NULL, 'missed 2', 10, NULL)",
                    true,
                ),
                (
                    "INSERT INTO trigger_runs VALUES ('trg_1', 'slot-3', 'skipped_duplicate', NULL, NULL, 11, NULL)",
                    false,
                ),
            ] {
                assert_eq!(
                    sqlx::query(sql).execute(ws_db.pool()).await.is_ok(),
                    ok,
                    "{sql}"
                );
            }
            ws_db.pool().close().await;
        }
        let ws_db = WorkspaceDb::connect(&store_db).await?;
        assert!(sqlx::query(run_1).execute(ws_db.pool()).await.is_err());
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM trigger_runs")
            .fetch_one(ws_db.pool())
            .await?;
        assert_eq!(count, 2);
        Ok(())
    }

    #[tokio::test]
    async fn tool_calls_table_lives_only_in_the_workspace_store()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        run_workspace_migrations(ws_db.pool()).await?;

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'tool_calls'",
        )
        .fetch_one(db.pool())
        .await?;
        assert_eq!(in_state_db, 0, "HC8: tool calls belong only in WorkspaceDb");

        let columns: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info('tool_calls') ORDER BY cid")
                .fetch_all(ws_db.pool())
                .await?;
        assert_eq!(
            columns,
            [
                "id",
                "invocation_id",
                "seq",
                "tool",
                "args_json",
                "result_preview",
                "result_blob_hash",
                "is_error",
                "started_at_utc_ms",
                "duration_ms",
                "args_blob_hash",
                "args_size_bytes",
                "result_size_bytes",
                "consult_invocation_id",
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn card_run_intervals_live_only_in_the_workspace_store_with_their_indexes()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        run_workspace_migrations(ws_db.pool()).await?;
        // Idempotent: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(ws_db.pool()).await?;

        let count = "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%card_run_intervals%'";
        let in_state_db: i64 = sqlx::query_scalar(count).fetch_one(db.pool()).await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: work intervals belong only in WorkspaceDb"
        );
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE name LIKE '%card_run_intervals%' ORDER BY name",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert_eq!(
            names,
            [
                "card_run_intervals",
                "idx_card_run_intervals_card",
                "idx_card_run_intervals_done",
                "idx_card_run_intervals_run",
                "idx_card_run_intervals_session",
            ]
        );

        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('card_run_intervals') ORDER BY cid",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert_eq!(
            columns,
            [
                "id",
                "session_id",
                "card_id",
                "run_id",
                "card_size",
                "harness_id",
                "model",
                "started_at_utc_ms",
                "ended_at_utc_ms",
                "input_tokens",
                "output_tokens",
                "cache_read_tokens",
                "usage_missing",
                "project_id",
                "flow_id",
                "agent_id",
                "card_done",
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_33_upgrades_with_card_file_views() -> Result<(), Box<dyn std::error::Error>>
    {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql("DROP TABLE card_file_views; PRAGMA user_version = 33")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        // Idempotent: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!(version, WORKSPACE_SCHEMA_VERSION);
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE name LIKE '%card_file_views%' ORDER BY name",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(
            names,
            [
                "card_file_views",
                "idx_card_file_views_session",
                "sqlite_autoindex_card_file_views_1",
            ]
        );
        let columns: Vec<(String, i64)> = sqlx::query_as(
            "SELECT name, pk FROM pragma_table_info('card_file_views') ORDER BY cid",
        )
        .fetch_all(upgraded.pool())
        .await?;
        let expected = [
            ("session_id", 0),
            ("card_id", 1),
            ("folder_id", 2),
            ("path", 3),
            ("patch_hash", 0),
            ("viewed_at_utc_ms", 0),
        ]
        .map(|(name, pk)| (name.to_owned(), pk));
        assert_eq!(columns, expected);
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_34_upgrades_with_review_comments() -> Result<(), Box<dyn std::error::Error>>
    {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql("DROP TABLE review_comments; PRAGMA user_version = 34")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        // Idempotent: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%review_comments%'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: review_comments belong only in WorkspaceDb"
        );
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE name LIKE '%review_comments%' ORDER BY name",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(
            names,
            [
                "idx_review_comments_asset_id",
                "idx_review_comments_session_card_state",
                "idx_review_comments_step",
                "review_comments",
                "sqlite_autoindex_review_comments_1",
            ]
        );
        let columns: Vec<(String, i64)> = sqlx::query_as(
            "SELECT name, pk FROM pragma_table_info('review_comments') ORDER BY cid",
        )
        .fetch_all(upgraded.pool())
        .await?;
        let expected = [
            ("id", 1),
            ("session_id", 0),
            ("card_id", 0),
            ("folder_id", 0),
            ("commit_sha", 0),
            ("path", 0),
            ("side", 0),
            ("start_line", 0),
            ("end_line", 0),
            ("line_text", 0),
            ("body", 0),
            ("state", 0),
            ("developer_answer", 0),
            ("anchor_status", 0),
            ("created_at_ms", 0),
            ("updated_at_ms", 0),
            ("turn_id", 0),
            ("round", 0),
            ("asset_id", 0),
            ("media_anchor_json", 0),
        ]
        .map(|(name, pk)| (name.to_owned(), pk));
        assert_eq!(columns, expected);
        Ok(())
    }

    /// A store at 38 gets `user_questions` (unique per session and dedup key, two indexes) and
    /// no table of decisions; a second pass changes nothing.
    #[tokio::test]
    async fn a_store_at_38_upgrades_with_user_questions() -> Result<(), Box<dyn std::error::Error>>
    {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql("DROP TABLE user_questions; PRAGMA user_version = 38")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE name LIKE '%question%' OR name LIKE '%agent_decision%'
             ORDER BY name",
        )
        .fetch_all(upgraded.pool())
        .await?;
        let expected = [
            "idx_user_questions_session_answered",
            "idx_user_questions_session_card",
            "sqlite_autoindex_user_questions_1",
            "sqlite_autoindex_user_questions_2",
            "user_questions",
        ];
        assert_eq!(names, expected);
        let unique: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_index_info('sqlite_autoindex_user_questions_2') ORDER BY seqno",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(unique, ["session_id", "dedup_key"]);
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_39_upgrades_with_attention_indexes()
    -> Result<(), Box<dyn std::error::Error>> {
        let ws_tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP INDEX idx_events_kind_seq;
             DROP INDEX idx_sessions_waiting_updated;
             DROP INDEX idx_session_gates_open;
             DROP INDEX idx_trigger_runs_outcome_fired;
             PRAGMA user_version = 39",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name IN (
                'idx_events_kind_seq', 'idx_sessions_waiting_updated',
                'idx_session_gates_open', 'idx_trigger_runs_outcome_fired'
             ) ORDER BY name",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(
            names,
            [
                "idx_events_kind_seq",
                "idx_session_gates_open",
                "idx_sessions_waiting_updated",
                "idx_trigger_runs_outcome_fired",
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_35_upgrades_with_test_results() -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql("DROP TABLE test_results; DROP TABLE test_runs; PRAGMA user_version = 35")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%test_run%' OR name LIKE '%test_result%'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: test_runs and test_results belong only in WorkspaceDb"
        );
        let junit_col: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM pragma_table_info('project_linked_folders') WHERE name = 'junit_report_path'",
        )
        .fetch_optional(upgraded.pool())
        .await?;
        assert_eq!(junit_col, Some(1));
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE name LIKE '%test_run%' OR name LIKE '%test_result%' ORDER BY name",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(
            names,
            [
                "idx_test_results_run",
                "idx_test_runs_session_card_iter",
                "idx_test_runs_session_recorded",
                "sqlite_autoindex_test_results_1",
                "sqlite_autoindex_test_runs_1",
                "test_results",
                "test_runs",
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_36_upgrades_with_folder_preview() -> Result<(), Box<dyn std::error::Error>>
    {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "ALTER TABLE project_linked_folders DROP COLUMN preview_command;
             ALTER TABLE project_linked_folders DROP COLUMN preview_path;
             ALTER TABLE project_linked_folders DROP COLUMN proposed_preview_command;
             ALTER TABLE project_linked_folders DROP COLUMN preview_command_read_at_utc_ms;
             ALTER TABLE project_linked_folders DROP COLUMN preview_first_start_warned_at_utc_ms;
             INSERT INTO project_linked_folders
                 (id, path, label, is_primary_output, access, git_branch, description)
                 VALUES ('fld_legacy', '/tmp/ws', 'Root', 1, 'ReadWrite', 'main', '');
             PRAGMA user_version = 36",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'project_linked_folders'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: project_linked_folders preview columns belong only in WorkspaceDb"
        );

        let expected_cols = [
            "preview_command",
            "preview_path",
            "proposed_preview_command",
            "preview_command_read_at_utc_ms",
            "preview_first_start_warned_at_utc_ms",
        ];
        for col in expected_cols {
            let present: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM pragma_table_info('project_linked_folders') WHERE name = ?1",
            )
            .bind(col)
            .fetch_optional(upgraded.pool())
            .await?;
            assert_eq!(
                present,
                Some(1),
                "missing project_linked_folders.{col} in store.db"
            );
            let in_daemon_cols: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pragma_table_info('project_linked_folders') WHERE name = ?1",
            )
            .bind(col)
            .fetch_one(daemon_db.pool())
            .await?;
            assert_eq!(in_daemon_cols, 0, "unexpected {col} in state.db");
        }

        type PreviewCols = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<i64>,
        );
        let legacy_vals: PreviewCols = sqlx::query_as(
            "SELECT preview_command, preview_path, proposed_preview_command,
                    preview_command_read_at_utc_ms, preview_first_start_warned_at_utc_ms
             FROM project_linked_folders WHERE id = 'fld_legacy'",
        )
        .fetch_one(upgraded.pool())
        .await?;
        assert_eq!(legacy_vals, (None, None, None, None, None));
        Ok(())
    }

    #[tokio::test]
    async fn invocation_trace_columns_and_usage_live_in_the_workspace_store()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        run_workspace_migrations(ws_db.pool()).await?;
        run_workspace_migrations(ws_db.pool()).await?;

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'invocation_usage'",
        )
        .fetch_one(db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: invocation records belong only in WorkspaceDb"
        );

        let tables = [
            (
                "invocations",
                &[
                    "session_id",
                    "turn_id",
                    "card_id",
                    "node_id",
                    "parent_invocation_id",
                    "conversation_id",
                    "agent_snapshot_json",
                    "prompt_parts_json",
                    "first_output_at_utc_ms",
                    "cli_session_id",
                    "reasoning_text",
                    "start_ref",
                    "output_validation_json",
                    "error_class",
                    "agent_definition_snapshot_json",
                    "prompt_records_json",
                    "prompt_blob_hash",
                    "prompt_size_bytes",
                    "reasoning_blob_hash",
                    "reasoning_size_bytes",
                    "output_blob_hash",
                    "output_size_bytes",
                    "log_size_bytes",
                ][..],
            ),
            (
                "invocation_usage",
                &[
                    "invocation_id",
                    "model",
                    "input_tokens",
                    "output_tokens",
                    "cached_input_tokens",
                    "cache_write_tokens",
                    "reasoning_tokens",
                    "cost_usd",
                ][..],
            ),
        ];
        for (table, expected) in tables {
            let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
                .bind(table)
                .fetch_all(ws_db.pool())
                .await?;
            for col in expected {
                assert!(columns.iter().any(|c| c == col), "missing {table}.{col}");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn conversations_and_agent_messages_live_in_the_workspace_store()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;
        run_workspace_migrations(ws_db.pool()).await?;
        run_workspace_migrations(ws_db.pool()).await?;

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'
             AND name IN ('conversations', 'agent_messages')",
        )
        .fetch_one(db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: consultation transcripts belong only in WorkspaceDb"
        );

        let tables: [(&str, &[&str]); 2] = [
            (
                "conversations",
                &[
                    "id",
                    "run_id",
                    "talk_line_id",
                    "step_id",
                    "from_node",
                    "to_node",
                    "max_messages",
                    "used",
                ],
            ),
            (
                "agent_messages",
                &[
                    "id",
                    "conversation_id",
                    "thread_id",
                    "sender",
                    "recipient",
                    "kind",
                    "content",
                    "invocation_id",
                ],
            ),
        ];
        for (table, expected) in tables {
            let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
                .bind(table)
                .fetch_all(ws_db.pool())
                .await?;
            for col in expected {
                assert!(columns.iter().any(|c| c == col), "missing {table}.{col}");
            }
            assert!(
                !columns.iter().any(|c| c == "closed_at"),
                "{table} has no closed_at"
            );
        }

        sqlx::query(
            "INSERT INTO conversations (id, run_id, talk_line_id, from_node, to_node,
             max_messages, used, created_at_utc_ms) VALUES ('talk_1', 'r', 't', 'a', 'b', 2, 2, 0)",
        )
        .execute(ws_db.pool())
        .await?;
        let over = sqlx::query("UPDATE conversations SET used = used + 1 WHERE id = 'talk_1'")
            .execute(ws_db.pool())
            .await;
        assert!(over.is_err(), "used may never pass max_messages");
        sqlx::query(
            "INSERT INTO agent_messages (id, conversation_id, thread_id, sender, recipient, kind,
             content, invocation_id, created_at_utc_ms)
             VALUES ('m1', 'talk_1', 'conv_1', 'a', 'b', 'question', 'Is it ready?', 'inv_1', 0)",
        )
        .execute(ws_db.pool())
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_43_gains_the_replay_key_columns() -> Result<(), Box<dyn std::error::Error>>
    {
        use flow_contracts::{RunKeyScope, SessionId, TurnId};

        let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        // A store as schema 43 left it, with a node recorded before run keys existed.
        sqlx::raw_sql(
            "DROP INDEX idx_node_runs_run_key;
             ALTER TABLE node_runs DROP COLUMN handoff_hash;
             ALTER TABLE node_runs DROP COLUMN run_key;
             INSERT INTO node_runs (run_id, node_id, status, iteration, quota_json, outputs_json)
             VALUES ('run_old', 'writer', 'succeeded', 1, '{}', '{}');
             PRAGMA user_version = 43",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        // Idempotent: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!(version, WORKSPACE_SCHEMA_VERSION);
        let old: (Option<String>, Option<String>) =
            sqlx::query_as("SELECT run_key, handoff_hash FROM node_runs WHERE run_id = 'run_old'")
                .fetch_one(upgraded.pool())
                .await?;
        assert_eq!(
            old,
            (None, None),
            "an earlier row has no key and is never reused"
        );

        // The rows of a unit's work are read by the bounds of its scope, whatever run wrote them.
        let scope = |turn: &str| RunKeyScope {
            session_id: SessionId::new("ses_1"),
            round: 1,
            turn_id: TurnId::new(turn),
            card_id: None,
            revision: std::num::NonZeroU32::MIN,
        };
        let node = flow_contracts::NodeId::from("writer");
        for (run, turn) in [
            ("run_a", "trn_build"),
            ("run_b", "trn_build"),
            ("run_c", "trn_b"),
        ] {
            sqlx::query(
                "INSERT INTO node_runs (run_id, node_id, status, iteration, quota_json,
                    outputs_json, run_key, handoff_hash)
                 VALUES (?1, 'writer', 'succeeded', 1, '{}', '{}', ?2, 'h1')",
            )
            .bind(run)
            .bind(scope(turn).node_key(&node, 1).to_string())
            .execute(upgraded.pool())
            .await?;
        }
        let (from, before) = scope("trn_build").key_range();
        let runs: Vec<String> = sqlx::query_scalar(
            "SELECT run_id FROM node_runs WHERE run_key >= ?1 AND run_key < ?2 ORDER BY run_id",
        )
        .bind(from)
        .bind(before)
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(runs, ["run_a", "run_b"]);

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE sql LIKE '%run_key%' OR name = 'node_runs'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: run keys live only in the workspace store"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_44_gains_the_session_rounds_table() -> Result<(), Box<dyn std::error::Error>>
    {
        // `apply_additive_migration` splits on `;`, so no comment may hold one.
        let commented = MIGRATION_EPC006_SESSION_ROUNDS.lines();
        assert!(
            commented
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );

        let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql("DROP TABLE session_rounds; PRAGMA user_version = 44")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        // Twice: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!(version, WORKSPACE_SCHEMA_VERSION);
        let key: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('session_rounds') WHERE pk > 0 ORDER BY pk",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(key, ["session_id", "number"]);
        let insert = "INSERT INTO session_rounds (session_id, number, started_at_utc_ms)
                      VALUES ('ses_1', 1, 10)";
        sqlx::query(insert).execute(upgraded.pool()).await?;
        assert!(sqlx::query(insert).execute(upgraded.pool()).await.is_err());

        let in_state_db: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name = 'session_rounds'")
                .fetch_one(daemon_db.pool())
                .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: rounds live only in the workspace store"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_50_gains_the_child_session_columns_and_one_child_per_work()
    -> Result<(), Box<dyn std::error::Error>> {
        let commented = MIGRATION_EPC006_CHILD_SESSIONS.lines();
        assert!(
            commented
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );
        let columns = [
            "parent_session_id",
            "top_session_id",
            "parent_run_key",
            "parent_attempt",
            "depth",
            "session_path_json",
        ];
        let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP INDEX idx_sessions_parent_run_key; DROP INDEX idx_sessions_top_session;
             ALTER TABLE sessions DROP COLUMN parent_session_id;
             ALTER TABLE sessions DROP COLUMN top_session_id;
             ALTER TABLE sessions DROP COLUMN parent_run_key;
             ALTER TABLE sessions DROP COLUMN parent_attempt;
             ALTER TABLE sessions DROP COLUMN depth;
             ALTER TABLE sessions DROP COLUMN session_path_json; PRAGMA user_version = 50",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        run_workspace_migrations(upgraded.pool()).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        let nullable: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('sessions') WHERE \"notnull\" = 0 \
             AND cid >= (SELECT cid FROM pragma_table_info('sessions') \
                         WHERE name = 'parent_session_id') ORDER BY cid",
        )
        .fetch_all(pool)
        .await?;
        assert_eq!(nullable, columns);
        let (foreign_keys, flow_uses, indexes): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM pragma_foreign_key_list('sessions')), \
                    (SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%flow_uses%'), \
                    (SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN \
                        ('idx_sessions_parent_run_key', 'idx_sessions_top_session'))",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!((foreign_keys, flow_uses, indexes), (0, 0, 2));
        // (session, parent, attempt, stored): many top sessions, one child per work and attempt.
        for (id, parent, attempt, stored) in [
            ("ses_a", None, None, true),
            ("ses_b", None, None, true),
            ("ses_c1", Some("ses_a"), Some(1), true),
            ("ses_c2", Some("ses_a"), Some(1), false),
            ("ses_c3", Some("ses_a"), Some(2), true),
            ("ses_c4", Some("ses_b"), Some(1), true),
        ] {
            let insert = sqlx::query(
                "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, \
                 updated_at_utc_ms, parent_session_id, top_session_id, parent_run_key, \
                 parent_attempt, depth) VALUES (?1, 'Running', '{}', 1, 1, ?2, ?2, 'k', ?3, 1)",
            )
            .bind(id)
            .bind(parent)
            .bind(attempt)
            .execute(pool)
            .await;
            assert_eq!(insert.is_ok(), stored, "{id}");
        }
        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE sql LIKE '%parent_session_id%'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: child sessions live only in the workspace store"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_51_gains_the_handovers_table_keyed_by_child()
    -> Result<(), Box<dyn std::error::Error>> {
        let commented = MIGRATION_EPC006_HANDOVERS.lines();
        assert!(
            commented
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );
        let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql("DROP TABLE handovers; PRAGMA user_version = 51")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        // Twice: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        let key: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('handovers') WHERE pk > 0 ORDER BY pk",
        )
        .fetch_all(pool)
        .await?;
        assert_eq!(key, ["child_session_id"]);
        let step: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_index_info('idx_handovers_parent_step') ORDER BY seqno",
        )
        .fetch_all(pool)
        .await?;
        assert_eq!(
            step,
            [
                "parent_session_id",
                "parent_round",
                "parent_node_id",
                "parent_iteration"
            ]
        );
        let unique: i64 = sqlx::query_scalar(
            "SELECT \"unique\" FROM pragma_index_list('handovers')
             WHERE name = 'idx_handovers_parent_step'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(unique, 0, "each loop pass of a step keeps its own handover");
        let in_state_db: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%handovers%'")
                .fetch_one(daemon_db.pool())
                .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: handovers live only in the workspace store"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_49_gains_the_change_sets_table() -> Result<(), Box<dyn std::error::Error>> {
        // `apply_additive_migration` splits on `;`, so no comment may hold one.
        let commented = MIGRATION_EPC006_CHANGE_SETS.lines();
        assert!(
            commented
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );

        let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE change_sets; DROP INDEX idx_review_comments_step;
             ALTER TABLE review_comments DROP COLUMN turn_id;
             ALTER TABLE review_comments DROP COLUMN round; PRAGMA user_version = 49",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let schema = "SELECT type || ' ' || name || ' ' || COALESCE(sql, '') FROM sqlite_master
                      ORDER BY name";
        let once: Vec<String> = sqlx::query_scalar(schema)
            .fetch_all(upgraded.pool())
            .await?;
        // A second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let twice: Vec<String> = sqlx::query_scalar(schema)
            .fetch_all(upgraded.pool())
            .await?;
        assert_eq!(once, twice);
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!(version, WORKSPACE_SCHEMA_VERSION);
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE name IN
                ('idx_change_sets_turn', 'idx_review_comments_step') ORDER BY name",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(
            indexes,
            ["idx_change_sets_turn", "idx_review_comments_step"]
        );
        let added: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('review_comments')
             WHERE name IN ('turn_id', 'round') ORDER BY cid",
        )
        .fetch_all(upgraded.pool())
        .await?;
        assert_eq!(added, ["turn_id", "round"]);
        let insert = |id: &'static str| {
            sqlx::query(
                "INSERT INTO change_sets (id, session_id, turn_id, round, attempt, folder_id,
                    head_sha, recorded_at_utc_ms, record_json)
                 VALUES (?1, 'ses_1', 'trn_build', 1, 1, 'fld_1', 'b2', 10, '{}')",
            )
            .bind(id)
        };
        insert("chs_1").execute(upgraded.pool()).await?;
        // The same head of the same folder is one change set.
        assert!(insert("chs_2").execute(upgraded.pool()).await.is_err());

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%change_sets%'
                OR name = 'idx_review_comments_step'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: change sets live only in the workspace store"
        );
        Ok(())
    }

    /// The tables and their columns in order, by name: a store's shape without the SQL text.
    async fn store_shape(pool: &SqlitePool) -> Result<Vec<String>, DaemonError> {
        let names: Vec<(String, String)> = sqlx::query_as(
            "SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .fetch_all(pool)
        .await?;
        let mut shape = Vec::new();
        for (kind, name) in names {
            let columns: Vec<String> =
                sqlx::query_scalar("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
                    .bind(&name)
                    .fetch_all(pool)
                    .await?;
            shape.push(format!("{kind} {name} ({})", columns.join(", ")));
        }
        Ok(shape)
    }

    #[tokio::test]
    async fn a_store_at_49_from_dev_upgrades_through_the_epic_006_steps()
    -> Result<(), Box<dyn std::error::Error>> {
        let (fresh_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let fresh = WorkspaceDb::connect(&WorkspacePaths::of(fresh_tmp.path()).store_db).await?;
        let want = store_shape(fresh.pool()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        // The store as `dev` leaves it at step 49 (RESULTS 47, PREVIEW 48, PROJECTDASH 49): no
        // change sets (50), no child sessions (51), no handovers (52), no tree on the kept
        // numbers (53), and none of epic 015's columns on the review comments (61); with rows of
        // its own.
        sqlx::raw_sql(
            "DROP TABLE handovers;
             ALTER TABLE session_measures DROP COLUMN top_session_id;
             DROP INDEX idx_sessions_parent_run_key; DROP INDEX idx_sessions_top_session;
             ALTER TABLE sessions DROP COLUMN parent_session_id;
             ALTER TABLE sessions DROP COLUMN top_session_id;
             ALTER TABLE sessions DROP COLUMN parent_run_key;
             ALTER TABLE sessions DROP COLUMN parent_attempt;
             ALTER TABLE sessions DROP COLUMN depth;
             ALTER TABLE sessions DROP COLUMN session_path_json;
             ALTER TABLE sessions DROP COLUMN archived_at_utc_ms;
             ALTER TABLE sessions DROP COLUMN deleted_at_utc_ms;
             ALTER TABLE workspace_project DROP COLUMN archived_at_utc_ms;
             DROP TABLE change_sets; DROP INDEX idx_review_comments_step;
             ALTER TABLE review_comments DROP COLUMN turn_id;
             ALTER TABLE review_comments DROP COLUMN round;
             DROP INDEX idx_review_comments_asset_id;
             ALTER TABLE review_comments DROP COLUMN asset_id;
             ALTER TABLE review_comments DROP COLUMN media_anchor_json;
             INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
                 VALUES ('ses_dev', 'Completed', '{}', 1, 2);
             INSERT INTO session_measures (session_id, name, from_pin, value_kind, unit, flow_id,
                 flow_version_id, trigger_id, value, ended_at_utc_ms)
                 VALUES ('ses_dev', 'succeeded', 0, 'number', NULL, 'flw_a', NULL, NULL, 1.0, 2);
             INSERT INTO project_tiles (id, project_id, title, source_json, mode, position)
                 VALUES ('tile_1', 'prj_1', 'Tokens', '{}', 'sum', 0);
             PRAGMA user_version = 49",
        )
        .execute(ws_db.pool())
        .await?;
        let at_49 = store_shape(ws_db.pool()).await?;
        assert!(
            at_49
                .iter()
                .all(|t| !t.contains("handovers") && !t.contains("change_sets"))
        );
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        // The same shape as a new store, and a second pass changes nothing.
        assert_eq!(store_shape(pool).await?, want);
        run_workspace_migrations(pool).await?;
        assert_eq!(store_shape(pool).await?, want);
        // `dev`'s rows are read as they were; the session is a top session.
        let session: (String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT status, parent_session_id, top_session_id FROM sessions")
                .fetch_one(pool)
                .await?;
        assert_eq!(session, ("Completed".to_owned(), None, None));
        let kept: (String, f64) = sqlx::query_as(
            "SELECT session_id, value FROM session_measures WHERE name = 'succeeded'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(kept, ("ses_dev".to_owned(), 1.0));
        let tiles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_tiles")
            .fetch_one(pool)
            .await?;
        assert_eq!(tiles, 1);
        Ok(())
    }

    /// The rows a store at step 56 holds in its own tables, one line each.
    async fn rows_of_dev(pool: &SqlitePool) -> Result<Vec<String>, DaemonError> {
        Ok(sqlx::query_scalar(
            "SELECT 'session ' || id || ' ' || COALESCE(top_session_id, '-') FROM sessions
             UNION ALL SELECT 'folder ' || id || ' ' || junit_report_path || ' ' || preview_command
                 FROM project_linked_folders
             UNION ALL SELECT 'handover ' || child_session_id || ' ' || deterministic_note
                 FROM handovers
             UNION ALL SELECT 'measure ' || session_id || ' ' || top_session_id || ' ' || value
                 FROM session_measures
             UNION ALL SELECT 'context ' || id || ' ' || filename || ' ' || text_body
                 FROM context_files
             UNION ALL SELECT 'usage ' || invocation_id || ' ' || COALESCE(input_tokens, 'null')
                 || ' ' || COALESCE(output_tokens, 'null') FROM usage_records
             UNION ALL SELECT 'comment ' || id || ' ' || card_id || ' ' || COALESCE(turn_id, '-')
                 || ' ' || body FROM review_comments
             ORDER BY 1",
        )
        .fetch_all(pool)
        .await?)
    }

    /// PRICING's step 57 (frozen costs, a session's cost limit), then EPC-015's steps (58 asset
    /// work, 59 asset collection, 60 art direction, 61 media review) on a store at 56, the step
    /// before them, with rows of its own (a usage count nobody reported stays NULL, a step's
    /// comment keeps its round): the store takes the new tables, columns and trigger, keeps every
    /// row, ends in the shape of a new store, and a second pass changes nothing.
    #[tokio::test]
    async fn a_store_at_56_takes_the_pricing_and_epic_015_steps_and_keeps_its_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        let (fresh_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let fresh = WorkspaceDb::connect(&WorkspacePaths::of(fresh_tmp.path()).store_db).await?;
        let want = store_shape(fresh.pool()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE usage_kept;
             DROP INDEX idx_usage_records_folder; DROP INDEX idx_usage_records_trigger;
             ALTER TABLE usage_records DROP COLUMN folder_id;
             ALTER TABLE usage_records DROP COLUMN trigger_id;
             DROP TRIGGER usage_records_cost_frozen; DROP TABLE session_cost_limits;
             ALTER TABLE usage_records DROP COLUMN cost_usd;
             ALTER TABLE usage_records DROP COLUMN cost_source;
             ALTER TABLE usage_records DROP COLUMN price_date;
             ALTER TABLE usage_records DROP COLUMN billing_class;
             ALTER TABLE usage_records DROP COLUMN used_library_tool;
             ALTER TABLE usage_records DROP COLUMN cost_partial;
             ALTER TABLE usage_records DROP COLUMN asker_agent_id;
             DROP TABLE asset_tries; DROP TABLE picture_requests; DROP TABLE asset_catalog;
             ALTER TABLE project_linked_folders DROP COLUMN asset_rules_json;
             DROP TABLE art_direction; DROP TABLE pending_candidate_swaps;
             DROP INDEX idx_review_comments_asset_id;
             ALTER TABLE review_comments DROP COLUMN media_anchor_json;
             ALTER TABLE review_comments DROP COLUMN asset_id;
             INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
                 VALUES ('ses_top', 'Completed', '{}', 1, 2);
             INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms,
                 parent_session_id, top_session_id, parent_run_key, parent_attempt, depth)
                 VALUES ('ses_kid', 'Completed', '{}', 1, 2, 'ses_top', 'ses_top', 'k', 1, 1);
             INSERT INTO handovers (child_session_id, parent_session_id, top_session_id,
                 parent_node_id, parent_round, parent_iteration, attempt, flow_id, status,
                 values_json, deliveries_json, assets_json, deterministic_note, open_items_json,
                 created_at_utc_ms)
                 VALUES ('ses_kid', 'ses_top', 'ses_top', 'sub', 1, 1, 1, 'flw_kid', 'Completed',
                 '{}', '[]', '[]', 'Done.', '[]', 2);
             INSERT INTO session_measures (session_id, name, value_kind, value, ended_at_utc_ms,
                 top_session_id) VALUES ('ses_kid', 'tokens', 'number', 12.0, 2, 'ses_top');
             INSERT INTO project_linked_folders (id, path, label, is_primary_output, access,
                 description, junit_report_path, preview_command)
                 VALUES ('fld_app', '/w/app', 'app', 1, 'ReadWrite', '', 'out/junit.xml', 'serve');
             INSERT INTO context_files (id, filename, file_type, source_json, blake3, size_bytes,
                 text_size, created_at_utc_ms, updated_at_utc_ms, text_body)
                 VALUES ('ctx_1', 'brief.md', 'markdown', '{}', 'h', 5, 5, 1, 2, 'Brief');
             INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, input_tokens,
                 started_at_utc_ms) VALUES ('inv_1', 'run_1', 'n', 'agt_x', 12, 1);
             INSERT INTO review_comments (id, session_id, card_id, turn_id, round, folder_id,
                 commit_sha, path, side, start_line, end_line, line_text, body, state,
                 anchor_status, created_at_ms, updated_at_ms)
                 VALUES ('cmt_step', 'ses_top', '', 'trn_1', 2, 'fld_app', 'abc', 'a.rs', 'New',
                 1, 1, 'fn a() {}', 'Name it', 'Open', 'Anchored', 1, 2);
             PRAGMA user_version = 56",
        )
        .execute(ws_db.pool())
        .await?;
        let at_56 = store_shape(ws_db.pool()).await?;
        let steps_57_to_61 = [
            "usage_records_cost_frozen",
            "session_cost_limits",
            "asset_tries",
            "picture_requests",
            "asset_catalog",
            "asset_rules_json",
            "art_direction",
            "pending_candidate_swaps",
            "idx_review_comments_asset_id",
        ];
        assert!(
            at_56
                .iter()
                .all(|t| steps_57_to_61.iter().all(|n| !t.contains(n))),
            "{at_56:?}"
        );
        // Step 57's money columns are on usage_records (other tables have a `cost_usd` of their own).
        let usage = (at_56.iter())
            .find(|t| t.starts_with("table usage_records "))
            .ok_or("no usage_records at 56")?;
        let money = [
            "cost_usd",
            "cost_source",
            "price_date",
            "billing_class",
            "used_library_tool",
            "cost_partial",
        ];
        assert!(money.iter().all(|c| !usage.contains(c)), "{usage}");
        let comments = (at_56.iter())
            .find(|t| t.starts_with("table review_comments "))
            .ok_or("no review_comments at 56")?;
        assert!(
            !comments.contains("asset_id") && !comments.contains("media_anchor_json"),
            "{comments}"
        );
        let rows = rows_of_dev(ws_db.pool()).await?;
        assert_eq!(rows.len(), 8);
        assert!(
            rows.contains(&"comment cmt_step  trn_1 Name it".to_owned()),
            "{rows:?}"
        );
        assert!(rows.contains(&"usage inv_1 12 null".to_owned()), "{rows:?}");
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        // Step 57: the usage row has no cost yet, and no session has a cost limit.
        let priced: (Option<f64>, Option<String>, i64, i64, i64) = sqlx::query_as(
            "SELECT cost_usd, cost_source, used_library_tool, cost_partial,
                    (SELECT COUNT(*) FROM session_cost_limits)
             FROM usage_records WHERE invocation_id = 'inv_1'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(priced, (None, None, 0, 0, 0));
        let (asset_rows, rules): (i64, Option<String>) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM asset_tries) + (SELECT COUNT(*) FROM picture_requests)
                    + (SELECT COUNT(*) FROM asset_catalog),
                    (SELECT asset_rules_json FROM project_linked_folders WHERE id = 'fld_app')",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!((asset_rows, rules), (0, None));
        let (art_rows, swaps, comment_media): (i64, i64, Option<String>) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM art_direction),
                    (SELECT COUNT(*) FROM pending_candidate_swaps),
                    (SELECT COALESCE(asset_id, media_anchor_json) FROM review_comments
                         WHERE id = 'cmt_step')",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!((art_rows, swaps, comment_media), (0, 0, None));
        // A second pass over the upgraded store changes nothing.
        run_workspace_migrations(pool).await?;
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        Ok(())
    }

    /// METER's step 62 on a store at 61, the last step of epic 015, with rows of its own: the
    /// store takes the plan window tables and their indexes, keeps every row, ends in the shape
    /// of a new store with no reading or hit made up, and a second pass changes nothing.
    #[tokio::test]
    async fn a_store_at_61_takes_the_plan_window_step_and_keeps_its_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            MIGRATION_EPC013_PLAN_WINDOWS
                .lines()
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );
        let (fresh_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let fresh = WorkspaceDb::connect(&WorkspacePaths::of(fresh_tmp.path()).store_db).await?;
        let want = store_shape(fresh.pool()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE usage_kept;
             DROP INDEX idx_usage_records_folder; DROP INDEX idx_usage_records_trigger;
             ALTER TABLE usage_records DROP COLUMN folder_id;
             ALTER TABLE usage_records DROP COLUMN trigger_id;
             ALTER TABLE usage_records DROP COLUMN asker_agent_id;
             DROP TABLE plan_windows; DROP TABLE plan_readings; DROP TABLE provider_limit_events;
             INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
                 VALUES ('ses_top', 'Completed', '{}', 1, 2);
             INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, input_tokens,
                 started_at_utc_ms) VALUES ('inv_1', 'run_1', 'n', 'agt_x', 12, 1);
             PRAGMA user_version = 61",
        )
        .execute(ws_db.pool())
        .await?;
        let at_61 = store_shape(ws_db.pool()).await?;
        assert!(
            at_61
                .iter()
                .all(|t| !t.contains("plan_") && !t.contains("provider_limit_events")),
            "{at_61:?}"
        );
        let rows = rows_of_dev(ws_db.pool()).await?;
        assert!(rows.contains(&"usage inv_1 12 null".to_owned()), "{rows:?}");
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        let made_up: i64 = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM plan_windows) + (SELECT COUNT(*) FROM plan_readings)
                    + (SELECT COUNT(*) FROM provider_limit_events)",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(made_up, 0);
        // A second pass over the upgraded store changes nothing.
        run_workspace_migrations(pool).await?;
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        Ok(())
    }

    /// CONSUMPTION's step 63 on a store at 62 with a usage record: the record gains a NULL
    /// folder and trigger (shown as Shared work), their indexes and `usage_kept` are
    /// made, no table of running totals is, and a second pass changes nothing.
    #[tokio::test]
    async fn a_store_at_62_takes_the_dashboard_step_and_sums_nothing_ahead()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            MIGRATION_EPC013_USAGE_KEPT
                .lines()
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );
        let (fresh_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let fresh = WorkspaceDb::connect(&WorkspacePaths::of(fresh_tmp.path()).store_db).await?;
        let want = store_shape(fresh.pool()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE usage_kept;
             DROP INDEX idx_usage_records_folder; DROP INDEX idx_usage_records_trigger;
             ALTER TABLE usage_records DROP COLUMN folder_id;
             ALTER TABLE usage_records DROP COLUMN trigger_id;
             ALTER TABLE usage_records DROP COLUMN asker_agent_id;
             INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, input_tokens,
                 started_at_utc_ms) VALUES ('inv_1', 'run_1', 'n', 'agt_x', 12, 1);
             PRAGMA user_version = 62",
        )
        .execute(ws_db.pool())
        .await?;
        let rows = rows_of_dev(ws_db.pool()).await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        let (folder, trigger, kept): (Option<String>, Option<String>, i64) = sqlx::query_as(
            "SELECT folder_id, trigger_id, (SELECT COUNT(*) FROM usage_kept)
             FROM usage_records WHERE invocation_id = 'inv_1'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!((folder, trigger, kept), (None, None, 0));
        // HC8 and acceptance 3: no running totals or cached sums beside usage_records.
        let sums: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'
             AND (name LIKE '%total%' OR name LIKE '%sum%' OR name LIKE '%rollup%')",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(sums, 0);
        run_workspace_migrations(pool).await?;
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        Ok(())
    }

    /// SEEN's step 64 on a store at 63 with rows of its own (SEEN review 11): the store takes
    /// `prompt_parts` and its indexes, keeps every row (also the usage kept of a deleted
    /// session), ends in the shape of a new store, and a second pass changes nothing.
    #[tokio::test]
    async fn a_store_at_63_takes_the_prompt_parts_step_and_keeps_its_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            MIGRATION_EPC021_PROMPT_PARTS
                .lines()
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );
        let (fresh_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let fresh = WorkspaceDb::connect(&WorkspacePaths::of(fresh_tmp.path()).store_db).await?;
        let want = store_shape(fresh.pool()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE prompt_parts;
             INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, input_tokens,
                 started_at_utc_ms) VALUES ('inv_1', 'run_1', 'n', 'agt_x', 12, 1);
             PRAGMA user_version = 63",
        )
        .execute(ws_db.pool())
        .await?;
        let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_kept")
            .fetch_one(ws_db.pool())
            .await?;
        let rows = rows_of_dev(ws_db.pool()).await?;
        assert!(
            rows.iter().any(|r| r.starts_with("usage inv_1")),
            "{rows:?}"
        );
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        let after: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM usage_kept), (SELECT COUNT(*) FROM prompt_parts)",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(after, (kept, 0));
        run_workspace_migrations(pool).await?;
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_66_takes_the_plugin_host_step_and_keeps_its_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        let migration = crate::plugin_host_db::MIGRATION_C4_PLUGIN_HOST;
        assert!(!migration.contains("--"));
        let (fresh_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let fresh = WorkspaceDb::connect(&WorkspacePaths::of(fresh_tmp.path()).store_db).await?;
        let want = store_shape(fresh.pool()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE plugin_run_batches;
             DROP TABLE plugin_batch_runs;
             DROP TABLE plugin_proposals;
             ALTER TABLE trial_runs DROP COLUMN plugin_json;
             INSERT INTO trial_runs (run_id, agent_id, brief) VALUES ('run_1', 'agt_x', 'Hi.');
             PRAGMA user_version = 66",
        )
        .execute(ws_db.pool())
        .await?;
        let rows = rows_of_dev(ws_db.pool()).await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        let pool = upgraded.pool();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));
        assert_eq!(store_shape(pool).await?, want);
        assert_eq!(rows_of_dev(pool).await?, rows);
        let kept: (String, Option<String>) =
            sqlx::query_as("SELECT brief, plugin_json FROM trial_runs WHERE run_id = 'run_1'")
                .fetch_one(pool)
                .await?;
        assert_eq!(kept, ("Hi.".to_owned(), None));
        // The host's tables are shared by every plugin: none is named after one.
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'plugin%' ORDER BY name",
        )
        .fetch_all(pool)
        .await?;
        assert_eq!(
            tables,
            [
                "plugin_batch_runs",
                "plugin_proposals",
                "plugin_run_batches"
            ]
        );
        run_workspace_migrations(pool).await?;
        assert_eq!(store_shape(pool).await?, want);
        Ok(())
    }

    #[tokio::test]
    async fn a_store_at_60_upgrades_with_media_review() -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            MIGRATION_EPC015_MEDIA_REVIEW
                .lines()
                .filter(|l| l.trim_start().starts_with("--"))
                .all(|l| !l.contains(';'))
        );

        let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
        let daemon_db = DaemonDb::connect(data_tmp.path()).await?;
        let store_path = WorkspacePaths::of(ws_tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        sqlx::raw_sql(
            "DROP TABLE pending_candidate_swaps;
             DROP INDEX idx_review_comments_asset_id;
             ALTER TABLE review_comments DROP COLUMN media_anchor_json;
             ALTER TABLE review_comments DROP COLUMN asset_id;
             INSERT INTO review_comments (
                 id, session_id, card_id, folder_id, commit_sha, path, side,
                 start_line, end_line, line_text, body, state, anchor_status,
                 created_at_ms, updated_at_ms
             ) VALUES (
                 'cmt_old', 'ses_1', 'crd_1', 'fld_1', 'abc', 'src/lib.rs', 'New',
                 1, 1, 'fn f() {}', 'Old line comment', 'Draft', 'Anchored', 10, 10
             );
             PRAGMA user_version = 60",
        )
        .execute(ws_db.pool())
        .await?;
        ws_db.pool().close().await;
        drop(ws_db);

        let upgraded = WorkspaceDb::connect(&store_path).await?;
        // Idempotent: a second pass over an upgraded store changes nothing.
        run_workspace_migrations(upgraded.pool()).await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(upgraded.pool())
            .await?;
        assert_eq!((version, WORKSPACE_SCHEMA_VERSION), (67, 67));

        let old: (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT asset_id, media_anchor_json FROM review_comments WHERE id = 'cmt_old'",
        )
        .fetch_one(upgraded.pool())
        .await?;
        assert_eq!(old, (None, None));

        let swap_cols: Vec<(String, i64)> = sqlx::query_as(
            "SELECT name, pk FROM pragma_table_info('pending_candidate_swaps') ORDER BY cid",
        )
        .fetch_all(upgraded.pool())
        .await?;
        let expected_swap_cols = [
            ("comment_id", 1),
            ("session_id", 0),
            ("card_id", 0),
            ("asset_id", 0),
            ("try_id", 0),
            ("candidate_index", 0),
            ("created_at_ms", 0),
            ("applied_at_ms", 0),
        ]
        .map(|(name, pk)| (name.to_owned(), pk));
        assert_eq!(swap_cols, expected_swap_cols);

        let in_state_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%pending_candidate_swaps%'",
        )
        .fetch_one(daemon_db.pool())
        .await?;
        assert_eq!(
            in_state_db, 0,
            "HC8: pending_candidate_swaps belong only in WorkspaceDb"
        );
        Ok(())
    }
}
