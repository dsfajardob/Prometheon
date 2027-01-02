//! `GET /api/settings/effective`: the preferences in force for the user or one project, with
//! the layer of each value and the default CLI resolution (D-064 to D-066).
//!
//! Read-only: the settings file, the project's workspace store opened read-only, the harness
//! registry and the daemon's one detection cache. Nothing is written, no process is started and
//! the detection is never refreshed here.

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use flow_contracts::{
    AppearancePreferences, BUILTIN_THEME_ID, DefaultCliStatus, EffectivePreferences, HarnessId,
    ProjectId, ProjectPreferenceOverrides, SettingSource, ThemePackId,
};
use flow_engine::resolve_preferences;
use serde::Deserialize;

use crate::{
    error::Spec002ApiError, routes::AppState, settings::read_user_settings,
    workspace_stores::WorkspaceLookup,
};

#[derive(Debug, Default, Deserialize)]
struct EffectiveQuery {
    #[serde(default)]
    project_id: Option<String>,
}

/// The sub-router of the effective preferences route (nested under `/api`).
pub fn preferences_router() -> Router<AppState> {
    Router::new().route("/settings/effective", get(get_effective_preferences))
}

async fn get_effective_preferences(
    State(state): State<AppState>,
    Query(query): Query<EffectiveQuery>,
) -> Result<Json<EffectivePreferences>, Spec002ApiError> {
    let project = match query.project_id {
        Some(id) => project_overrides(&state, ProjectId::new(id)).await?,
        None => None,
    };
    effective_preferences(&state, project.as_ref())
        .await
        .map(Json)
}

/// What the project changes of the user's preferences, from its store opened read-only. A
/// workspace whose store is missing or unreadable changes nothing.
async fn project_overrides(
    state: &AppState,
    project_id: ProjectId,
) -> Result<Option<ProjectPreferenceOverrides>, Spec002ApiError> {
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    let store = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => store,
        WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Outdated(_) => return Ok(None),
    };
    Ok(store
        .db()
        .get_workspace_project()
        .await?
        .and_then(|record| record.settings)
        .and_then(|settings| settings.preferences))
}

/// Resolves the user's settings and the project's overrides against the registry and the
/// installed CLIs of the detection cache.
pub(crate) async fn effective_preferences(
    state: &AppState,
    project: Option<&ProjectPreferenceOverrides>,
) -> Result<EffectivePreferences, Spec002ApiError> {
    let user = read_user_settings(&state.data_dir).await?;
    let installed: Vec<HarnessId> = state
        .detection_cache
        .get()
        .await
        .into_iter()
        .filter(|detection| detection.installed)
        .map(|detection| detection.harness_id)
        .collect();
    let mut effective = resolve_preferences(
        &user,
        project,
        &state.harness_registry.descriptors(),
        &installed,
    );
    let data_dir = state.data_dir.clone();
    let chosen_pack = user.appearance.as_ref().and_then(|a| a.theme_pack.clone());
    let (effective_pack, pack_source) = tokio::task::spawn_blocking(move || {
        crate::themes_routes::resolve_effective_theme_pack(&data_dir, chosen_pack.as_ref())
    })
    .await
    .unwrap_or_else(|_| {
        (
            ThemePackId::new(BUILTIN_THEME_ID),
            SettingSource::AppDefault,
        )
    });
    effective
        .settings
        .appearance
        .get_or_insert_with(AppearancePreferences::default)
        .theme_pack = Some(effective_pack);
    effective
        .sources
        .insert("appearance.theme_pack".to_owned(), pack_source);
    Ok(effective)
}

/// The user's default CLI when it is chosen and installed, else `None` so the caller keeps its
/// own fallback. A legacy `default_orchestrator_harness` counts as the choice.
pub(crate) async fn chosen_default_harness(state: &AppState) -> Option<HarnessId> {
    let resolution = effective_preferences(state, None).await.ok()?.default_cli;
    match resolution.status {
        DefaultCliStatus::Ready | DefaultCliStatus::ModelUnavailable => {
            resolution.effective.map(|cli| cli.harness_id)
        }
        DefaultCliStatus::NotSet
        | DefaultCliStatus::NotInstalled
        | DefaultCliStatus::NoneInstalled => None,
    }
}
