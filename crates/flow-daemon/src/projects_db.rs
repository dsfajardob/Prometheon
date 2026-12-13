#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, AgentUsageReference,
    FLOW_TEMPLATE_SINGLE_AGENT, FLOW_TEMPLATE_SOFTWARE_TEAM, FlowTemplateId, FolderAccessMode,
    InvocationBudgets, LinkedFolder, OutputContract, Project, ProjectFlowBinding, ProjectId,
    ProjectSpecDetail, ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion, SpecId,
    generate_spec_version_id,
};
use sqlx::{Row, sqlite::SqliteRow};
use thiserror::Error;

use crate::db::DaemonDb;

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

fn map_project_write_error(err: sqlx::Error) -> ProjectsDbError {
    if is_unique_violation_for(&err, &["projects.root_path", "root_path"]) {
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
            "idx_agents_project_name",
            "name_lower",
        ],
    ) {
        return ProjectsDbError::DuplicateAgentName;
    }
    ProjectsDbError::Database(err)
}

fn row_to_linked_folder(row: &SqliteRow) -> Result<LinkedFolder, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let path: String = row.try_get("path")?;
    let label: String = row.try_get("label")?;
    let is_primary_output_int: i64 = row.try_get("is_primary_output")?;
    let access_raw: String = row.try_get("access")?;
    let git_branch: Option<String> = row.try_get("git_branch")?;
    let description: String = row.try_get("description")?;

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
    })
}

fn row_to_project(
    row: &SqliteRow,
    linked_folders: Vec<LinkedFolder>,
) -> Result<Project, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("name")?;
    let description: String = row.try_get("description")?;
    let root_path: String = row.try_get("root_path")?;
    let asset_output_subdir: String = row.try_get("asset_output_subdir")?;
    let core_instruction: String = row.try_get("core_instruction")?;
    let created_at_utc_ms: i64 = row.try_get("created_at_utc_ms")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    Ok(Project {
        id: ProjectId::new(id),
        name,
        description,
        root_path: PathBuf::from(root_path),
        asset_output_subdir,
        linked_folders,
        core_instruction,
        created_at_utc_ms,
        updated_at_utc_ms,
    })
}

fn row_to_spec_summary(row: &SqliteRow) -> Result<ProjectSpecSummary, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let project_id: String = row.try_get("project_id")?;
    let title: String = row.try_get("title")?;
    let status_raw: String = row.try_get("status")?;
    let current_version: i64 = row.try_get("current_version")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    Ok(ProjectSpecSummary {
        id: SpecId::new(id),
        project_id: ProjectId::new(project_id),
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

    Ok(ProjectSpecVersion {
        id,
        spec_id: SpecId::new(spec_id),
        version: i64_to_u32_checked(version, "version")?,
        markdown_body,
        author_label,
        created_at_utc_ms,
    })
}

fn row_to_flow_binding(row: &SqliteRow) -> Result<ProjectFlowBinding, ProjectsDbError> {
    let project_id: String = row.try_get("project_id")?;
    let flow_template_id: String = row.try_get("flow_template_id")?;
    let slot_assignments_json: String = row.try_get("slot_assignments_json")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    let slot_assignments: HashMap<String, AgentId> = serde_json::from_str(&slot_assignments_json)?;

    Ok(ProjectFlowBinding {
        project_id: ProjectId::new(project_id),
        flow_template_id: FlowTemplateId::new(flow_template_id),
        slot_assignments,
        updated_at_utc_ms,
    })
}

fn row_to_agent_profile(row: &SqliteRow) -> Result<AgentProfile, ProjectsDbError> {
    let id: String = row.try_get("id")?;
    let project_id: Option<String> = row.try_get("project_id")?;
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
        project_id: project_id.map(ProjectId::new),
        name,
        role,
        avatar_cas_hash,
        runtime,
        output_contract,
        budgets,
        ui_meta,
        created_at_utc_ms,
        updated_at_utc_ms,
    })
}

async fn insert_linked_folders_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    project_id: &ProjectId,
    linked_folders: &[LinkedFolder],
) -> Result<(), ProjectsDbError> {
    for folder in linked_folders {
        let folder_path = folder.path.to_string_lossy().into_owned();
        sqlx::query(
            "INSERT INTO project_linked_folders (
                id, project_id, path, label, is_primary_output, access, git_branch, description
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(&folder.id)
        .bind(project_id.as_str())
        .bind(&folder_path)
        .bind(&folder.label)
        .bind(i64::from(folder.is_primary_output))
        .bind(folder_access_mode_to_str(folder.access))
        .bind(folder.git_branch.as_deref())
        .bind(&folder.description)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

impl DaemonDb {
    // ─── PROJECTS & LINKED FOLDERS ──────────────────────────────────────────

    /// Lists all projects ordered by `updated_at_utc_ms DESC`, hydrating `linked_folders`.
    /// Note: `is_writable_on_disk` defaults to `access == FolderAccessMode::ReadWrite` and
    /// is refreshed live against the host filesystem by the HTTP route layer.
    pub async fn list_projects(&self) -> Result<Vec<Project>, ProjectsDbError> {
        let project_rows = sqlx::query(
            "SELECT id, name, description, root_path, asset_output_subdir,
                    core_instruction, created_at_utc_ms, updated_at_utc_ms
             FROM projects
             ORDER BY updated_at_utc_ms DESC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        if project_rows.is_empty() {
            return Ok(Vec::new());
        }

        let folder_rows = sqlx::query(
            "SELECT id, project_id, path, label, is_primary_output, access, git_branch, description
             FROM project_linked_folders
             ORDER BY is_primary_output DESC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        let mut folders_by_project: HashMap<String, Vec<LinkedFolder>> = HashMap::new();
        for row in &folder_rows {
            let project_id: String = row.try_get("project_id")?;
            let folder = row_to_linked_folder(row)?;
            folders_by_project
                .entry(project_id)
                .or_default()
                .push(folder);
        }

        let mut projects = Vec::with_capacity(project_rows.len());
        for row in &project_rows {
            let project_id: String = row.try_get("id")?;
            let linked_folders = folders_by_project.remove(&project_id).unwrap_or_default();
            projects.push(row_to_project(row, linked_folders)?);
        }

        Ok(projects)
    }

    /// Loads a single project and its linked folders by [`ProjectId`], or `None` if absent.
    pub async fn get_project(&self, id: &ProjectId) -> Result<Option<Project>, ProjectsDbError> {
        let project_row = sqlx::query(
            "SELECT id, name, description, root_path, asset_output_subdir,
                    core_instruction, created_at_utc_ms, updated_at_utc_ms
             FROM projects
             WHERE id = ?1",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;

        let Some(project_row) = project_row else {
            return Ok(None);
        };

        let folder_rows = sqlx::query(
            "SELECT id, path, label, is_primary_output, access, git_branch, description
             FROM project_linked_folders
             WHERE project_id = ?1
             ORDER BY is_primary_output DESC, id ASC",
        )
        .bind(id.as_str())
        .fetch_all(self.pool())
        .await?;

        let linked_folders = folder_rows
            .iter()
            .map(row_to_linked_folder)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(row_to_project(&project_row, linked_folders)?))
    }

    /// Creates a new project, its linked folders, and seeds empty bindings for both built-in
    /// Base Flows (`flw_single_agent` and `flw_software_team`) in a single SQLite transaction.
    pub async fn create_project(&self, project: &Project) -> Result<Project, ProjectsDbError> {
        let root_path = project.root_path.to_string_lossy().into_owned();
        let mut tx = self.pool().begin().await?;

        sqlx::query(
            "INSERT INTO projects (
                id, name, description, root_path, asset_output_subdir,
                core_instruction, created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(project.id.as_str())
        .bind(&project.name)
        .bind(&project.description)
        .bind(&root_path)
        .bind(&project.asset_output_subdir)
        .bind(&project.core_instruction)
        .bind(project.created_at_utc_ms)
        .bind(project.updated_at_utc_ms)
        .execute(&mut *tx)
        .await
        .map_err(map_project_write_error)?;

        insert_linked_folders_tx(&mut tx, &project.id, &project.linked_folders).await?;

        for flow_template_id in [FLOW_TEMPLATE_SINGLE_AGENT, FLOW_TEMPLATE_SOFTWARE_TEAM] {
            sqlx::query(
                "INSERT INTO project_flow_bindings (
                    project_id, flow_template_id, slot_assignments_json, updated_at_utc_ms
                 ) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(project.id.as_str())
            .bind(flow_template_id)
            .bind("{}")
            .bind(project.updated_at_utc_ms)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(project.clone())
    }

    /// Transactionally updates a project row and replaces its `project_linked_folders` rows.
    /// Returns `Ok(None)` if no project exists with `project.id`.
    pub async fn update_project(
        &self,
        project: &Project,
    ) -> Result<Option<Project>, ProjectsDbError> {
        let root_path = project.root_path.to_string_lossy().into_owned();
        let mut tx = self.pool().begin().await?;

        let existing_created_at: Option<i64> =
            sqlx::query_scalar("SELECT created_at_utc_ms FROM projects WHERE id = ?1")
                .bind(project.id.as_str())
                .fetch_optional(&mut *tx)
                .await?;

        let Some(created_at_utc_ms) = existing_created_at else {
            return Ok(None);
        };

        sqlx::query(
            "UPDATE projects
             SET name = ?1,
                 description = ?2,
                 root_path = ?3,
                 asset_output_subdir = ?4,
                 core_instruction = ?5,
                 updated_at_utc_ms = ?6
             WHERE id = ?7",
        )
        .bind(&project.name)
        .bind(&project.description)
        .bind(&root_path)
        .bind(&project.asset_output_subdir)
        .bind(&project.core_instruction)
        .bind(project.updated_at_utc_ms)
        .bind(project.id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(map_project_write_error)?;

        sqlx::query("DELETE FROM project_linked_folders WHERE project_id = ?1")
            .bind(project.id.as_str())
            .execute(&mut *tx)
            .await?;

        insert_linked_folders_tx(&mut tx, &project.id, &project.linked_folders).await?;

        tx.commit().await?;

        let mut updated = project.clone();
        updated.created_at_utc_ms = created_at_utc_ms;
        Ok(Some(updated))
    }

    /// Deletes project metadata from SQLite (never touches files on disk), cascading deletes
    /// to linked folders, specs, spec versions, flow bindings, and project-owned agents.
    pub async fn delete_project(&self, id: &ProjectId) -> Result<bool, ProjectsDbError> {
        let result = sqlx::query("DELETE FROM projects WHERE id = ?1")
            .bind(id.as_str())
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }

    // ─── PROJECT SPECS & VERSIONS ───────────────────────────────────────────

    /// Lists project specifications ordered by `updated_at_utc_ms DESC`.
    /// Excludes `ProjectSpecStatus::Archived` unless `include_archived` is `true`.
    pub async fn list_project_specs(
        &self,
        project_id: &ProjectId,
        include_archived: bool,
    ) -> Result<Vec<ProjectSpecSummary>, ProjectsDbError> {
        let rows = if include_archived {
            sqlx::query(
                "SELECT id, project_id, title, status, current_version, updated_at_utc_ms
                 FROM project_specs
                 WHERE project_id = ?1
                 ORDER BY updated_at_utc_ms DESC, id ASC",
            )
            .bind(project_id.as_str())
            .fetch_all(self.pool())
            .await?
        } else {
            sqlx::query(
                "SELECT id, project_id, title, status, current_version, updated_at_utc_ms
                 FROM project_specs
                 WHERE project_id = ?1 AND status != ?2
                 ORDER BY updated_at_utc_ms DESC, id ASC",
            )
            .bind(project_id.as_str())
            .bind(project_spec_status_to_str(ProjectSpecStatus::Archived))
            .fetch_all(self.pool())
            .await?
        };

        rows.iter().map(row_to_spec_summary).collect()
    }

    /// Transactionally inserts a new project spec and its initial version (`v1`).
    pub async fn create_project_spec(
        &self,
        summary: &ProjectSpecSummary,
        version1: &ProjectSpecVersion,
    ) -> Result<ProjectSpecDetail, ProjectsDbError> {
        let mut tx = self.pool().begin().await?;

        sqlx::query(
            "INSERT INTO project_specs (
                id, project_id, title, status, current_version, created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(summary.id.as_str())
        .bind(summary.project_id.as_str())
        .bind(&summary.title)
        .bind(project_spec_status_to_str(summary.status))
        .bind(i64::from(summary.current_version))
        .bind(version1.created_at_utc_ms)
        .bind(summary.updated_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO project_spec_versions (
                id, spec_id, version, markdown_body, author_label, created_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&version1.id)
        .bind(version1.spec_id.as_str())
        .bind(i64::from(version1.version))
        .bind(&version1.markdown_body)
        .bind(&version1.author_label)
        .bind(version1.created_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        Ok(ProjectSpecDetail {
            spec: summary.clone(),
            versions: vec![version1.clone()],
        })
    }

    /// Loads a project spec summary along with all append-only versions ordered by `version ASC`.
    pub async fn get_project_spec_detail(
        &self,
        spec_id: &SpecId,
    ) -> Result<Option<ProjectSpecDetail>, ProjectsDbError> {
        let spec_row = sqlx::query(
            "SELECT id, project_id, title, status, current_version, updated_at_utc_ms
             FROM project_specs
             WHERE id = ?1",
        )
        .bind(spec_id.as_str())
        .fetch_optional(self.pool())
        .await?;

        let Some(spec_row) = spec_row else {
            return Ok(None);
        };

        let spec = row_to_spec_summary(&spec_row)?;

        let version_rows = sqlx::query(
            "SELECT id, spec_id, version, markdown_body, author_label, created_at_utc_ms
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

    /// Atomically updates a spec's metadata and, when `new_markdown` is provided, increments
    /// `current_version` and appends a new immutable row to `project_spec_versions`.
    pub async fn update_project_spec(
        &self,
        spec_id: &SpecId,
        title: Option<String>,
        status: Option<ProjectSpecStatus>,
        new_markdown: Option<(String, String)>,
        now_ms: i64,
    ) -> Result<Option<ProjectSpecDetail>, ProjectsDbError> {
        let mut tx = self.pool().begin().await?;

        let existing_row = sqlx::query(
            "SELECT id, project_id, title, status, current_version, updated_at_utc_ms
             FROM project_specs
             WHERE id = ?1",
        )
        .bind(spec_id.as_str())
        .fetch_optional(&mut *tx)
        .await?;

        let Some(existing_row) = existing_row else {
            return Ok(None);
        };

        let existing = row_to_spec_summary(&existing_row)?;
        let next_title = title.unwrap_or(existing.title);
        let next_status = status.unwrap_or(existing.status);
        let next_version = if new_markdown.is_some() {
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

        if let Some((markdown_body, author_label)) = new_markdown {
            let version_id = generate_spec_version_id();
            sqlx::query(
                "INSERT INTO project_spec_versions (
                    id, spec_id, version, markdown_body, author_label, created_at_utc_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(&version_id)
            .bind(spec_id.as_str())
            .bind(i64::from(next_version))
            .bind(&markdown_body)
            .bind(&author_label)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        }

        let version_rows = sqlx::query(
            "SELECT id, spec_id, version, markdown_body, author_label, created_at_utc_ms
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
                project_id: existing.project_id,
                title: next_title,
                status: next_status,
                current_version: next_version,
                updated_at_utc_ms: now_ms,
            },
            versions,
        }))
    }

    // ─── BASE FLOW BINDINGS ─────────────────────────────────────────────────

    /// Returns all persisted Base Flow slot bindings for `project_id`.
    pub async fn get_project_flow_bindings(
        &self,
        project_id: &ProjectId,
    ) -> Result<Vec<ProjectFlowBinding>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT project_id, flow_template_id, slot_assignments_json, updated_at_utc_ms
             FROM project_flow_bindings
             WHERE project_id = ?1
             ORDER BY flow_template_id ASC",
        )
        .bind(project_id.as_str())
        .fetch_all(self.pool())
        .await?;

        rows.iter().map(row_to_flow_binding).collect()
    }

    /// Inserts or updates a project's slot assignments for a Base Flow template.
    pub async fn upsert_project_flow_binding(
        &self,
        binding: &ProjectFlowBinding,
    ) -> Result<ProjectFlowBinding, ProjectsDbError> {
        let slot_assignments_json = serde_json::to_string(&binding.slot_assignments)?;

        sqlx::query(
            "INSERT INTO project_flow_bindings (
                project_id, flow_template_id, slot_assignments_json, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(project_id, flow_template_id) DO UPDATE SET
                slot_assignments_json = excluded.slot_assignments_json,
                updated_at_utc_ms = excluded.updated_at_utc_ms",
        )
        .bind(binding.project_id.as_str())
        .bind(binding.flow_template_id.as_str())
        .bind(&slot_assignments_json)
        .bind(binding.updated_at_utc_ms)
        .execute(self.pool())
        .await?;

        Ok(binding.clone())
    }

    /// Finds every `(project_id, project_name, flow_template_id, slot_key)` referencing `agent_id`.
    pub async fn find_agent_flow_usages(
        &self,
        agent_id: &AgentId,
    ) -> Result<Vec<AgentUsageReference>, ProjectsDbError> {
        let rows = sqlx::query(
            "SELECT b.project_id, p.name AS project_name, b.flow_template_id, b.slot_assignments_json
             FROM project_flow_bindings AS b
             INNER JOIN projects AS p ON p.id = b.project_id
             ORDER BY p.name ASC, b.project_id ASC, b.flow_template_id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        let mut usages = Vec::new();
        for row in &rows {
            let project_id: String = row.try_get("project_id")?;
            let project_name: String = row.try_get("project_name")?;
            let flow_template_id: String = row.try_get("flow_template_id")?;
            let slot_assignments_json: String = row.try_get("slot_assignments_json")?;

            let slot_assignments: BTreeMap<String, AgentId> =
                serde_json::from_str(&slot_assignments_json)?;

            for (slot_key, assigned_agent_id) in slot_assignments {
                if &assigned_agent_id == agent_id {
                    usages.push(AgentUsageReference {
                        project_id: ProjectId::new(project_id.clone()),
                        project_name: project_name.clone(),
                        flow_template_id: FlowTemplateId::new(flow_template_id.clone()),
                        slot_key,
                    });
                }
            }
        }

        Ok(usages)
    }

    // ─── AGENT PROFILES ─────────────────────────────────────────────────────

    /// Lists agent profiles ordered by `name_lower ASC`.
    /// When `project_id` is `None`, returns global agents (`project_id IS NULL`).
    /// When `project_id` is `Some(pid)`, returns global agents plus agents owned by `pid`.
    pub async fn list_agents(
        &self,
        project_id: Option<&ProjectId>,
    ) -> Result<Vec<AgentProfile>, ProjectsDbError> {
        let rows = match project_id {
            None => {
                sqlx::query(
                    "SELECT a.id, a.project_id, a.name, a.role, a.avatar_cas_hash,
                            a.runtime_json, a.output_contract_json, a.budgets_json,
                            m.ui_meta_json, a.created_at_utc_ms, a.updated_at_utc_ms
                     FROM agent_profiles AS a
                     LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
                     WHERE a.project_id IS NULL
                     ORDER BY a.name_lower ASC, a.id ASC",
                )
                .fetch_all(self.pool())
                .await?
            }
            Some(pid) => {
                sqlx::query(
                    "SELECT a.id, a.project_id, a.name, a.role, a.avatar_cas_hash,
                            a.runtime_json, a.output_contract_json, a.budgets_json,
                            m.ui_meta_json, a.created_at_utc_ms, a.updated_at_utc_ms
                     FROM agent_profiles AS a
                     LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
                     WHERE a.project_id IS NULL OR a.project_id = ?1
                     ORDER BY a.name_lower ASC, a.id ASC",
                )
                .bind(pid.as_str())
                .fetch_all(self.pool())
                .await?
            }
        };

        rows.iter().map(row_to_agent_profile).collect()
    }

    /// Loads an [`AgentProfile`] by [`AgentId`], or `None` if absent.
    pub async fn get_agent(&self, id: &AgentId) -> Result<Option<AgentProfile>, ProjectsDbError> {
        let row = sqlx::query(
            "SELECT a.id, a.project_id, a.name, a.role, a.avatar_cas_hash,
                    a.runtime_json, a.output_contract_json, a.budgets_json,
                    m.ui_meta_json, a.created_at_utc_ms, a.updated_at_utc_ms
             FROM agent_profiles AS a
             LEFT JOIN agent_ui_metadata AS m ON m.agent_id = a.id
             WHERE a.id = ?1",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;

        match row {
            Some(ref r) => Ok(Some(row_to_agent_profile(r)?)),
            None => Ok(None),
        }
    }

    async fn insert_agent_internal(
        &self,
        profile: &AgentProfile,
        ignore_conflicts: bool,
    ) -> Result<bool, ProjectsDbError> {
        let runtime_json = serde_json::to_string(&profile.runtime)?;
        let output_contract_json = serde_json::to_string(&profile.output_contract)?;
        let budgets_json = serde_json::to_string(&profile.budgets)?;
        let ui_meta_json = match &profile.ui_meta {
            Some(meta) => Some(serde_json::to_string(meta)?),
            None => None,
        };

        let mut tx = self.pool().begin().await?;

        let sql = if ignore_conflicts {
            "INSERT OR IGNORE INTO agent_profiles (
                id, project_id, name, role, avatar_cas_hash,
                runtime_json, output_contract_json, budgets_json,
                created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
        } else {
            "INSERT INTO agent_profiles (
                id, project_id, name, role, avatar_cas_hash,
                runtime_json, output_contract_json, budgets_json,
                created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
        };

        let result = sqlx::query(sql)
            .bind(profile.id.as_str())
            .bind(profile.project_id.as_ref().map(ProjectId::as_str))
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

        let inserted = result.rows_affected() > 0;
        if inserted && let Some(ref meta_json) = ui_meta_json {
            sqlx::query(
                "INSERT INTO agent_ui_metadata (agent_id, ui_meta_json)
                 VALUES (?1, ?2)
                 ON CONFLICT(agent_id) DO UPDATE SET ui_meta_json = excluded.ui_meta_json",
            )
            .bind(profile.id.as_str())
            .bind(meta_json)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(inserted)
    }

    /// Inserts a new [`AgentProfile`], mapping case-insensitive name collisions to
    /// [`ProjectsDbError::DuplicateAgentName`].
    pub async fn create_agent(
        &self,
        profile: &AgentProfile,
    ) -> Result<AgentProfile, ProjectsDbError> {
        let _ = self.insert_agent_internal(profile, false).await?;
        Ok(profile.clone())
    }

    /// Idempotently inserts a pre-configured [`AgentProfile`] if neither its `id` nor
    /// case-insensitive `name` already exists in the target scope. Returns `true` if inserted.
    pub async fn insert_seeded_agent(
        &self,
        profile: &AgentProfile,
    ) -> Result<bool, ProjectsDbError> {
        self.insert_agent_internal(profile, true).await
    }

    /// Updates an existing [`AgentProfile`], preserving its `created_at_utc_ms` and mapping
    /// case-insensitive name collisions to [`ProjectsDbError::DuplicateAgentName`].
    pub async fn update_agent(
        &self,
        profile: &AgentProfile,
    ) -> Result<Option<AgentProfile>, ProjectsDbError> {
        let runtime_json = serde_json::to_string(&profile.runtime)?;
        let output_contract_json = serde_json::to_string(&profile.output_contract)?;
        let budgets_json = serde_json::to_string(&profile.budgets)?;
        let ui_meta_json = match &profile.ui_meta {
            Some(meta) => Some(serde_json::to_string(meta)?),
            None => None,
        };

        let mut tx = self.pool().begin().await?;

        let existing_created_at: Option<i64> =
            sqlx::query_scalar("SELECT created_at_utc_ms FROM agent_profiles WHERE id = ?1")
                .bind(profile.id.as_str())
                .fetch_optional(&mut *tx)
                .await?;

        let Some(created_at_utc_ms) = existing_created_at else {
            return Ok(None);
        };

        sqlx::query(
            "UPDATE agent_profiles
             SET project_id = ?1,
                 name = ?2,
                 role = ?3,
                 avatar_cas_hash = ?4,
                 runtime_json = ?5,
                 output_contract_json = ?6,
                 budgets_json = ?7,
                 updated_at_utc_ms = ?8
             WHERE id = ?9",
        )
        .bind(profile.project_id.as_ref().map(ProjectId::as_str))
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

        match ui_meta_json {
            Some(ref meta_json) => {
                sqlx::query(
                    "INSERT INTO agent_ui_metadata (agent_id, ui_meta_json)
                     VALUES (?1, ?2)
                     ON CONFLICT(agent_id) DO UPDATE SET ui_meta_json = excluded.ui_meta_json",
                )
                .bind(profile.id.as_str())
                .bind(meta_json)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query("DELETE FROM agent_ui_metadata WHERE agent_id = ?1")
                    .bind(profile.id.as_str())
                    .execute(&mut *tx)
                    .await?;
            }
        }

        tx.commit().await?;

        let mut updated = profile.clone();
        updated.created_at_utc_ms = created_at_utc_ms;
        Ok(Some(updated))
    }

    /// Deletes an [`AgentProfile`] by [`AgentId`]. Returns `true` if a row was removed.
    pub async fn delete_agent(&self, id: &AgentId) -> Result<bool, ProjectsDbError> {
        let result = sqlx::query("DELETE FROM agent_profiles WHERE id = ?1")
            .bind(id.as_str())
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        CliProviderId, DEFAULT_CORE_INSTRUCTION, EffortLevel, ToolPermissions,
        generate_linked_folder_id,
    };
    use tempfile::TempDir;

    use super::*;

    fn sample_project(name: &str, root: &str, ts_ms: i64) -> Project {
        let root_path = PathBuf::from(root);
        Project {
            id: ProjectId::generate(),
            name: name.to_owned(),
            description: format!("Description for {name}"),
            root_path: root_path.clone(),
            asset_output_subdir: "outputs".to_owned(),
            linked_folders: vec![
                LinkedFolder {
                    id: generate_linked_folder_id(),
                    path: root_path,
                    label: "Primary Workspace".to_owned(),
                    is_primary_output: true,
                    access: FolderAccessMode::ReadWrite,
                    is_writable_on_disk: true,
                    git_branch: Some("main".to_owned()),
                    description: "Root deliverable directory".to_owned(),
                },
                LinkedFolder {
                    id: generate_linked_folder_id(),
                    path: PathBuf::from(format!("{root}-docs")),
                    label: "Reference Docs".to_owned(),
                    is_primary_output: false,
                    access: FolderAccessMode::ReadOnly,
                    is_writable_on_disk: false,
                    git_branch: None,
                    description: "Read-only architecture references".to_owned(),
                },
            ],
            core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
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
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortLevel::High),
                system_prompt: "Write strictly typed Rust.".to_owned(),
                main_prompt: "Implement {{brief}}".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: true,
                    web: false,
                    library_item_ids: vec!["skill_rust".to_owned()],
                },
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
    async fn migration_is_idempotent_across_reconnects() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db1 = DaemonDb::connect(tmp.path()).await?;
        let project = sample_project("Idempotent", "/tmp/prometheon-idem", 1_700_000_000_000);
        db1.create_project(&project).await?;
        db1.pool().close().await;

        let db2 = DaemonDb::connect(tmp.path()).await?;
        let fetched = db2.get_project(&project.id).await?;
        assert_eq!(fetched, Some(project));

        Ok(())
    }

    #[tokio::test]
    async fn project_crud_seeds_base_flows_rejects_duplicate_root_and_cascades_delete()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = DaemonDb::connect(tmp.path()).await?;

        let p1 = sample_project("Alpha", "/tmp/prometheon-alpha", 1_000);
        let p2 = sample_project("Beta", "/tmp/prometheon-beta", 2_000);

        db.create_project(&p1).await?;
        db.create_project(&p2).await?;

        // List ordered by updated_at_utc_ms DESC (p2 before p1).
        let listed = db.list_projects().await?;
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, p2.id);
        assert_eq!(listed[1].id, p1.id);
        assert_eq!(listed[1].linked_folders.len(), 2);
        assert!(listed[1].linked_folders[0].is_primary_output);
        assert!(listed[1].linked_folders[0].is_writable_on_disk);
        assert!(!listed[1].linked_folders[1].is_writable_on_disk);

        // Auto-seeded 2 base flow bindings with empty slot assignments.
        let bindings = db.get_project_flow_bindings(&p1.id).await?;
        assert_eq!(bindings.len(), 2);
        assert_eq!(
            bindings[0].flow_template_id.as_str(),
            FLOW_TEMPLATE_SINGLE_AGENT
        );
        assert!(bindings[0].slot_assignments.is_empty());
        assert_eq!(
            bindings[1].flow_template_id.as_str(),
            FLOW_TEMPLATE_SOFTWARE_TEAM
        );
        assert!(bindings[1].slot_assignments.is_empty());

        // Duplicate root_path rejected with DuplicateProjectRootPath (both create and update).
        let dup_root = sample_project("Alpha Clone", "/tmp/prometheon-alpha", 3_000);
        let dup_err = db.create_project(&dup_root).await;
        assert!(matches!(
            dup_err,
            Err(ProjectsDbError::DuplicateProjectRootPath)
        ));

        let mut p2_collide = p2.clone();
        p2_collide.root_path = p1.root_path.clone();
        assert!(matches!(
            db.update_project(&p2_collide).await,
            Err(ProjectsDbError::DuplicateProjectRootPath)
        ));

        // Update project metadata + replace linked folders.
        let mut updated_p1 = p1.clone();
        updated_p1.name = "Alpha Updated".to_owned();
        updated_p1.updated_at_utc_ms = 5_000;
        updated_p1.linked_folders.truncate(1);
        let updated = db.update_project(&updated_p1).await?;
        assert_eq!(updated, Some(updated_p1.clone()));
        let reloaded = db.get_project(&p1.id).await?;
        assert_eq!(reloaded, Some(updated_p1));

        // Update non-existent project returns Ok(None).
        let ghost = sample_project("Ghost", "/tmp/prometheon-ghost", 6_000);
        assert_eq!(db.update_project(&ghost).await?, None);

        // Attach a spec, a project-owned agent, and a global agent before cascade delete.
        let spec_id = SpecId::generate();
        let spec_summary = ProjectSpecSummary {
            id: spec_id.clone(),
            project_id: p1.id.clone(),
            title: "Cascade Spec".to_owned(),
            status: ProjectSpecStatus::Draft,
            current_version: 1,
            updated_at_utc_ms: 5_100,
        };
        let spec_v1 = ProjectSpecVersion {
            id: generate_spec_version_id(),
            spec_id: spec_id.clone(),
            version: 1,
            markdown_body: "# Spec".to_owned(),
            author_label: "user".to_owned(),
            created_at_utc_ms: 5_100,
        };
        db.create_project_spec(&spec_summary, &spec_v1).await?;

        let proj_agent = sample_agent("Local Helper", Some(p1.id.clone()), 5_200)?;
        let global_agent = sample_agent("Global Worker", None, 5_300)?;
        db.create_agent(&proj_agent).await?;
        db.create_agent(&global_agent).await?;

        // Delete p1 cascades to linked_folders, specs, versions, flow_bindings, project-owned agents.
        assert!(db.delete_project(&p1.id).await?);
        assert!(!db.delete_project(&p1.id).await?);
        assert_eq!(db.get_project(&p1.id).await?, None);
        assert!(db.get_project_flow_bindings(&p1.id).await?.is_empty());
        assert_eq!(db.get_project_spec_detail(&spec_id).await?, None);
        assert_eq!(db.get_agent(&proj_agent.id).await?, None);

        let orphan_folders: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM project_linked_folders WHERE project_id = ?1")
                .bind(p1.id.as_str())
                .fetch_one(db.pool())
                .await?;
        let orphan_versions: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM project_spec_versions WHERE spec_id = ?1")
                .bind(spec_id.as_str())
                .fetch_one(db.pool())
                .await?;
        assert_eq!(orphan_folders, 0);
        assert_eq!(orphan_versions, 0);

        // Global agent survives project deletion.
        assert_eq!(db.get_agent(&global_agent.id).await?, Some(global_agent));

        Ok(())
    }

    #[tokio::test]
    async fn specs_append_versions_preserve_history_and_filter_archived()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = DaemonDb::connect(tmp.path()).await?;

        let project = sample_project("Specs Workspace", "/tmp/prometheon-specs", 1_000);
        db.create_project(&project).await?;

        let spec_id = SpecId::generate();
        let summary = ProjectSpecSummary {
            id: spec_id.clone(),
            project_id: project.id.clone(),
            title: "Product Spec".to_owned(),
            status: ProjectSpecStatus::Draft,
            current_version: 1,
            updated_at_utc_ms: 1_100,
        };
        let v1 = ProjectSpecVersion {
            id: generate_spec_version_id(),
            spec_id: spec_id.clone(),
            version: 1,
            markdown_body: "# Version 1\nInitial draft.".to_owned(),
            author_label: "user".to_owned(),
            created_at_utc_ms: 1_100,
        };

        let created = db.create_project_spec(&summary, &v1).await?;
        assert_eq!(created.spec.current_version, 1);
        assert_eq!(created.versions.len(), 1);
        assert_eq!(created.versions[0], v1);

        // Edit markdown appends v2 while preserving v1 untouched.
        let edited = db
            .update_project_spec(
                &spec_id,
                Some("Product Spec Revised".to_owned()),
                Some(ProjectSpecStatus::InProgress),
                Some((
                    "# Version 2\nExpanded architecture.".to_owned(),
                    "run_01JXYZ".to_owned(),
                )),
                2_200,
            )
            .await?
            .ok_or("spec should exist")?;

        assert_eq!(edited.spec.title, "Product Spec Revised");
        assert_eq!(edited.spec.status, ProjectSpecStatus::InProgress);
        assert_eq!(edited.spec.current_version, 2);
        assert_eq!(edited.versions.len(), 2);
        assert_eq!(edited.versions[0], v1);
        assert_eq!(edited.versions[1].version, 2);
        assert_eq!(
            edited.versions[1].markdown_body,
            "# Version 2\nExpanded architecture."
        );
        assert_eq!(edited.versions[1].author_label, "run_01JXYZ");
        assert!(edited.versions[1].id.starts_with("spv_"));

        // Metadata-only edit does not create a new version.
        let status_only = db
            .update_project_spec(&spec_id, None, Some(ProjectSpecStatus::Done), None, 3_300)
            .await?
            .ok_or("spec should exist")?;
        assert_eq!(status_only.spec.current_version, 2);
        assert_eq!(status_only.versions.len(), 2);
        assert_eq!(status_only.spec.status, ProjectSpecStatus::Done);

        // Create a second spec and archive it to test archived filtering.
        let archived_id = SpecId::generate();
        let archived_summary = ProjectSpecSummary {
            id: archived_id.clone(),
            project_id: project.id.clone(),
            title: "Deprecated Spec".to_owned(),
            status: ProjectSpecStatus::Archived,
            current_version: 1,
            updated_at_utc_ms: 4_400,
        };
        let archived_v1 = ProjectSpecVersion {
            id: generate_spec_version_id(),
            spec_id: archived_id,
            version: 1,
            markdown_body: "# Old".to_owned(),
            author_label: "user".to_owned(),
            created_at_utc_ms: 4_400,
        };
        db.create_project_spec(&archived_summary, &archived_v1)
            .await?;

        let active_only = db.list_project_specs(&project.id, false).await?;
        assert_eq!(active_only.len(), 1);
        assert_eq!(active_only[0].id, spec_id);

        let all_specs = db.list_project_specs(&project.id, true).await?;
        assert_eq!(all_specs.len(), 2);
        assert_eq!(all_specs[0].status, ProjectSpecStatus::Archived);
        assert_eq!(all_specs[1].id, spec_id);

        // Updating a non-existent spec returns Ok(None).
        assert_eq!(
            db.update_project_spec(
                &SpecId::generate(),
                Some("Missing".to_owned()),
                None,
                None,
                5_000
            )
            .await?,
            None
        );

        Ok(())
    }

    #[tokio::test]
    async fn agent_case_insensitive_uniqueness_across_global_and_project_scopes()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = DaemonDb::connect(tmp.path()).await?;

        let p1 = sample_project("Project One", "/tmp/prometheon-ag-1", 1_000);
        let p2 = sample_project("Project Two", "/tmp/prometheon-ag-2", 1_100);
        db.create_project(&p1).await?;
        db.create_project(&p2).await?;

        // Global scope uniqueness: "Backend Dev" vs "backend dev" -> DuplicateAgentName.
        let global_dev = sample_agent("Backend Dev", None, 2_000)?;
        db.create_agent(&global_dev).await?;

        let dup_global = sample_agent("backend dev", None, 2_100)?;
        assert!(matches!(
            db.create_agent(&dup_global).await,
            Err(ProjectsDbError::DuplicateAgentName)
        ));

        // Partial unique index idx_agents_project_name allows project-scoped agent with same name
        // as global agent, and rejects case-insensitive duplicate within the same project.
        let p1_dev = sample_agent("Backend Dev", Some(p1.id.clone()), 2_200)?;
        db.create_agent(&p1_dev).await?;

        let dup_p1_dev = sample_agent("BACKEND DEV", Some(p1.id.clone()), 2_300)?;
        assert!(matches!(
            db.create_agent(&dup_p1_dev).await,
            Err(ProjectsDbError::DuplicateAgentName)
        ));

        // Different project can also have its own "backend dev".
        let p2_dev = sample_agent("backend dev", Some(p2.id.clone()), 2_400)?;
        db.create_agent(&p2_dev).await?;

        // Another global agent can be created, and renaming it to collide with global_dev fails.
        let mut global_qa = sample_agent("QA Lead", None, 2_500)?;
        db.create_agent(&global_qa).await?;

        let mut colliding_update = global_qa.clone();
        colliding_update.name = "bAcKeNd DeV".to_owned();
        colliding_update.updated_at_utc_ms = 2_600;
        assert!(matches!(
            db.update_agent(&colliding_update).await,
            Err(ProjectsDbError::DuplicateAgentName)
        ));

        // In-place case change on the same agent succeeds and preserves created_at_utc_ms.
        global_qa.name = "qa lead".to_owned();
        global_qa.updated_at_utc_ms = 2_700;
        let updated = db
            .update_agent(&global_qa)
            .await?
            .ok_or("global_qa should exist")?;
        assert_eq!(updated.name, "qa lead");
        assert_eq!(updated.created_at_utc_ms, 2_500);

        // Scope listing checks + name_lower ASC ordering.
        let globals = db.list_agents(None).await?;
        assert_eq!(globals.len(), 2);
        assert_eq!(globals[0].id, global_dev.id);
        assert_eq!(globals[1].id, global_qa.id);

        let p1_visible = db.list_agents(Some(&p1.id)).await?;
        assert_eq!(p1_visible.len(), 3);
        assert!(p1_visible.iter().any(|a| a.id == p1_dev.id));
        assert!(!p1_visible.iter().any(|a| a.id == p2_dev.id));

        assert!(db.delete_agent(&p2_dev.id).await?);
        assert!(!db.delete_agent(&p2_dev.id).await?);
        assert_eq!(db.update_agent(&p2_dev).await?, None);

        Ok(())
    }

    #[tokio::test]
    async fn find_agent_flow_usages_tracks_bind_and_unbind()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = DaemonDb::connect(tmp.path()).await?;

        let project_a = sample_project("Core Platform", "/tmp/prometheon-usages-a", 1_000);
        let project_b = sample_project("Design Studio", "/tmp/prometheon-usages-b", 1_050);
        db.create_project(&project_a).await?;
        db.create_project(&project_b).await?;

        let worker = sample_agent("Coder", None, 1_100)?;
        db.create_agent(&worker).await?;

        // Initially unbound.
        assert!(db.find_agent_flow_usages(&worker.id).await?.is_empty());

        // Bind worker across both projects & both base flows.
        let mut single_slots = HashMap::new();
        single_slots.insert("worker".to_owned(), worker.id.clone());
        db.upsert_project_flow_binding(&ProjectFlowBinding {
            project_id: project_a.id.clone(),
            flow_template_id: FlowTemplateId::new(FLOW_TEMPLATE_SINGLE_AGENT),
            slot_assignments: single_slots.clone(),
            updated_at_utc_ms: 2_000,
        })
        .await?;

        let mut team_slots = HashMap::new();
        team_slots.insert("developer".to_owned(), worker.id.clone());
        db.upsert_project_flow_binding(&ProjectFlowBinding {
            project_id: project_a.id.clone(),
            flow_template_id: FlowTemplateId::new(FLOW_TEMPLATE_SOFTWARE_TEAM),
            slot_assignments: team_slots,
            updated_at_utc_ms: 2_100,
        })
        .await?;

        db.upsert_project_flow_binding(&ProjectFlowBinding {
            project_id: project_b.id.clone(),
            flow_template_id: FlowTemplateId::new(FLOW_TEMPLATE_SINGLE_AGENT),
            slot_assignments: single_slots,
            updated_at_utc_ms: 2_200,
        })
        .await?;

        let usages = db.find_agent_flow_usages(&worker.id).await?;
        assert_eq!(
            usages,
            vec![
                AgentUsageReference {
                    project_id: project_a.id.clone(),
                    project_name: "Core Platform".to_owned(),
                    flow_template_id: FlowTemplateId::new(FLOW_TEMPLATE_SINGLE_AGENT),
                    slot_key: "worker".to_owned(),
                },
                AgentUsageReference {
                    project_id: project_a.id.clone(),
                    project_name: "Core Platform".to_owned(),
                    flow_template_id: FlowTemplateId::new(FLOW_TEMPLATE_SOFTWARE_TEAM),
                    slot_key: "developer".to_owned(),
                },
                AgentUsageReference {
                    project_id: project_b.id.clone(),
                    project_name: "Design Studio".to_owned(),
                    flow_template_id: FlowTemplateId::new(FLOW_TEMPLATE_SINGLE_AGENT),
                    slot_key: "worker".to_owned(),
                },
            ]
        );

        // Unbind all slots -> usages becomes empty.
        for (pid, template_id) in [
            (&project_a.id, FLOW_TEMPLATE_SINGLE_AGENT),
            (&project_a.id, FLOW_TEMPLATE_SOFTWARE_TEAM),
            (&project_b.id, FLOW_TEMPLATE_SINGLE_AGENT),
        ] {
            db.upsert_project_flow_binding(&ProjectFlowBinding {
                project_id: pid.clone(),
                flow_template_id: FlowTemplateId::new(template_id),
                slot_assignments: HashMap::new(),
                updated_at_utc_ms: 3_000,
            })
            .await?;
        }

        assert!(db.find_agent_flow_usages(&worker.id).await?.is_empty());

        Ok(())
    }
}
