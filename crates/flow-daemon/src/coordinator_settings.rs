#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET`/`PATCH /api/settings/orchestrator` (ORCHESTRATOR-04): the app's coordinator settings,
//! stored whole under the settings file's `coordinator` key, and who would answer with them.

use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{CoordinatorSettings, CoordinatorSettingsResponse};
use flow_engine::{ToolServerRule, validate_coordinator_settings};

use crate::{
    coordinator_runner::{Facts, read_facts, served_commands},
    definitions::ensure_no_secret,
    error::Spec002ApiError,
    routes::AppState,
    settings::{read_coordinator_settings, update_coordinator_settings},
};

pub fn coordinator_settings_router() -> Router<AppState> {
    Router::new().route(
        "/settings/orchestrator",
        get(get_coordinator_settings).patch(patch_coordinator_settings),
    )
}

/// The settings as stored and who would answer with them now.
async fn get_coordinator_settings(
    State(state): State<AppState>,
) -> Result<Json<CoordinatorSettingsResponse>, Spec002ApiError> {
    let settings = read_coordinator_settings(&state.data_dir).await?;
    let facts = read_facts(&state, None).await?;
    Ok(Json(answer(&facts, settings)))
}

/// Stores the settings whole (a key left out is unset) once every value is checked against
/// the harness registry and the agent definitions: a bad one is a 422 naming its key.
async fn patch_coordinator_settings(
    State(state): State<AppState>,
    Json(settings): Json<CoordinatorSettings>,
) -> Result<Json<CoordinatorSettingsResponse>, Spec002ApiError> {
    // A key-shaped value is refused by its own key, before anything is read or written.
    ensure_no_secret(&settings)?;
    let facts = read_facts(&state, None).await?;
    let refused = validate_coordinator_settings(&settings, &facts.agents, &facts.harnesses);
    if !refused.is_empty() {
        let detail = "The coordinator settings were not saved";
        return Err(Spec002ApiError::unprocessable(detail, refused));
    }
    let stored = update_coordinator_settings(&state, settings).await?;
    Ok(Json(answer(&facts, stored)))
}

/// Exactly one of `resolved` and `unavailable` is set. A CLI that cannot be given the
/// commands shows as `no_tool_server` here; Settings words it as answering in words only when
/// its class holds a reply to its tool limits (the chat answers on it then), else as nobody.
fn answer(facts: &Facts, settings: CoordinatorSettings) -> CoordinatorSettingsResponse {
    let resolved = facts.resolve(None, &settings, ToolServerRule::Required);
    let found = resolved.as_ref().ok();
    let effort = found.and_then(|r| r.settings.effort.clone());
    CoordinatorSettingsResponse {
        resolved: found.map(|r| facts.attribution(r)),
        resolved_effort: effort.filter(|e| !e.as_str().is_empty()),
        commands: found.map(served_commands).unwrap_or_default(),
        unavailable: resolved.err(),
        settings,
    }
}
