#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, AgentUsageReference,
    FlowTemplateId, FolderAccessMode, FolderAssetRules, InvocationBudgets, LinkedFolder,
    OutputContract, ProjectFlowBinding, ProjectId, ProjectSettings, ProjectSpecDetail,
    ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion, Session, SpecDocument, SpecId,
    generate_spec_version_id, now_utc_ms,
};
use flow_engine::{DEFAULT_SPEC_DOC_PATH, map_spec_documents_for_session};
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};
use thiserror::Error;

use crate::db::{DaemonDb, WorkspaceDb};

/// Typed persistence errors for SPEC-002 projects, specs, flow bindings, and agent profiles.
#[derive(Debug, Error)]
pub enum ProjectsDbError {
    #[error("a project with the same root_path already exists")]
    DuplicateProjectRootPath,
    #[error("an agent with the same name already exists in this scope")]
    DuplicateAgentName,
    #[error("resource not found: {0}")]
    NotFound(String),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// App-level workspace list entry stored in `{FLOW_DATA_DIR}/state.db`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceListEntry {
    pub id: ProjectId,
    pub name: String,
    pub root_path: PathBuf,
    pub created_at_utc_ms: i64,
    pub updated_at_utc_ms: i64,
}

/// Per-workspace project settings, instructions, and linked folders stored in
/// `<workspace>/.prometheon/store.db`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceProjectRecord {
    pub description: String,
    pub asset_output_subdir: String,
    pub core_instruction: String,
    pub linked_folders: Vec<LinkedFolder>,
    pub settings: Option<ProjectSettings>,
    pub updated_at_utc_ms: i64,
}

/// Pure serialization of [`FolderAccessMode`] to its canonical SQLite text representation.
#[must_use]
pub const fn folder_access_mode_to_str(mode: FolderAccessMode) -> &'static str {
    match mode {
        FolderAccessMode::ReadWrite => "ReadWrite",
        FolderAccessMode::ReadOnly => "ReadOnly",
    }
}

/// Pure parser from SQLite text representation to [`FolderAccessMode`].
pub fn folder_access_mode_from_str(raw: &str) -> Result<FolderAccessMode, ProjectsDbError> {
    match raw {
        "ReadWrite" => Ok(FolderAccessMode::ReadWrite),
        "ReadOnly" => Ok(FolderAccessMode::ReadOnly),
        other => Err(ProjectsDbError::Database(sqlx::Error::Protocol(format!(
            "unrecognized FolderAccessMode in database: '{other}'"
        )))),
    }
}

/// Pure serialization of [`ProjectSpecStatus`] to its canonical SQLite text representation.
#[must_use]
pub const fn project_spec_status_to_str(status: ProjectSpecStatus) -> &'static str {
    match status {
        ProjectSpecStatus::Draft => "Draft",
        ProjectSpecStatus::InProgress => "InProgress",
        ProjectSpecStatus::Done => "Done",
        ProjectSpecStatus::Archived => "Archived",
    }
}

/// Pure parser from SQLite text representation to [`ProjectSpecStatus`].
pub fn project_spec_status_from_str(raw: &str) -> Result<ProjectSpecStatus, ProjectsDbError> {
    match raw {
        "Draft" => Ok(ProjectSpecStatus::Draft),
        "InProgress" => Ok(ProjectSpecStatus::InProgress),
        "Done" => Ok(ProjectSpecStatus::Done),
        "Archived" => Ok(ProjectSpecStatus::Archived),
        other => Err(ProjectsDbError::Database(sqlx::Error::Protocol(format!(
            "unrecognized ProjectSpecStatus in database: '{other}'"
        )))),
    }
}

fn i64_to_u32_checked(value: i64, column: &str) -> Result<u32, ProjectsDbError> {
    u32::try_from(value).map_err(|_| {
        ProjectsDbError::Database(sqlx::Error::Protocol(format!(
            "out-of-range u32 value in column '{column}': {value}"
        )))
    })
}

fn is_unique_violation_for(err: &sqlx::Error, markers: &[&str]) -> bool {
    let sqlx::Error::Database(db_err) = err else {
        return false;
    };
    let is_unique = db_err.is_unique_violation() || db_err.code().as_deref() == Some("2067");
    if !is_unique {
        return false;
    }
    let msg = db_err.message();
    markers.iter().any(|marker| msg.contains(marker))
}

fn map_workspace_write_error(err: sqlx::Error) -> ProjectsDbError {
    if is_unique_violation_for(&err, &["workspaces.root_path", "root_path"]) {
        return ProjectsDbError::DuplicateProjectRootPath;
    }
    ProjectsDbError::Database(err)
}

fn map_agent_write_error(err: sqlx::Error) -> ProjectsDbError {
    if is_unique_violation_for(
        &err,
        &[
            "agent_profiles.name_lower",
            "idx_agents_global_name",
            "idx_agents_workspace_name",
            "name_lower",
        ],
    ) {
        return ProjectsDbError::DuplicateAgentName;
    }
    ProjectsDbError::Database(err)
}

fn row_to_workspace_entry(row: &SqliteRow) -> Result<WorkspaceListEntry, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("name")?;
    let root_path: String = row.try_get("root_path")?;
    let created_at_utc_ms: i64 = row.try_get("created_at_utc_ms")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    Ok(WorkspaceListEntry {
        id: ProjectId::new(id),
        name,
        root_path: PathBuf::from(root_path),
        created_at_utc_ms,
        updated_at_utc_ms,
    })
}

const LINKED_FOLDER_COLS: &str = "id, path, label, is_primary_output, access, git_branch, description, \
     default_target_branch, check_command, junit_report_path, preview_command, preview_path, \
     proposed_preview_command, preview_command_read_at_utc_ms, preview_first_start_warned_at_utc_ms, \
     hooks_enabled, allow_submodule_commits, ignored_files_to_copy_json, asset_rules_json";

fn row_to_linked_folder(row: &SqliteRow) -> Result<LinkedFolder, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let path: String = row.try_get("path")?;
    let label: String = row.try_get("label")?;
    let is_primary_output_int: i64 = row.try_get("is_primary_output")?;
    let access_raw: String = row.try_get("access")?;
    let git_branch: Option<String> = row.try_get("git_branch")?;
    let description: String = row.try_get("description")?;
    let default_target_branch: Option<String> = row.try_get("default_target_branch")?;
    let check_command: Option<String> = row.try_get("check_command")?;
    let junit_report_path: Option<String> = row.try_get("junit_report_path")?;
    let hooks_enabled_int: Option<i64> = row.try_get("hooks_enabled")?;
    let allow_submodule_commits_int: Option<i64> = row.try_get("allow_submodule_commits")?;
    let ignored_files_raw: Option<String> = row.try_get("ignored_files_to_copy_json")?;
    let ignored_files_to_copy = ignored_files_raw
        .map(|raw| serde_json::from_str::<Vec<String>>(&raw))
        .transpose()?;
    let asset_rules_raw: Option<String> = row.try_get("asset_rules_json")?;
    let asset_rules = asset_rules_raw
        .map(|raw| serde_json::from_str::<FolderAssetRules>(&raw))
        .transpose()?;

    let access = folder_access_mode_from_str(&access_raw)?;
    Ok(LinkedFolder {
        id,
        path: PathBuf::from(path),
        label,
        is_primary_output: is_primary_output_int != 0,
        access,
        is_writable_on_disk: access == FolderAccessMode::ReadWrite,
        git_branch,
        description,
        default_target_branch,
        check_command,
        junit_report_path,
        preview_command: row.try_get("preview_command")?,
        preview_path: row.try_get("preview_path")?,
        proposed_preview_command: row.try_get("proposed_preview_command")?,
        preview_command_read_at_utc_ms: row.try_get("preview_command_read_at_utc_ms")?,
        preview_first_start_warned_at_utc_ms: row
            .try_get("preview_first_start_warned_at_utc_ms")?,
        hooks_enabled: hooks_enabled_int.map(|v| v != 0),
        allow_submodule_commits: allow_submodule_commits_int.map(|v| v != 0),
        ignored_files_to_copy,
        is_git_repo: None,
        link_status: None,
        asset_rules,
    })
}

async fn upsert_linked_folder_exec<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    exec: E,
    folder: &LinkedFolder,
) -> Result<(), ProjectsDbError> {
    let folder_path = folder.path.to_string_lossy().into_owned();
    let ignored_json = folder
        .ignored_files_to_copy
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let asset_rules_json = folder
        .asset_rules
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    sqlx::query(
        "INSERT INTO project_linked_folders (
            id, path, label, is_primary_output, access, git_branch, description,
            default_target_branch, check_command, hooks_enabled, allow_submodule_commits,
            ignored_files_to_copy_json, junit_report_path, preview_command, preview_path,
            proposed_preview_command, preview_command_read_at_utc_ms, preview_first_start_warned_at_utc_ms,
            asset_rules_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT(id) DO UPDATE SET
            path = excluded.path,
            label = excluded.label,
            is_primary_output = excluded.is_primary_output,
            access = excluded.access,
            git_branch = excluded.git_branch,
            description = excluded.description,
            default_target_branch = excluded.default_target_branch,
            check_command = excluded.check_command,
            hooks_enabled = excluded.hooks_enabled,
            allow_submodule_commits = excluded.allow_submodule_commits,
            ignored_files_to_copy_json = excluded.ignored_files_to_copy_json,
            junit_report_path = excluded.junit_report_path,
            preview_command = excluded.preview_command, preview_path = excluded.preview_path,
            proposed_preview_command = excluded.proposed_preview_command,
            preview_command_read_at_utc_ms = excluded.preview_command_read_at_utc_ms,
            preview_first_start_warned_at_utc_ms = excluded.preview_first_start_warned_at_utc_ms,
            asset_rules_json = excluded.asset_rules_json",
    )
    .bind(&folder.id)
    .bind(&folder_path)
    .bind(&folder.label)
    .bind(i64::from(folder.is_primary_output))
    .bind(folder_access_mode_to_str(folder.access))
    .bind(folder.git_branch.as_deref())
    .bind(&folder.description)
    .bind(folder.default_target_branch.as_deref())
    .bind(folder.check_command.as_deref())
    .bind(folder.hooks_enabled.map(i64::from))
    .bind(folder.allow_submodule_commits.map(i64::from))
    .bind(ignored_json.as_deref())
    .bind(folder.junit_report_path.as_deref())
    .bind(folder.preview_command.as_deref())
    .bind(folder.preview_path.as_deref())
    .bind(folder.proposed_preview_command.as_deref())
    .bind(folder.preview_command_read_at_utc_ms)
    .bind(folder.preview_first_start_warned_at_utc_ms)
    .bind(asset_rules_json.as_deref())
    .execute(exec)
    .await?;
    Ok(())
}

fn row_to_spec_summary(
    row: &SqliteRow,
    project_id: &ProjectId,
) -> Result<ProjectSpecSummary, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let title: String = row.try_get("title")?;
    let status_raw: String = row.try_get("status")?;
    let current_version: i64 = row.try_get("current_version")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    Ok(ProjectSpecSummary {
        id: SpecId::new(id),
        project_id: project_id.clone(),
        title,
        status: project_spec_status_from_str(&status_raw)?,
        current_version: i64_to_u32_checked(current_version, "current_version")?,
        updated_at_utc_ms,
    })
}

fn row_to_spec_version(row: &SqliteRow) -> Result<ProjectSpecVersion, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let spec_id: String = row.try_get("spec_id")?;
    let version: i64 = row.try_get("version")?;
    let markdown_body: String = row.try_get("markdown_body")?;
    let author_label: String = row.try_get("author_label")?;
    let created_at_utc_ms: i64 = row.try_get("created_at_utc_ms")?;
    let documents_json: Option<String> = row.try_get("documents_json")?;
    let documents = match documents_json {
        Some(raw) => Some(serde_json::from_str::<Vec<SpecDocument>>(&raw)?),
        None => Some(vec![SpecDocument {
            path: DEFAULT_SPEC_DOC_PATH.to_owned(),
            content: markdown_body.clone(),
        }]),
    };

    Ok(ProjectSpecVersion {
        id,
        spec_id: SpecId::new(spec_id),
        version: i64_to_u32_checked(version, "version")?,
        markdown_body,
        author_label,
        created_at_utc_ms,
        documents,
    })
}

fn row_to_flow_binding(
    row: &SqliteRow,
    project_id: &ProjectId,
) -> Result<ProjectFlowBinding, ProjectsDbError> {
    let flow_template_id: String = row.try_get("flow_template_id")?;
    let slot_assignments_json: String = row.try_get("slot_assignments_json")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;
    let slot_assignments: HashMap<String, AgentId> = serde_json::from_str(&slot_assignments_json)?;

    Ok(ProjectFlowBinding {
        project_id: project_id.clone(),
        flow_template_id: FlowTemplateId::new(flow_template_id),
        slot_assignments,
        updated_at_utc_ms,
    })
}

fn row_to_agent_profile(
    row: &SqliteRow,
    project_id: Option<&ProjectId>,
) -> Result<AgentProfile, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("name")?;
    let role: String = row.try_get("role")?;
    let avatar_cas_hash: Option<String> = row.try_get("avatar_cas_hash")?;
    let runtime_json: String = row.try_get("runtime_json")?;
    let output_contract_json: String = row.try_get("output_contract_json")?;
    let budgets_json: String = row.try_get("budgets_json")?;
    let ui_meta_json: Option<String> = row.try_get("ui_meta_json")?;
    let created_at_utc_ms: i64 = row.try_get("created_at_utc_ms")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    let runtime: AgentRuntimeConfig = serde_json::from_str(&runtime_json)?;
    let output_contract: OutputContract = serde_json::from_str(&output_contract_json)?;
    let budgets: InvocationBudgets = serde_json::from_str(&budgets_json)?;
    let ui_meta: Option<AgentUiMetadata> = match ui_meta_json {
        Some(raw) => Some(serde_json::from_str(&raw)?),
        None => None,
    };

    Ok(AgentProfile {
        id: AgentId::new(id),
        project_id: project_id.cloned(),
        name,
        role,
        avatar_cas_hash,
        runtime,
        output_contract,
        budgets,
        created_at_utc_ms,
        updated_at_utc_ms,
        loop_guard: row
            .try_get::<Option<String>, _>("loop_guard_json")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        // `ui_meta.archived` is the record; the archive route moves `updated_at` with it.
        archived_at_utc_ms: (ui_meta.as_ref().is_some_and(|m| m.archived))
            .then_some(updated_at_utc_ms),
        deleted_at_utc_ms: None,
        ui_meta,
    })
}

async fn get_agent_in_pool(
    pool: &SqlitePool,
    id: &AgentId,
    project_id: Option<&ProjectId>,
    global_only: bool,
) -> Result<Option<AgentProfile>, ProjectsDbError> {
    let sql = if global_only {
        "SELECT a.id, a.name, a.role, a.avatar_cas_hash,
                a.runtime_json, a.output_contract_json, a.budgets_json,
                m.ui_meta_json, a.loop_guard_json, a.created_at_utc_ms, a.updated_at_utc_ms
         FROM agent_profiles AS a
         LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
         WHERE a.id = ?1 AND a.project_id IS NULL"
    } else {
        "SELECT a.id, a.name, a.role, a.avatar_cas_hash,
                a.runtime_json, a.output_contract_json, a.budgets_json,
                m.ui_meta_json, a.loop_guard_json, a.created_at_utc_ms, a.updated_at_utc_ms
         FROM agent_profiles AS a
         LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
         WHERE a.id = ?1"
    };
    let row = sqlx::query(sql)
        .bind(id.as_str())
        .fetch_optional(pool)
        .await?;

    match row {
        Some(ref r) => Ok(Some(row_to_agent_profile(r, project_id)?)),
        None => Ok(None),
    }
}

async fn sync_agent_ui_meta_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    agent_id: &str,
    ui_meta: Option<&AgentUiMetadata>,
) -> Result<(), ProjectsDbError> {
    match ui_meta {
        Some(meta) => {
            let meta_json = serde_json::to_string(meta)?;
            sqlx::query(
                "INSERT INTO agent_ui_metadata (agent_id, ui_meta_json)
                 VALUES (?1, ?2)
                 ON CONFLICT(agent_id) DO UPDATE SET ui_meta_json = excluded.ui_meta_json",
            )
            .bind(agent_id)
            .bind(meta_json)
            .execute(&mut **tx)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM agent_ui_metadata WHERE agent_id = ?1")
                .bind(agent_id)
                .execute(&mut **tx)
                .await?;
        }
    }
    Ok(())
}

/// Keeps the agent's loop guard in its index row, beside the definition file that holds it.
async fn sync_agent_loop_guard_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    profile: &AgentProfile,
) -> Result<(), ProjectsDbError> {
    let raw = profile
        .loop_guard
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    sqlx::query("UPDATE agent_profiles SET loop_guard_json = ?1 WHERE id = ?2")
        .bind(raw)
        .bind(profile.id.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn insert_agent_in_pool(
    pool: &SqlitePool,
    profile: &AgentProfile,
    global_content_hash: Option<&str>,
) -> Result<(), ProjectsDbError> {
    let runtime_json = serde_json::to_string(&profile.runtime)?;
    let output_contract_json = serde_json::to_string(&profile.output_contract)?;
    let budgets_json = serde_json::to_string(&profile.budgets)?;

    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO agent_profiles (
            id, name, role, avatar_cas_hash,
            runtime_json, output_contract_json, budgets_json,
            created_at_utc_ms, updated_at_utc_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(profile.id.as_str())
    .bind(&profile.name)
    .bind(&profile.role)
    .bind(profile.avatar_cas_hash.as_deref())
    .bind(&runtime_json)
    .bind(&output_contract_json)
    .bind(&budgets_json)
    .bind(profile.created_at_utc_ms)
    .bind(profile.updated_at_utc_ms)
    .execute(&mut *tx)
    .await
    .map_err(map_agent_write_error)?;

    if let Some(hash) = global_content_hash {
        sqlx::query("UPDATE agent_profiles SET content_hash = ?1 WHERE id = ?2")
            .bind(hash)
            .bind(profile.id.as_str())
            .execute(&mut *tx)
            .await?;
    }
    if profile.ui_meta.is_some() {
        sync_agent_ui_meta_tx(&mut tx, profile.id.as_str(), profile.ui_meta.as_ref()).await?;
    }
    sync_agent_loop_guard_tx(&mut tx, profile).await?;

    tx.commit().await?;
    Ok(())
}

async fn update_agent_in_pool(
    pool: &SqlitePool,
    profile: &AgentProfile,
    global_content_hash: Option<&str>,
) -> Result<Option<AgentProfile>, ProjectsDbError> {
    let runtime_json = serde_json::to_string(&profile.runtime)?;
    let output_contract_json = serde_json::to_string(&profile.output_contract)?;
    let budgets_json = serde_json::to_string(&profile.budgets)?;
    let global_only = global_content_hash.is_some();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let select_sql = if global_only {
        "SELECT created_at_utc_ms FROM agent_profiles WHERE id = ?1 AND project_id IS NULL"
    } else {
        "SELECT created_at_utc_ms FROM agent_profiles WHERE id = ?1"
    };
    let existing_created_at: Option<i64> = sqlx::query_scalar(select_sql)
        .bind(profile.id.as_str())
        .fetch_optional(&mut *tx)
        .await?;

    let Some(created_at_utc_ms) = existing_created_at else {
        return Ok(None);
    };

    let update_sql = if global_only {
        "UPDATE agent_profiles
         SET name = ?1, role = ?2, avatar_cas_hash = ?3, runtime_json = ?4,
             output_contract_json = ?5, budgets_json = ?6, updated_at_utc_ms = ?7
         WHERE id = ?8 AND project_id IS NULL"
    } else {
        "UPDATE agent_profiles
         SET name = ?1, role = ?2, avatar_cas_hash = ?3, runtime_json = ?4,
             output_contract_json = ?5, budgets_json = ?6, updated_at_utc_ms = ?7
         WHERE id = ?8"
    };
    sqlx::query(update_sql)
        .bind(&profile.name)
        .bind(&profile.role)
        .bind(profile.avatar_cas_hash.as_deref())
        .bind(&runtime_json)
        .bind(&output_contract_json)
        .bind(&budgets_json)
        .bind(profile.updated_at_utc_ms)
        .bind(profile.id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(map_agent_write_error)?;

    if let Some(content_hash) = global_content_hash {
        sqlx::query(
            "UPDATE agent_profiles SET content_hash = ?1 WHERE id = ?2 AND project_id IS NULL",
        )
        .bind(content_hash)
        .bind(profile.id.as_str())
        .execute(&mut *tx)
        .await?;
    }
    sync_agent_ui_meta_tx(&mut tx, profile.id.as_str(), profile.ui_meta.as_ref()).await?;
    sync_agent_loop_guard_tx(&mut tx, profile).await?;

    tx.commit().await?;
    let mut updated = profile.clone();
    updated.created_at_utc_ms = created_at_utc_ms;
    Ok(Some(updated))
}

async fn delete_agent_in_pool(
    pool: &SqlitePool,
    id: &AgentId,
    global_only: bool,
) -> Result<bool, ProjectsDbError> {
    let sql = if global_only {
        "DELETE FROM agent_profiles WHERE id = ?1 AND project_id IS NULL"
    } else {
        "DELETE FROM agent_profiles WHERE id = ?1"
    };
    let result = sqlx::query(sql).bind(id.as_str()).execute(pool).await?;
    Ok(result.rows_affected() > 0)
}

impl DaemonDb {
    // ─── WORKSPACE LIST (`{FLOW_DATA_DIR}/state.db`) ────────────────────────

    /// Lists the registered workspaces that are not removed, ordered by
    /// `updated_at_utc_ms DESC, id ASC`.
    pub async fn list_workspaces(&self) -> Result<Vec<WorkspaceListEntry>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT id, name, root_path, created_at_utc_ms, updated_at_utc_ms
             FROM workspaces WHERE removed_at_utc_ms IS NULL
             ORDER BY updated_at_utc_ms DESC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        rows.iter().map(row_to_workspace_entry).collect()
    }

    /// The removed workspaces (their entries kept until forgotten for good), for the
    /// consumption dashboard, which still sums their stores.
    pub async fn list_removed_workspaces(
        &self,
    ) -> Result<Vec<WorkspaceListEntry>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT id, name, root_path, created_at_utc_ms, updated_at_utc_ms
             FROM workspaces WHERE removed_at_utc_ms IS NOT NULL ORDER BY name, id",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_workspace_entry).collect()
    }

    /// Marks a workspace removed (`Ok(false)` if there is none, or it is removed already).
    pub async fn mark_workspace_removed(
        &self,
        id: &ProjectId,
        now_utc_ms: i64,
    ) -> Result<bool, ProjectsDbError> {
        let done = sqlx::query(
            "UPDATE workspaces SET removed_at_utc_ms = ?2
             WHERE id = ?1 AND removed_at_utc_ms IS NULL",
        )
        .bind(id.as_str())
        .bind(now_utc_ms)
        .execute(self.pool())
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Takes the removed mark off the workspace at `root_path` (its folder added again), keeping
    /// its id; returns that entry under `name`, or `None` if no removed one is there.
    pub async fn unremove_workspace_at(
        &self,
        root_path: &Path,
        name: &str,
        now_utc_ms: i64,
    ) -> Result<Option<WorkspaceListEntry>, ProjectsDbError> {
        let row = sqlx::query(
            "UPDATE workspaces SET removed_at_utc_ms = NULL, name = ?2, updated_at_utc_ms = ?3,
                removed_delete_branches_json = NULL
             WHERE root_path = ?1 AND removed_at_utc_ms IS NOT NULL
             RETURNING id, name, root_path, created_at_utc_ms, updated_at_utc_ms",
        )
        .bind(root_path.to_string_lossy().as_ref())
        .bind(name)
        .bind(now_utc_ms)
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(row_to_workspace_entry).transpose()
    }

    /// The removed workspaces with when each was removed, the newest first (Recently Deleted).
    pub async fn list_removed_workspace_marks(
        &self,
    ) -> Result<Vec<(WorkspaceListEntry, i64)>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT id, name, root_path, created_at_utc_ms, updated_at_utc_ms, removed_at_utc_ms
             FROM workspaces WHERE removed_at_utc_ms IS NOT NULL
             ORDER BY removed_at_utc_ms DESC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;
        let mark = |row: &SqliteRow| -> Result<(WorkspaceListEntry, i64), ProjectsDbError> {
            Ok((row_to_workspace_entry(row)?, row.try_get(5)?))
        };
        rows.iter().map(mark).collect()
    }

    /// Keeps the branches chosen at the removal of workspace `id` for its purge, with its
    /// removed mark (none clears them).
    pub async fn set_removed_delete_branches(
        &self,
        id: &ProjectId,
        names: &[flow_contracts::ChosenBranch],
    ) -> Result<(), ProjectsDbError> {
        let names = (!names.is_empty())
            .then(|| serde_json::to_string(names))
            .transpose()?;
        sqlx::query("UPDATE workspaces SET removed_delete_branches_json = ?2 WHERE id = ?1")
            .bind(id.as_str())
            .bind(names)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// The branches [`Self::set_removed_delete_branches`] kept for workspace `id`; a value that
    /// does not read as (folder, branch) pairs is none, never all.
    pub async fn removed_delete_branches(
        &self,
        id: &ProjectId,
    ) -> Result<Vec<flow_contracts::ChosenBranch>, ProjectsDbError> {
        let raw: Option<Option<String>> =
            sqlx::query_scalar("SELECT removed_delete_branches_json FROM workspaces WHERE id = ?1")
                .bind(id.as_str())
                .fetch_optional(self.pool())
                .await?;
        let raw = raw.flatten();
        Ok(raw
            .and_then(|r| serde_json::from_str(&r).ok())
            .unwrap_or_default())
    }

    /// Takes the removed mark off the workspace `id` (`Ok(false)` if it is not removed) and
    /// forgets the branches chosen for its purge.
    pub async fn restore_removed_workspace(&self, id: &ProjectId) -> Result<bool, ProjectsDbError> {
        let done = sqlx::query(
            "UPDATE workspaces SET removed_at_utc_ms = NULL, removed_delete_branches_json = NULL
             WHERE id = ?1 AND removed_at_utc_ms IS NOT NULL",
        )
        .bind(id.as_str())
        .execute(self.pool())
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Deletes a removed workspace's entry for good (`Ok(false)` if there is no removed one).
    pub async fn forget_removed_workspace(&self, id: &ProjectId) -> Result<bool, ProjectsDbError> {
        let done =
            sqlx::query("DELETE FROM workspaces WHERE id = ?1 AND removed_at_utc_ms IS NOT NULL")
                .bind(id.as_str())
                .execute(self.pool())
                .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Loads a single [`WorkspaceListEntry`] by [`ProjectId`], or `None` if absent.
    pub async fn get_workspace(
        &self,
        id: &ProjectId,
    ) -> Result<Option<WorkspaceListEntry>, ProjectsDbError> {
        let row = sqlx::query(
            "SELECT id, name, root_path, created_at_utc_ms, updated_at_utc_ms
             FROM workspaces
             WHERE id = ?1 AND removed_at_utc_ms IS NULL",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;

        row.as_ref().map(row_to_workspace_entry).transpose()
    }

    /// Inserts a new workspace list entry in `{FLOW_DATA_DIR}/state.db`.
    pub async fn create_workspace(
        &self,
        entry: &WorkspaceListEntry,
    ) -> Result<WorkspaceListEntry, ProjectsDbError> {
        let root_path = entry.root_path.to_string_lossy().into_owned();
        sqlx::query(
            "INSERT INTO workspaces (id, name, root_path, created_at_utc_ms, updated_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(entry.id.as_str())
        .bind(&entry.name)
        .bind(&root_path)
        .bind(entry.created_at_utc_ms)
        .bind(entry.updated_at_utc_ms)
        .execute(self.pool())
        .await
        .map_err(map_workspace_write_error)?;

        Ok(entry.clone())
    }

    /// Updates a workspace list entry's `name`, `root_path`, and `updated_at_utc_ms`, preserving
    /// `created_at_utc_ms`. Returns `Ok(None)` if absent.
    pub async fn update_workspace(
        &self,
        entry: &WorkspaceListEntry,
    ) -> Result<Option<WorkspaceListEntry>, ProjectsDbError> {
        let existing_created_at: Option<i64> =
            sqlx::query_scalar("SELECT created_at_utc_ms FROM workspaces WHERE id = ?1")
                .bind(entry.id.as_str())
                .fetch_optional(self.pool())
                .await?;
        let Some(created_at_utc_ms) = existing_created_at else {
            return Ok(None);
        };

        let root_path = entry.root_path.to_string_lossy().into_owned();
        sqlx::query(
            "UPDATE workspaces
             SET name = ?1,
                 root_path = ?2,
                 updated_at_utc_ms = ?3
             WHERE id = ?4",
        )
        .bind(&entry.name)
        .bind(&root_path)
        .bind(entry.updated_at_utc_ms)
        .bind(entry.id.as_str())
        .execute(self.pool())
        .await
        .map_err(map_workspace_write_error)?;

        let mut updated = entry.clone();
        updated.created_at_utc_ms = created_at_utc_ms;
        Ok(Some(updated))
    }

    /// Ensures `canonical_root` is recorded in the known-workspaces list, using the folder's name
    /// when newly inserted. A removed entry of that folder is in use again: its mark is cleared,
    /// keeping its id and name (and so its totals), the same as adding the folder again.
    pub async fn ensure_workspace_registered(
        &self,
        canonical_root: &Path,
    ) -> Result<(), ProjectsDbError> {
        let name = canonical_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| canonical_root.to_string_lossy().into_owned());
        let root_path = canonical_root.to_string_lossy().into_owned();
        let now = now_utc_ms();
        let id = ProjectId::generate();
        sqlx::query(
            "INSERT INTO workspaces (id, name, root_path, created_at_utc_ms, updated_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(root_path) DO UPDATE SET removed_at_utc_ms = NULL, updated_at_utc_ms = ?5
                WHERE removed_at_utc_ms IS NOT NULL",
        )
        .bind(id.as_str())
        .bind(&name)
        .bind(&root_path)
        .bind(now)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Removes a workspace entry from the list in `{FLOW_DATA_DIR}/state.db` without touching its
    /// folder on disk.
    pub async fn delete_workspace(&self, id: &ProjectId) -> Result<bool, ProjectsDbError> {
        let result = sqlx::query("DELETE FROM workspaces WHERE id = ?1")
            .bind(id.as_str())
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }

    // ─── GLOBAL AGENT DEFINITIONS INDEX (`{FLOW_DATA_DIR}/state.db`) ────────

    /// Lists global agent profiles (`project_id IS NULL`) ordered by `name_lower ASC`.
    pub async fn list_agents(&self) -> Result<Vec<AgentProfile>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT a.id, a.name, a.role, a.avatar_cas_hash,
                    a.runtime_json, a.output_contract_json, a.budgets_json,
                    m.ui_meta_json, a.loop_guard_json, a.created_at_utc_ms, a.updated_at_utc_ms
             FROM agent_profiles AS a
             LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
             WHERE a.project_id IS NULL
             ORDER BY a.name_lower ASC, a.id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        rows.iter()
            .map(|row| row_to_agent_profile(row, None))
            .collect()
    }

    /// Lists global `(agent_id, content_hash)` pairs for definition-index reconciliation.
    pub async fn list_agent_hashes(
        &self,
    ) -> Result<BTreeMap<String, Option<String>>, ProjectsDbError> {
        let rows =
            sqlx::query("SELECT id, content_hash FROM agent_profiles WHERE project_id IS NULL")
                .fetch_all(self.pool())
                .await?;
        let mut out = BTreeMap::new();
        for row in rows {
            out.insert(row.try_get("id")?, row.try_get("content_hash")?);
        }
        Ok(out)
    }

    pub async fn get_agent(&self, id: &AgentId) -> Result<Option<AgentProfile>, ProjectsDbError> {
        get_agent_in_pool(self.pool(), id, None, true).await
    }

    pub async fn create_agent_with_hash(
        &self,
        profile: &AgentProfile,
        content_hash: &str,
    ) -> Result<AgentProfile, ProjectsDbError> {
        insert_agent_in_pool(self.pool(), profile, Some(content_hash)).await?;
        Ok(profile.clone())
    }

    pub async fn update_agent_with_hash(
        &self,
        profile: &AgentProfile,
        content_hash: &str,
    ) -> Result<Option<AgentProfile>, ProjectsDbError> {
        update_agent_in_pool(self.pool(), profile, Some(content_hash)).await
    }

    /// Writes a global agent's app-owned state (its `ui_meta`, `updated_at`) and keeps the
    /// definition file's hash: the file is not changed.
    pub async fn update_agent_app_state(
        &self,
        profile: &AgentProfile,
    ) -> Result<Option<AgentProfile>, ProjectsDbError> {
        update_agent_in_pool(self.pool(), profile, None).await
    }

    /// Stamps `content_hash` on an existing global agent row without rebuilding the row.
    pub async fn set_agent_content_hash(
        &self,
        id: &AgentId,
        content_hash: &str,
    ) -> Result<(), ProjectsDbError> {
        sqlx::query(
            "UPDATE agent_profiles SET content_hash = ?1 WHERE id = ?2 AND project_id IS NULL",
        )
        .bind(content_hash)
        .bind(id.as_str())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Upserts a global agent row built from a validated definition file with `content_hash`.
    pub async fn upsert_indexed_agent(
        &self,
        profile: &AgentProfile,
        content_hash: &str,
    ) -> Result<(), ProjectsDbError> {
        let runtime_json = serde_json::to_string(&profile.runtime)?;
        let output_contract_json = serde_json::to_string(&profile.output_contract)?;
        let budgets_json = serde_json::to_string(&profile.budgets)?;

        let mut tx = self.pool().begin().await?;
        let res = sqlx::query(
            "INSERT INTO agent_profiles (
                id, project_id, name, role, avatar_cas_hash,
                runtime_json, output_contract_json, budgets_json,
                created_at_utc_ms, updated_at_utc_ms, content_hash
             ) VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                role = excluded.role,
                avatar_cas_hash = excluded.avatar_cas_hash,
                runtime_json = excluded.runtime_json,
                output_contract_json = excluded.output_contract_json,
                budgets_json = excluded.budgets_json,
                updated_at_utc_ms = excluded.updated_at_utc_ms,
                content_hash = excluded.content_hash
             WHERE agent_profiles.project_id IS NULL",
        )
        .bind(profile.id.as_str())
        .bind(&profile.name)
        .bind(&profile.role)
        .bind(profile.avatar_cas_hash.as_deref())
        .bind(&runtime_json)
        .bind(&output_contract_json)
        .bind(&budgets_json)
        .bind(profile.created_at_utc_ms)
        .bind(profile.updated_at_utc_ms)
        .bind(content_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_agent_write_error)?;

        if res.rows_affected() > 0 {
            sync_agent_ui_meta_tx(&mut tx, profile.id.as_str(), profile.ui_meta.as_ref()).await?;
            sync_agent_loop_guard_tx(&mut tx, profile).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_agent(&self, id: &AgentId) -> Result<bool, ProjectsDbError> {
        delete_agent_in_pool(self.pool(), id, true).await
    }
}

impl WorkspaceDb {
    // ─── WORKSPACE PROJECT RECORD & LINKED FOLDERS ──────────────────────────

    /// When the project of this workspace was archived (step 65); `None`: it is not.
    pub async fn project_archived_at(&self) -> Result<Option<i64>, ProjectsDbError> {
        let sql = "SELECT archived_at_utc_ms FROM workspace_project WHERE singleton = 1";
        let at: Option<Option<i64>> = sqlx::query_scalar(sql).fetch_optional(self.pool()).await?;
        Ok(at.flatten())
    }

    /// Sets (`Some`) or clears the project's archive mark; `false` when no record is written.
    pub async fn set_project_archived(&self, at: Option<i64>) -> Result<bool, ProjectsDbError> {
        let done =
            sqlx::query("UPDATE workspace_project SET archived_at_utc_ms = ?1 WHERE singleton = 1")
                .bind(at)
                .execute(self.pool())
                .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Loads the workspace-local project settings, instructions, and linked folders, if written.
    pub async fn get_workspace_project(
        &self,
    ) -> Result<Option<WorkspaceProjectRecord>, ProjectsDbError> {
        let row = sqlx::query(
            "SELECT description, asset_output_subdir, core_instruction,
                    rag_strategy, settings_json, updated_at_utc_ms
             FROM workspace_project
             WHERE singleton = 1",
        )
        .fetch_optional(self.pool())
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let linked_folders = self.list_linked_folders().await?;

        let rag_strategy: Option<String> = row.try_get("rag_strategy")?;
        let settings_json: Option<String> = row.try_get("settings_json")?;
        let settings = match settings_json {
            Some(raw) => {
                let mut parsed: ProjectSettings = serde_json::from_str(&raw)?;
                if parsed.rag_strategy.is_none() {
                    parsed.rag_strategy = rag_strategy;
                }
                // Commits use the repository's own Git identity; an older name is not read (D-069).
                parsed.git_name = None;
                parsed.git_email = None;
                Some(parsed)
            }
            None if rag_strategy.is_some() => Some(ProjectSettings {
                rag_strategy,
                ..ProjectSettings::default()
            }),
            None => None,
        };

        Ok(Some(WorkspaceProjectRecord {
            description: row.try_get("description")?,
            asset_output_subdir: row.try_get("asset_output_subdir")?,
            core_instruction: row.try_get("core_instruction")?,
            linked_folders,
            settings,
            updated_at_utc_ms: row.try_get("updated_at_utc_ms")?,
        }))
    }

    /// Transactionally saves workspace-local project instructions, settings, and linked folders.
    pub async fn upsert_workspace_project(
        &self,
        record: &WorkspaceProjectRecord,
    ) -> Result<(), ProjectsDbError> {
        let rag_strategy = record
            .settings
            .as_ref()
            .and_then(|s| s.rag_strategy.as_deref());
        // The app keeps no Git name or address (D-069): both are dropped, and old columns cleared.
        let settings_json = record
            .settings
            .clone()
            .map(|s| ProjectSettings {
                git_name: None,
                git_email: None,
                ..s
            })
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        let mut tx = self.pool().begin().await?;

        sqlx::query(
            "INSERT INTO workspace_project (
                singleton, description, asset_output_subdir, core_instruction,
                rag_strategy, settings_json, updated_at_utc_ms
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(singleton) DO UPDATE SET
                description = excluded.description,
                asset_output_subdir = excluded.asset_output_subdir,
                core_instruction = excluded.core_instruction,
                rag_strategy = excluded.rag_strategy,
                git_name = NULL,
                git_email = NULL,
                settings_json = excluded.settings_json,
                updated_at_utc_ms = excluded.updated_at_utc_ms",
        )
        .bind(&record.description)
        .bind(&record.asset_output_subdir)
        .bind(&record.core_instruction)
        .bind(rag_strategy)
        .bind(settings_json.as_deref())
        .bind(record.updated_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM project_linked_folders")
            .execute(&mut *tx)
            .await?;

        for folder in &record.linked_folders {
            upsert_linked_folder_exec(&mut *tx, folder).await?;
        }

        tx.commit().await?;
        Ok(())
    }

    /// Lists all linked folders stored in this workspace DB.
    pub async fn list_linked_folders(&self) -> Result<Vec<LinkedFolder>, ProjectsDbError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {LINKED_FOLDER_COLS} FROM project_linked_folders ORDER BY is_primary_output DESC, id ASC"
        )))
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_linked_folder).collect()
    }

    /// Loads a single linked folder by ID, if present in this workspace DB.
    pub async fn get_linked_folder(
        &self,
        id: &str,
    ) -> Result<Option<LinkedFolder>, ProjectsDbError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {LINKED_FOLDER_COLS} FROM project_linked_folders WHERE id = ?1"
        )))
        .bind(id)
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(row_to_linked_folder).transpose()
    }

    /// Inserts or updates a single linked folder row in `project_linked_folders`.
    pub async fn upsert_linked_folder(&self, folder: &LinkedFolder) -> Result<(), ProjectsDbError> {
        upsert_linked_folder_exec(self.pool(), folder).await
    }

    /// Deletes a linked folder row (and any `session_folders` bindings) by ID.
    pub async fn delete_linked_folder(&self, id: &str) -> Result<bool, ProjectsDbError> {
        let mut tx = self.pool().begin().await?;
        sqlx::query("DELETE FROM session_folders WHERE folder_id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let res = sqlx::query("DELETE FROM project_linked_folders WHERE id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }

    // ─── PROJECT SPECS & VERSIONS ───────────────────────────────────────────

    pub async fn list_project_specs(
        &self,
        project_id: &ProjectId,
        include_archived: bool,
    ) -> Result<Vec<ProjectSpecSummary>, ProjectsDbError> {
        let rows = if include_archived {
            sqlx::query(
                "SELECT id, title, status, current_version, updated_at_utc_ms
                 FROM project_specs
                 ORDER BY updated_at_utc_ms DESC, id ASC",
            )
            .fetch_all(self.pool())
            .await?
        } else {
            sqlx::query(
                "SELECT id, title, status, current_version, updated_at_utc_ms
                 FROM project_specs
                 WHERE status != ?1
                 ORDER BY updated_at_utc_ms DESC, id ASC",
            )
            .bind(project_spec_status_to_str(ProjectSpecStatus::Archived))
            .fetch_all(self.pool())
            .await?
        };

        rows.iter()
            .map(|row| row_to_spec_summary(row, project_id))
            .collect()
    }

    pub async fn create_project_spec(
        &self,
        summary: &ProjectSpecSummary,
        version1: &ProjectSpecVersion,
    ) -> Result<ProjectSpecDetail, ProjectsDbError> {
        let mut tx = self.pool().begin().await?;

        sqlx::query(
            "INSERT INTO project_specs (
                id, title, status, current_version, created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(summary.id.as_str())
        .bind(&summary.title)
        .bind(project_spec_status_to_str(summary.status))
        .bind(i64::from(summary.current_version))
        .bind(version1.created_at_utc_ms)
        .bind(summary.updated_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        let documents_json = version1
            .documents
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        sqlx::query(
            "INSERT INTO project_spec_versions (
                id, spec_id, version, markdown_body, author_label, created_at_utc_ms, documents_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&version1.id)
        .bind(version1.spec_id.as_str())
        .bind(i64::from(version1.version))
        .bind(&version1.markdown_body)
        .bind(&version1.author_label)
        .bind(version1.created_at_utc_ms)
        .bind(documents_json.as_deref())
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        let mut stored_v1 = version1.clone();
        if stored_v1.documents.is_none() {
            stored_v1.documents = Some(vec![SpecDocument {
                path: DEFAULT_SPEC_DOC_PATH.to_owned(),
                content: stored_v1.markdown_body.clone(),
            }]);
        }

        Ok(ProjectSpecDetail {
            spec: summary.clone(),
            versions: vec![stored_v1],
        })
    }

    pub async fn get_project_spec_detail(
        &self,
        spec_id: &SpecId,
        project_id: &ProjectId,
    ) -> Result<Option<ProjectSpecDetail>, ProjectsDbError> {
        let spec_row = sqlx::query(
            "SELECT id, title, status, current_version, updated_at_utc_ms
             FROM project_specs
             WHERE id = ?1",
        )
        .bind(spec_id.as_str())
        .fetch_optional(self.pool())
        .await?;

        let Some(spec_row) = spec_row else {
            return Ok(None);
        };

        let spec = row_to_spec_summary(&spec_row, project_id)?;

        let version_rows = sqlx::query(
            "SELECT id, spec_id, version, markdown_body, author_label, created_at_utc_ms, documents_json
             FROM project_spec_versions
             WHERE spec_id = ?1
             ORDER BY version ASC",
        )
        .bind(spec_id.as_str())
        .fetch_all(self.pool())
        .await?;

        let versions = version_rows
            .iter()
            .map(row_to_spec_version)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(ProjectSpecDetail { spec, versions }))
    }

    pub async fn update_project_spec(
        &self,
        spec_id: &SpecId,
        project_id: &ProjectId,
        title: Option<String>,
        status: Option<ProjectSpecStatus>,
        new_content: Option<(String, Option<Vec<SpecDocument>>, String)>,
        now_ms: i64,
    ) -> Result<Option<ProjectSpecDetail>, ProjectsDbError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;

        let existing_row = sqlx::query(
            "SELECT id, title, status, current_version, updated_at_utc_ms
             FROM project_specs
             WHERE id = ?1",
        )
        .bind(spec_id.as_str())
        .fetch_optional(&mut *tx)
        .await?;

        let Some(existing_row) = existing_row else {
            return Ok(None);
        };

        let existing = row_to_spec_summary(&existing_row, project_id)?;
        let next_title = title.unwrap_or(existing.title);
        let next_status = status.unwrap_or(existing.status);
        let next_version = if new_content.is_some() {
            existing.current_version.saturating_add(1)
        } else {
            existing.current_version
        };

        sqlx::query(
            "UPDATE project_specs
             SET title = ?1,
                 status = ?2,
                 current_version = ?3,
                 updated_at_utc_ms = ?4
             WHERE id = ?5",
        )
        .bind(&next_title)
        .bind(project_spec_status_to_str(next_status))
        .bind(i64::from(next_version))
        .bind(now_ms)
        .bind(spec_id.as_str())
        .execute(&mut *tx)
        .await?;

        if let Some((markdown_body, documents, author_label)) = new_content {
            let version_id = generate_spec_version_id();
            let documents_json = documents.as_ref().map(serde_json::to_string).transpose()?;
            sqlx::query(
                "INSERT INTO project_spec_versions (
                    id, spec_id, version, markdown_body, author_label, created_at_utc_ms, documents_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .bind(&version_id)
            .bind(spec_id.as_str())
            .bind(i64::from(next_version))
            .bind(&markdown_body)
            .bind(&author_label)
            .bind(now_ms)
            .bind(documents_json.as_deref())
            .execute(&mut *tx)
            .await?;
        }

        let version_rows = sqlx::query(
            "SELECT id, spec_id, version, markdown_body, author_label, created_at_utc_ms, documents_json
             FROM project_spec_versions
             WHERE spec_id = ?1
             ORDER BY version ASC",
        )
        .bind(spec_id.as_str())
        .fetch_all(&mut *tx)
        .await?;

        let versions = version_rows
            .iter()
            .map(row_to_spec_version)
            .collect::<Result<Vec<_>, _>>()?;

        tx.commit().await?;

        Ok(Some(ProjectSpecDetail {
            spec: ProjectSpecSummary {
                id: existing.id,
                project_id: project_id.clone(),
                title: next_title,
                status: next_status,
                current_version: next_version,
                updated_at_utc_ms: now_ms,
            },
            versions,
        }))
    }

    /// The documents of `spec_id`'s `version` (else its latest) as a session holds them; none
    /// when the spec or the version is missing.
    pub async fn spec_session_documents(
        &self,
        spec_id: &SpecId,
        project_id: &ProjectId,
        version: Option<u32>,
    ) -> Result<Vec<SpecDocument>, ProjectsDbError> {
        let detail = self.get_project_spec_detail(spec_id, project_id).await?;
        let versions = detail.map(|d| d.versions).unwrap_or_default();
        let found = match version {
            Some(v) => versions.into_iter().find(|found| found.version == v),
            None => versions.into_iter().last(),
        };
        let Some(found) = found else {
            return Ok(Vec::new());
        };
        let path = DEFAULT_SPEC_DOC_PATH.to_owned();
        let content = found.markdown_body;
        let body = found
            .documents
            .unwrap_or_else(|| vec![SpecDocument { path, content }]);
        Ok(map_spec_documents_for_session(&body))
    }

    /// Adds a spec version with the documents a card merge `changed`; `None` when unchanged.
    pub async fn revise_spec_documents(
        &self,
        spec_id: &SpecId,
        project_id: &ProjectId,
        changed: &[(String, Option<Vec<u8>>)],
        author_label: &str,
    ) -> Result<Option<u32>, ProjectsDbError> {
        let before = self
            .spec_session_documents(spec_id, project_id, None)
            .await?;
        let mut docs = before.clone();
        for doc in &mut docs {
            if let Some((_, Some(bytes))) = changed.iter().find(|(path, _)| path == &doc.path) {
                doc.content = String::from_utf8_lossy(bytes).into_owned();
            }
        }
        let Some(first) = docs.first().filter(|_| docs != before) else {
            return Ok(None);
        };
        let main = docs.iter().find(|d| d.path == DEFAULT_SPEC_DOC_PATH);
        let content = (main.unwrap_or(first).content.clone(), Some(docs.clone()));
        let content = Some((content.0, content.1, author_label.to_owned()));
        let now = flow_contracts::now_utc_ms();
        let updated = self.update_project_spec(spec_id, project_id, None, None, content, now);
        Ok(updated.await?.map(|d| d.spec.current_version))
    }

    /// Queries linked sessions for `spec_id` strictly read-only from `WorkspaceDb`.
    pub async fn list_sessions_for_spec(
        &self,
        spec_id: &SpecId,
    ) -> Result<Vec<Session>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT session_json, spec_id, spec_version
             FROM sessions
             WHERE spec_id = ?1 OR json_extract(session_json, '$.spec_id') = ?1
             ORDER BY updated_at_utc_ms DESC, id ASC",
        )
        .bind(spec_id.as_str())
        .fetch_all(self.pool())
        .await?;

        let mut sessions = Vec::with_capacity(rows.len());
        for row in rows {
            let session_json: String = row.try_get("session_json")?;
            let col_spec_id: Option<String> = row.try_get("spec_id")?;
            let col_spec_version: Option<i64> = row.try_get("spec_version")?;
            let mut session: Session = serde_json::from_str(&session_json)?;
            if session.spec_id.is_none()
                && let Some(raw_id) = col_spec_id
            {
                session.spec_id = Some(SpecId::new(raw_id));
            }
            if session.spec_version.is_none()
                && let Some(ver) = col_spec_version
            {
                session.spec_version = u32::try_from(ver).ok();
            }
            sessions.push(session);
        }
        Ok(sessions)
    }

    // ─── FLOW BINDINGS ──────────────────────────────────────────────────────

    pub async fn get_project_flow_bindings(
        &self,
        project_id: &ProjectId,
    ) -> Result<Vec<ProjectFlowBinding>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT flow_template_id, slot_assignments_json, updated_at_utc_ms
             FROM project_flow_bindings
             ORDER BY flow_template_id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        rows.iter()
            .map(|row| row_to_flow_binding(row, project_id))
            .collect()
    }

    pub async fn upsert_project_flow_binding(
        &self,
        binding: &ProjectFlowBinding,
    ) -> Result<ProjectFlowBinding, ProjectsDbError> {
        let slot_assignments_json = serde_json::to_string(&binding.slot_assignments)?;

        sqlx::query(
            "INSERT INTO project_flow_bindings (
                flow_template_id, slot_assignments_json, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3)
             ON CONFLICT(flow_template_id) DO UPDATE SET
                slot_assignments_json = excluded.slot_assignments_json,
                updated_at_utc_ms = excluded.updated_at_utc_ms",
        )
        .bind(binding.flow_template_id.as_str())
        .bind(&slot_assignments_json)
        .bind(binding.updated_at_utc_ms)
        .execute(self.pool())
        .await?;

        Ok(binding.clone())
    }

    pub async fn find_agent_flow_usages(
        &self,
        project_id: &ProjectId,
        project_name: &str,
        agent_id: &AgentId,
    ) -> Result<Vec<AgentUsageReference>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT flow_template_id, slot_assignments_json
             FROM project_flow_bindings
             ORDER BY flow_template_id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        let mut usages = Vec::new();
        for row in &rows {
            let flow_template_id: String = row.try_get("flow_template_id")?;
            let slot_assignments_json: String = row.try_get("slot_assignments_json")?;
            let slot_assignments: BTreeMap<String, AgentId> =
                serde_json::from_str(&slot_assignments_json)?;

            for (slot_key, assigned_agent_id) in slot_assignments {
                if &assigned_agent_id == agent_id {
                    usages.push(AgentUsageReference {
                        project_id: project_id.clone(),
                        project_name: project_name.to_owned(),
                        flow_template_id: FlowTemplateId::new(flow_template_id.clone()),
                        slot_key,
                    });
                }
            }
        }
        Ok(usages)
    }

    // ─── PROJECT-SCOPED AGENT PROFILES ──────────────────────────────────────

    pub async fn list_project_agents(
        &self,
        project_id: &ProjectId,
    ) -> Result<Vec<AgentProfile>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT a.id, a.name, a.role, a.avatar_cas_hash,
                    a.runtime_json, a.output_contract_json, a.budgets_json,
                    m.ui_meta_json, a.loop_guard_json, a.created_at_utc_ms, a.updated_at_utc_ms
             FROM agent_profiles AS a
             LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
             ORDER BY a.name_lower ASC, a.id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        rows.iter()
            .map(|row| row_to_agent_profile(row, Some(project_id)))
            .collect()
    }

    pub async fn get_agent(
        &self,
        id: &AgentId,
        project_id: &ProjectId,
    ) -> Result<Option<AgentProfile>, ProjectsDbError> {
        get_agent_in_pool(self.pool(), id, Some(project_id), false).await
    }

    pub async fn create_agent(
        &self,
        profile: &AgentProfile,
    ) -> Result<AgentProfile, ProjectsDbError> {
        insert_agent_in_pool(self.pool(), profile, None).await?;
        Ok(profile.clone())
    }

    pub async fn update_agent(
        &self,
        profile: &AgentProfile,
    ) -> Result<Option<AgentProfile>, ProjectsDbError> {
        update_agent_in_pool(self.pool(), profile, None).await
    }

    pub async fn delete_agent(&self, id: &AgentId) -> Result<bool, ProjectsDbError> {
        delete_agent_in_pool(self.pool(), id, false).await
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        DEFAULT_CORE_INSTRUCTION, EffortId, HarnessId, ToolPermissions, WorkspacePaths,
        generate_linked_folder_id,
    };
    use tempfile::TempDir;

    use super::*;

    fn sample_workspace(name: &str, root: &str, ts_ms: i64) -> WorkspaceListEntry {
        WorkspaceListEntry {
            id: ProjectId::generate(),
            name: name.to_owned(),
            root_path: PathBuf::from(root),
            created_at_utc_ms: ts_ms,
            updated_at_utc_ms: ts_ms,
        }
    }

    fn sample_agent(
        name: &str,
        project_id: Option<ProjectId>,
        ts_ms: i64,
    ) -> Result<AgentProfile, Box<dyn std::error::Error>> {
        let timeout_secs = NonZeroU32::new(300).ok_or("300 must be non-zero")?;
        let max_turns = NonZeroU32::new(12).ok_or("12 must be non-zero")?;

        Ok(AgentProfile {
            id: AgentId::generate(),
            project_id,
            name: name.to_owned(),
            role: "Backend Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortId::new("high")),
                system_prompt: "Write strictly typed Rust.".to_owned(),
                main_prompt: "Implement {{brief}}".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: true,
                    web: false,
                    library_item_ids: vec!["skill_rust".to_owned()],
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Code {
                check_command: Some("cargo test".to_owned()),
            },
            budgets: InvocationBudgets {
                timeout_secs,
                max_turns: Some(max_turns),
                max_consults: Some(3),
            },
            ui_meta: None,
            created_at_utc_ms: ts_ms,
            updated_at_utc_ms: ts_ms,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        })
    }

    #[test]
    fn enum_str_round_trips() -> Result<(), ProjectsDbError> {
        for mode in [FolderAccessMode::ReadWrite, FolderAccessMode::ReadOnly] {
            assert_eq!(
                folder_access_mode_from_str(folder_access_mode_to_str(mode))?,
                mode
            );
        }

        for status in [
            ProjectSpecStatus::Draft,
            ProjectSpecStatus::InProgress,
            ProjectSpecStatus::Done,
            ProjectSpecStatus::Archived,
        ] {
            assert_eq!(
                project_spec_status_from_str(project_spec_status_to_str(status))?,
                status
            );
        }

        Ok(())
    }

    #[tokio::test]
    async fn workspace_list_and_workspace_store_round_trip()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_tmp = TempDir::new()?;
        let ws_tmp = TempDir::new()?;
        let db = DaemonDb::connect(data_tmp.path()).await?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws_tmp.path()).store_db).await?;

        let w1 = sample_workspace("Alpha", "/tmp/prometheon-alpha", 1_000);
        let w2 = sample_workspace("Beta", "/tmp/prometheon-beta", 2_000);
        db.create_workspace(&w1).await?;
        db.create_workspace(&w2).await?;

        assert_eq!(db.list_workspaces().await?, vec![w2.clone(), w1.clone()]);

        let dup = sample_workspace("Dup", "/tmp/prometheon-alpha", 3_000);
        assert!(matches!(
            db.create_workspace(&dup).await,
            Err(ProjectsDbError::DuplicateProjectRootPath)
        ));

        let record = WorkspaceProjectRecord {
            description: "Desc".to_owned(),
            asset_output_subdir: "outputs".to_owned(),
            core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
            linked_folders: vec![LinkedFolder {
                id: generate_linked_folder_id(),
                path: PathBuf::from("/tmp/prometheon-alpha"),
                label: "Primary".to_owned(),
                is_primary_output: true,
                access: FolderAccessMode::ReadWrite,
                is_writable_on_disk: true,
                git_branch: Some("main".to_owned()),
                description: String::new(),
                default_target_branch: None,
                check_command: None,
                junit_report_path: Some("target/junit.xml".to_owned()),
                preview_command: Some("vite --port $PORT".to_owned()),
                preview_path: Some("/app".to_owned()),
                proposed_preview_command: Some("npm run dev".to_owned()),
                preview_command_read_at_utc_ms: Some(1_100),
                preview_first_start_warned_at_utc_ms: Some(1_200),
                hooks_enabled: None,
                allow_submodule_commits: None,
                ignored_files_to_copy: None,
                is_git_repo: None,
                link_status: None,
                asset_rules: None,
            }],
            settings: Some(ProjectSettings {
                rag_strategy: Some("fts".to_owned()),
                note_limit: Some(500),
                documents_folder: Some("docs/notes".to_owned()),
                env_names: Some(vec!["RUST_LOG".to_owned()]),
                ..ProjectSettings::default()
            }),
            updated_at_utc_ms: 1_500,
        };
        // A Git name or address sent in is not kept (D-069).
        let mut with_identity = record.clone();
        if let Some(s) = with_identity.settings.as_mut() {
            s.git_name = Some("Ada Lovelace".to_owned());
            s.git_email = Some("ada@prometheon.local".to_owned());
        }
        ws_db.upsert_workspace_project(&with_identity).await?;
        assert_eq!(ws_db.get_workspace_project().await?, Some(record.clone()));

        let spec_id = SpecId::generate();
        let summary = ProjectSpecSummary {
            id: spec_id.clone(),
            project_id: w1.id.clone(),
            title: "Product Spec".to_owned(),
            status: ProjectSpecStatus::Draft,
            current_version: 1,
            updated_at_utc_ms: 1_600,
        };
        let v1 = ProjectSpecVersion {
            id: generate_spec_version_id(),
            spec_id: spec_id.clone(),
            version: 1,
            markdown_body: "# Version 1".to_owned(),
            author_label: "user".to_owned(),
            created_at_utc_ms: 1_600,
            documents: None,
        };
        ws_db.create_project_spec(&summary, &v1).await?;
        let edited = ws_db
            .update_project_spec(
                &spec_id,
                &w1.id,
                Some("Product Spec v2".to_owned()),
                Some(ProjectSpecStatus::InProgress),
                Some(("# Version 2".to_owned(), None, "reviewer".to_owned())),
                2_200,
            )
            .await?
            .ok_or("spec should exist")?;
        assert_eq!(edited.spec.current_version, 2);
        assert_eq!(edited.versions.len(), 2);
        assert_eq!(
            edited.versions[0].documents,
            Some(vec![SpecDocument {
                path: DEFAULT_SPEC_DOC_PATH.to_owned(),
                content: "# Version 1".to_owned(),
            }])
        );

        // Removing workspace from list leaves workspace store untouched.
        assert!(db.delete_workspace(&w1.id).await?);
        assert_eq!(db.get_workspace(&w1.id).await?, None);
        assert_eq!(ws_db.get_workspace_project().await?, Some(record));
        assert!(
            ws_db
                .get_project_spec_detail(&spec_id, &w1.id)
                .await?
                .is_some()
        );

        let global_dev = sample_agent("Backend Dev", None, 2_000)?;
        db.create_agent_with_hash(&global_dev, "hash_1").await?;
        assert!(matches!(
            db.create_agent_with_hash(&sample_agent("backend dev", None, 2_100)?, "hash_2")
                .await,
            Err(ProjectsDbError::DuplicateAgentName)
        ));

        // Legacy upgraded state.db row with non-null project_id must not come back as a global agent.
        sqlx::query(
            "INSERT INTO agent_profiles (
                id, project_id, name, role, avatar_cas_hash,
                runtime_json, output_contract_json, budgets_json,
                created_at_utc_ms, updated_at_utc_ms
             ) VALUES ('agt_legacy_scoped', 'prj_old', 'Legacy Scoped', 'Dev', NULL, ?1, ?2, ?3, 1, 1)",
        )
        .bind(serde_json::to_string(&global_dev.runtime)?)
        .bind(serde_json::to_string(&global_dev.output_contract)?)
        .bind(serde_json::to_string(&global_dev.budgets)?)
        .execute(db.pool())
        .await?;
        assert_eq!(
            db.get_agent(&AgentId::new("agt_legacy_scoped")).await?,
            None
        );
        assert_eq!(db.list_agents().await?.len(), 1);

        let proj_dev = sample_agent("Backend Dev", Some(w2.id.clone()), 2_200)?;
        ws_db.create_agent(&proj_dev).await?;
        assert!(matches!(
            ws_db
                .create_agent(&sample_agent("BACKEND DEV", Some(w2.id.clone()), 2_300)?)
                .await,
            Err(ProjectsDbError::DuplicateAgentName)
        ));

        let mut slots = HashMap::new();
        slots.insert("worker".to_owned(), global_dev.id.clone());
        ws_db
            .upsert_project_flow_binding(&ProjectFlowBinding {
                project_id: w2.id.clone(),
                flow_template_id: FlowTemplateId::new("flw_single_agent"),
                slot_assignments: slots,
                updated_at_utc_ms: 2_500,
            })
            .await?;
        let usages = ws_db
            .find_agent_flow_usages(&w2.id, &w2.name, &global_dev.id)
            .await?;
        assert_eq!(usages.len(), 1);

        Ok(())
    }
}
