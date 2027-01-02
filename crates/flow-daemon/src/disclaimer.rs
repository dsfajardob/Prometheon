//! The local execution disclaimer (FTR-CONSENT): `GET /api/disclaimer`,
//! `POST /api/disclaimer/accept`, and the gate every launch passes.
//!
//! The text and its version come from `definitions/disclaimer.json` (the definitions root, else
//! the copy built in). The acceptance is app config in `{data_dir}/settings.json`, written
//! through the settings writer; nothing is written to a workspace. Nothing turns the gate off.
//!
//! The one choke point is `RunManager::start_run_from`, which every flow run, project run,
//! trial and session step goes through; the session driver pauses a session with
//! `PauseReason::DisclaimerRequired` before it starts a step. [`LAUNCH_ROUTES`] covers only what starts a
//! process without a run.

use std::path::Path;

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::Method,
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AcceptDisclaimerRequest, DisclaimerAcceptance, DisclaimerDefinitionFile, DisclaimerView,
    FieldValidationError, now_utc_ms,
};
use flow_engine::{disclaimer_status, is_disclaimer_accepted, parse_disclaimer_definition};

use crate::{
    definitions::resolve_definitions_root,
    error::Spec002ApiError,
    routes::AppState,
    settings::{read_disclaimer_acceptance, write_disclaimer_acceptance},
};

const EMBEDDED_DISCLAIMER_JSON: &str = include_str!("../../../definitions/disclaimer.json");

/// The code of the refusal a launch gets until the current version is accepted.
pub const DISCLAIMER_REQUIRED: &str = "DISCLAIMER_REQUIRED";

/// The `POST` routes (under `/api`) that start a process without going through `RunManager`:
/// a Builder turn, a code node's test run, a custom agent's `uv` prepare and its trial.
const LAUNCH_ROUTES: [&str; 4] = [
    "/builder/chats/{id}/messages",
    "/flows/{id}/nodes/{node_id}/test-run",
    "/agents/{id}/prepare",
    "/agents/{id}/test",
];

/// The sub-router of the disclaimer routes (nested under `/api`).
pub fn disclaimer_router() -> Router<AppState> {
    Router::new()
        .route("/disclaimer", get(get_disclaimer))
        .route("/disclaimer/accept", post(accept_disclaimer))
}

/// The disclaimer in force. One that does not parse refuses every launch (500).
async fn current_disclaimer() -> Result<DisclaimerDefinitionFile, Spec002ApiError> {
    let on_disk = match resolve_definitions_root() {
        Some(root) => tokio::fs::read_to_string(root.join("disclaimer.json"))
            .await
            .ok(),
        None => None,
    };
    parse_disclaimer_definition(on_disk.as_deref().unwrap_or(EMBEDDED_DISCLAIMER_JSON))
        .map_err(Spec002ApiError::internal)
}

async fn view(state: &AppState) -> Result<DisclaimerView, Spec002ApiError> {
    let disclaimer = current_disclaimer().await?;
    let acceptance = read_disclaimer_acceptance(&state.data_dir).await?;
    Ok(DisclaimerView {
        status: disclaimer_status(acceptance.as_ref(), disclaimer.text_version),
        disclaimer,
        acceptance,
    })
}

async fn get_disclaimer(
    State(state): State<AppState>,
) -> Result<Json<DisclaimerView>, Spec002ApiError> {
    view(&state).await.map(Json)
}

async fn accept_disclaimer(
    State(state): State<AppState>,
    Json(req): Json<AcceptDisclaimerRequest>,
) -> Result<Json<DisclaimerView>, Spec002ApiError> {
    let current = current_disclaimer().await?.text_version;
    if req.text_version != current {
        return Err(Spec002ApiError::conflict(
            format!("The disclaimer changed (version {current}); read it again before accepting."),
            Vec::new(),
        ));
    }
    let acceptance = DisclaimerAcceptance {
        text_version: current,
        accepted_at_utc_ms: now_utc_ms(),
    };
    write_disclaimer_acceptance(&state, acceptance).await?;
    view(&state).await.map(Json)
}

/// Refuses (409 `DISCLAIMER_REQUIRED`) until the current disclaimer version is accepted.
pub(crate) async fn require_accepted(state: &AppState) -> Result<(), Spec002ApiError> {
    require_accepted_in(Some(&state.data_dir)).await
}

/// Whether the current version is accepted in `data_dir`; no data dir, or a read that fails,
/// is not accepted.
pub(crate) async fn is_accepted(data_dir: Option<&Path>) -> bool {
    let Some(data_dir) = data_dir else {
        return false;
    };
    let (Ok(current), Ok(acceptance)) = (
        current_disclaimer().await,
        read_disclaimer_acceptance(data_dir).await,
    ) else {
        return false;
    };
    is_disclaimer_accepted(acceptance.as_ref(), current.text_version)
}

/// [`require_accepted`] for the app data dir `data_dir`. A disclaimer text that cannot be read
/// or parsed answers 500, not the refusal: no acceptance could ever pass it.
pub(crate) async fn require_accepted_in(data_dir: Option<&Path>) -> Result<(), Spec002ApiError> {
    let current = current_disclaimer().await?;
    let acceptance = match data_dir {
        Some(data_dir) => read_disclaimer_acceptance(data_dir).await.ok().flatten(),
        None => None,
    };
    if is_disclaimer_accepted(acceptance.as_ref(), current.text_version) {
        return Ok(());
    }
    let message = "Read and accept the local execution disclaimer before agents run.";
    Err(Spec002ApiError::conflict(
        message,
        vec![FieldValidationError {
            field: "disclaimer".to_owned(),
            code: DISCLAIMER_REQUIRED.to_owned(),
            message: message.to_owned(),
        }],
    ))
}

/// Route layer of the API: a `POST` to one of [`LAUNCH_ROUTES`] passes only once the current
/// disclaimer is accepted.
pub(crate) async fn launch_gate(
    State(state): State<AppState>,
    matched: Option<MatchedPath>,
    req: Request,
    next: Next,
) -> Response {
    let launches = req.method() == Method::POST
        && matched.is_some_and(|path| {
            let path = path.as_str();
            LAUNCH_ROUTES.contains(&path.strip_prefix("/api").unwrap_or(path))
        });
    if launches && let Err(err) = require_accepted(&state).await {
        return err.into_response();
    }
    next.run(req).await
}
