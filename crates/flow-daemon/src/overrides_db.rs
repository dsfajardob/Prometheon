#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    AgentId, AgentOverride, PluginAgentSwitchValues, PluginId, PluginOverride,
    ProjectAgentOverride, ProjectAgentOverrideRow, ProjectAgentOverrideUpdate, ProjectSettingsFile,
};
use sqlx::{Executor, Row, Sqlite, sqlite::SqliteRow};

use crate::{db::WorkspaceDb, error::DaemonError, stored_files::prepare_project_settings_file};

/// Scope key stored in `project_agent_overrides` for project-wide (`__all__`) agent defaults.
pub const ALL_AGENTS_SCOPE_KEY: &str = "__all__";

/// Optimistic-concurrency conflict details when `expected_revision` does not match the row.
#[derive(Debug)]
pub struct OverrideRevisionConflict {
    pub scope_key: String,
    pub expected_revision: u32,
    pub current_revision: u32,
    pub current_row: Option<ProjectAgentOverrideRow>,
}

/// Persistence failure for `PUT /api/projects/{id}/agent-overrides`.
#[derive(Debug)]
pub enum UpsertOverrideError {
    RevisionConflict(Box<OverrideRevisionConflict>),
    Db(DaemonError),
}

impl From<sqlx::Error> for UpsertOverrideError {
    fn from(err: sqlx::Error) -> Self {
        Self::Db(DaemonError::from(err))
    }
}

impl From<serde_json::Error> for UpsertOverrideError {
    fn from(err: serde_json::Error) -> Self {
        Self::Db(DaemonError::from(err))
    }
}

/// Returns the canonical `scope_key` for an optional [`AgentId`] (`None` maps to `"__all__"`).
#[must_use]
pub fn scope_key_for(agent_id: Option<&AgentId>) -> String {
    agent_id.map_or_else(
        || ALL_AGENTS_SCOPE_KEY.to_owned(),
        |id| id.as_str().to_owned(),
    )
}

/// Performs a sparse field-by-field merge of `patch` onto `base` (`Some(...)` overwrites).
#[must_use]
pub fn merge_agent_override(base: &AgentOverride, patch: &AgentOverride) -> AgentOverride {
    macro_rules! pick {
        ($f:ident) => {
            patch.$f.clone().or_else(|| base.$f.clone())
        };
    }
    let mut legacy_fields = base.legacy_fields.clone();
    legacy_fields.extend(patch.legacy_fields.clone());
    AgentOverride {
        provider: pick!(provider),
        model: pick!(model),
        effort: pick!(effort),
        temperature: patch.temperature.or(base.temperature),
        system_prompt: pick!(system_prompt),
        main_prompt: pick!(main_prompt),
        tools: pick!(tools),
        sub_agents: patch.sub_agents.or(base.sub_agents),
        items_added: pick!(items_added),
        items_removed: pick!(items_removed),
        budgets: pick!(budgets),
        fallback_models: pick!(fallback_models),
        fallbacks: pick!(fallbacks),
        fallback_when_judging: patch.fallback_when_judging.or(base.fallback_when_judging),
        context_mode: patch.context_mode.or(base.context_mode),
        env_names: pick!(env_names),
        enabled: patch.enabled.or(base.enabled),
        plugins: merge_plugin_overrides(base.plugins.as_ref(), patch.plugins.as_ref()),
        asset_output_path: pick!(asset_output_path),
        legacy_fields,
    }
}

/// Merges plugin changes per plugin id: `enabled` and `context_providers` from the patch, else
/// from the base; settings and switches key by key.
pub(crate) fn merge_plugin_overrides(
    base: Option<&BTreeMap<PluginId, PluginOverride>>,
    patch: Option<&BTreeMap<PluginId, PluginOverride>>,
) -> Option<BTreeMap<PluginId, PluginOverride>> {
    let (Some(base), Some(patch)) = (base, patch) else {
        return patch.or(base).cloned();
    };
    let mut out = base.clone();
    for (id, p) in patch {
        let b = out.entry(id.clone()).or_default();
        b.enabled = p.enabled.or(b.enabled);
        if let Some(settings) = &p.settings {
            b.settings
                .get_or_insert_with(BTreeMap::new)
                .extend(settings.clone());
        }
        if p.context_providers.is_some() {
            b.context_providers.clone_from(&p.context_providers);
        }
        if let Some(switches) = &p.switches {
            b.switches
                .get_or_insert_with(PluginAgentSwitchValues::default)
                .0
                .extend(switches.0.clone());
        }
    }
    Some(out)
}

/// Returns `true` when every field on `ov` is `None`.
#[must_use]
pub fn is_empty_override(ov: &AgentOverride) -> bool {
    let AgentOverride {
        provider,
        model,
        effort,
        temperature,
        system_prompt,
        main_prompt,
        tools,
        sub_agents,
        items_added,
        items_removed,
        budgets,
        fallback_models,
        fallbacks,
        fallback_when_judging,
        context_mode,
        env_names,
        enabled,
        plugins,
        asset_output_path,
        legacy_fields,
    } = ov;
    provider.is_none()
        && model.is_none()
        && effort.is_none()
        && temperature.is_none()
        && system_prompt.is_none()
        && main_prompt.is_none()
        && tools.is_none()
        && sub_agents.is_none()
        && items_added.is_none()
        && items_removed.is_none()
        && budgets.is_none()
        && fallback_models.is_none()
        && fallbacks.is_none()
        && fallback_when_judging.is_none()
        && context_mode.is_none()
        && env_names.is_none()
        && enabled.is_none()
        && plugins.is_none()
        && asset_output_path.is_none()
        && legacy_fields.is_empty()
}

fn row_to_override(row: &SqliteRow) -> Result<ProjectAgentOverrideRow, DaemonError> {
    let scope_key: String = row.try_get("scope_key")?;
    let agent_id_raw: Option<String> = row.try_get("agent_id")?;
    let override_json: String = row.try_get("override_json")?;
    let revision_raw: i64 = row.try_get("revision")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;
    let revision = u32::try_from(revision_raw).map_err(|_| {
        DaemonError::Database(format!("invalid override revision '{revision_raw}'"))
    })?;
    Ok(ProjectAgentOverrideRow {
        scope_key,
        agent_id: agent_id_raw.map(AgentId::new),
        override_patch: serde_json::from_str(&override_json)?,
        revision,
        updated_at_utc_ms,
    })
}

fn split_override_rows(
    rows: Vec<ProjectAgentOverrideRow>,
) -> (
    Option<ProjectAgentOverrideRow>,
    Vec<ProjectAgentOverrideRow>,
) {
    let (mut all_agents, mut per_agent) = (None, Vec::new());
    for row in rows {
        if row.scope_key == ALL_AGENTS_SCOPE_KEY {
            all_agents = Some(row);
        } else {
            per_agent.push(row);
        }
    }
    (all_agents, per_agent)
}

async fn fetch_all_overrides<'e, E>(
    executor: E,
) -> Result<
    (
        Option<ProjectAgentOverrideRow>,
        Vec<ProjectAgentOverrideRow>,
    ),
    DaemonError,
>
where
    E: Executor<'e, Database = Sqlite>,
{
    let raw_rows = sqlx::query(
        "SELECT scope_key, agent_id, override_json, revision, updated_at_utc_ms
         FROM project_agent_overrides ORDER BY scope_key ASC",
    )
    .fetch_all(executor)
    .await?;
    let parsed = raw_rows
        .iter()
        .map(row_to_override)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(split_override_rows(parsed))
}

impl WorkspaceDb {
    /// Lists all `project_agent_overrides` rows separated into `(__all__, per_agent)`.
    pub async fn list_project_agent_overrides(
        &self,
    ) -> Result<
        (
            Option<ProjectAgentOverrideRow>,
            Vec<ProjectAgentOverrideRow>,
        ),
        DaemonError,
    > {
        fetch_all_overrides(self.pool()).await
    }

    /// Applies sparse or replacing updates transactionally with optimistic `expected_revision`
    /// checks and returns the resulting `(__all__, per_agent)` snapshot. The project settings
    /// file at `settings_path` gets the same overrides: it is checked (a newer or broken file, a
    /// secret) before anything is committed, written before the commit and put back when the
    /// commit fails. The caller holds the workspace's `lock_settings_file`.
    pub async fn upsert_project_agent_overrides(
        &self,
        updates: &[ProjectAgentOverrideUpdate],
        now_ms: i64,
        settings_path: &Path,
    ) -> Result<
        (
            Option<ProjectAgentOverrideRow>,
            Vec<ProjectAgentOverrideRow>,
        ),
        UpsertOverrideError,
    > {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        for upd in updates {
            let scope_key = scope_key_for(upd.agent_id.as_ref());
            let existing_raw = sqlx::query(
                "SELECT scope_key, agent_id, override_json, revision, updated_at_utc_ms
                 FROM project_agent_overrides WHERE scope_key = ?1",
            )
            .bind(&scope_key)
            .fetch_optional(&mut *tx)
            .await?;

            let existing = existing_raw
                .as_ref()
                .map(row_to_override)
                .transpose()
                .map_err(UpsertOverrideError::Db)?;
            let current_rev = existing.as_ref().map_or(0, |r| r.revision);
            if let Some(expected) = upd.expected_revision
                && expected != current_rev
            {
                return Err(UpsertOverrideError::RevisionConflict(Box::new(
                    OverrideRevisionConflict {
                        scope_key,
                        expected_revision: expected,
                        current_revision: current_rev,
                        current_row: existing,
                    },
                )));
            }

            let next_override = if upd.replace {
                upd.override_patch.clone()
            } else {
                existing.as_ref().map_or_else(
                    || upd.override_patch.clone(),
                    |row| merge_agent_override(&row.override_patch, &upd.override_patch),
                )
            };

            if upd.replace && is_empty_override(&next_override) {
                sqlx::query("DELETE FROM project_agent_overrides WHERE scope_key = ?1")
                    .bind(&scope_key)
                    .execute(&mut *tx)
                    .await?;
            } else {
                let next_rev = i64::from(current_rev.saturating_add(1));
                let override_json = serde_json::to_string(&next_override)?;
                sqlx::query(
                    "INSERT INTO project_agent_overrides (
                        scope_key, agent_id, override_json, revision, updated_at_utc_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(scope_key) DO UPDATE SET
                        agent_id = excluded.agent_id, override_json = excluded.override_json,
                        revision = excluded.revision, updated_at_utc_ms = excluded.updated_at_utc_ms",
                )
                .bind(&scope_key)
                .bind(upd.agent_id.as_ref().map(AgentId::as_str))
                .bind(&override_json)
                .bind(next_rev)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
            }
        }

        let snapshot = fetch_all_overrides(&mut *tx)
            .await
            .map_err(UpsertOverrideError::Db)?;
        let entries = settings_file_override_entries(snapshot.0.as_ref(), &snapshot.1);
        let file = prepare_project_settings_file(settings_path, |settings| {
            settings.agent_overrides = entries;
            Ok(())
        })
        .await
        .map_err(UpsertOverrideError::Db)?;
        file.write().await.map_err(UpsertOverrideError::Db)?;
        if let Err(err) = tx.commit().await {
            file.restore().await;
            return Err(err.into());
        }
        Ok(snapshot)
    }
}

/// Reads `<workspace>/.prometheon/settings.json` strictly read-only when `store.db` is absent.
pub async fn read_settings_file_overrides(
    settings_path: &Path,
) -> Result<
    (
        Option<ProjectAgentOverrideRow>,
        Vec<ProjectAgentOverrideRow>,
    ),
    DaemonError,
> {
    let raw = match tokio::fs::read_to_string(settings_path).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((None, Vec::new())),
        Err(err) => return Err(DaemonError::Io(err)),
    };
    let parsed: ProjectSettingsFile = serde_json::from_str(&raw)?;
    let rows = parsed
        .agent_overrides
        .unwrap_or_default()
        .into_iter()
        .map(|entry| {
            let is_all = entry.agent_id.as_str() == ALL_AGENTS_SCOPE_KEY;
            ProjectAgentOverrideRow {
                scope_key: entry.agent_id.as_str().to_owned(),
                agent_id: (!is_all).then_some(entry.agent_id),
                override_patch: entry.changes,
                revision: 0,
                updated_at_utc_ms: 0,
            }
        })
        .collect();
    Ok(split_override_rows(rows))
}

/// The `agent_overrides` entries of the project settings file for the store's rows: `__all__`
/// first, then one per agent; `None` when there are none.
#[must_use]
pub fn settings_file_override_entries(
    all_agents: Option<&ProjectAgentOverrideRow>,
    agent_overrides: &[ProjectAgentOverrideRow],
) -> Option<Vec<ProjectAgentOverride>> {
    let all = all_agents.map(|all| ProjectAgentOverride {
        agent_id: AgentId::from(ALL_AGENTS_SCOPE_KEY),
        changes: all.override_patch.clone(),
    });
    let items: Vec<ProjectAgentOverride> = all
        .into_iter()
        .chain(agent_overrides.iter().map(|row| {
            ProjectAgentOverride {
                agent_id: row
                    .agent_id
                    .clone()
                    .unwrap_or_else(|| AgentId::from(row.scope_key.as_str())),
                changes: row.override_patch.clone(),
            }
        }))
        .collect();
    (!items.is_empty()).then_some(items)
}

#[cfg(test)]
mod plugin_merge_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plugin_overrides_merge_per_plugin_and_setting() {
        let map = |v: serde_json::Value| serde_json::from_value(v).ok();
        let base = AgentOverride {
            plugins: map(json!({
                "a": { "enabled": true, "settings": { "x": 1, "y": 2 }, "context_providers": ["c"] },
                "b": { "enabled": false }
            })),
            ..AgentOverride::default()
        };
        let patch = AgentOverride {
            plugins: map(json!({ "a": { "settings": { "y": 3 } }, "c": { "enabled": true } })),
            ..AgentOverride::default()
        };
        let merged = merge_agent_override(&base, &patch);
        let expected = map(json!({
            "a": { "enabled": true, "settings": { "x": 1, "y": 3 }, "context_providers": ["c"] },
            "b": { "enabled": false },
            "c": { "enabled": true }
        }));
        assert_eq!(merged.plugins, expected);
        assert!(expected.is_some());
        assert_eq!(
            merge_agent_override(&base, &AgentOverride::default()).plugins,
            base.plugins
        );
    }
}

#[cfg(test)]
mod lock_tests {
    use std::time::Duration;

    use tempfile::TempDir;

    use super::*;
    use crate::db::hold_store_write_lock;

    /// A save of the overrides while another writer holds the store waits for it: its first
    /// statement is a read, and a deferred transaction that read first fails at once ("database
    /// is locked") when it then writes.
    #[tokio::test]
    async fn an_override_save_waits_for_another_writer() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let store = dir.path().join("store.db");
        let db = WorkspaceDb::connect(&store).await?;
        let mut other = hold_store_write_lock(&store).await?;
        let settings = dir.path().join("settings.json");
        let save = tokio::spawn(async move {
            let update = ProjectAgentOverrideUpdate {
                agent_id: None,
                override_patch: AgentOverride::default(),
                expected_revision: None,
                replace: false,
            };
            db.upsert_project_agent_overrides(&[update], 1, &settings)
                .await
                .map(|(all, _)| all.map(|row| row.revision))
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        sqlx::query("COMMIT").execute(&mut other).await?;
        let saved = save.await?;
        assert!(matches!(saved, Ok(Some(1))), "{saved:?}");
        Ok(())
    }
}
