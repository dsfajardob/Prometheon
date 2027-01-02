//! `POST /api/local-models/check`: asks the user's own OpenAI-compatible model server which
//! models it offers (`GET <url>/models`). And `GET /api/environment/harnesses`: what each CLI
//! declares about the run environment, for the app's Settings (the Builder's ticks).
//!
//! The server is an address only (hard constraint 2): no key is sent or stored. The check
//! starts and stops nothing, and every step of it has a bounded timeout.

use std::{collections::BTreeMap, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use flow_contracts::{FieldValidationError, HarnessEnvFacts, HarnessId, LocalServerProbe};
use flow_engine::{classify_openai_models_response, validate_local_server_url};
use flow_harnesses::runner::{LOCAL_SERVER_CONNECT_TIMEOUT, split_local_server_url};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use crate::{
    env_policy::harness_facts, error::Spec002ApiError, routes::AppState,
    settings::read_local_model_server_url,
};

/// How long the server may take to send its model list once connected.
const MODELS_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// The most of the server's answer that is read.
const MAX_MODELS_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

/// The sub-router of the local model routes and the app-wide environment facts (nested under
/// `/api`).
pub fn local_models_router() -> Router<AppState> {
    Router::new()
        .route("/local-models/check", post(check_local_models))
        .route("/environment/harnesses", get(get_harness_env_facts))
}

/// The environment facts of every registered CLI that declares any (the map a project's
/// environment answers): names and sentences only. Reads nothing and starts nothing.
async fn get_harness_env_facts(
    State(state): State<AppState>,
) -> Json<BTreeMap<HarnessId, HarnessEnvFacts>> {
    Json(harness_facts(state.harness_registry.as_ref()))
}

/// An address to check before it is saved; without one the saved address is checked.
#[derive(Debug, Default, Deserialize)]
struct CheckLocalModelsRequest {
    #[serde(default)]
    url: Option<String>,
}

async fn check_local_models(
    State(state): State<AppState>,
    body: Option<Json<CheckLocalModelsRequest>>,
) -> Result<Json<LocalServerProbe>, Spec002ApiError> {
    let given = body
        .and_then(|Json(req)| req.url)
        .filter(|url| !url.trim().is_empty());
    let raw = match given {
        Some(url) => Some(url),
        None => read_local_model_server_url(&state.data_dir).await,
    };
    let Some(raw) = raw else {
        return Ok(Json(LocalServerProbe::NotConfigured));
    };
    let url = validate_local_server_url(&raw).map_err(|err| {
        Spec002ApiError::unprocessable(
            err.to_string(),
            vec![FieldValidationError {
                field: "url".to_owned(),
                code: err.code().to_owned(),
                message: err.to_string(),
            }],
        )
    })?;
    Ok(Json(probe_local_server(&url).await))
}

/// Asks `<url>/models` over plain HTTP. Refused, timed out or unknown hosts are `Unreachable`;
/// an answer that is not an OpenAI-compatible model list is `InvalidResponse`.
pub async fn probe_local_server(url: &str) -> LocalServerProbe {
    let unreachable = || LocalServerProbe::Unreachable {
        message: format!("The local model server does not answer at {url}."),
    };
    let invalid = |message: String| LocalServerProbe::InvalidResponse { message };
    let Some((host_port, path, https)) = split_local_server_url(url) else {
        return unreachable();
    };
    if https {
        return invalid("Only http:// addresses can be checked here.".to_owned());
    }
    let Ok(Ok(mut stream)) =
        timeout(LOCAL_SERVER_CONNECT_TIMEOUT, TcpStream::connect(&host_port)).await
    else {
        return unreachable();
    };
    let request = format!(
        "GET {path}/models HTTP/1.0\r\nHost: {host_port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    let mut answer = Vec::new();
    let exchange = timeout(MODELS_READ_TIMEOUT, async {
        stream.write_all(request.as_bytes()).await?;
        (&mut stream)
            .take(MAX_MODELS_RESPONSE_BYTES)
            .read_to_end(&mut answer)
            .await
    })
    .await;
    if !matches!(exchange, Ok(Ok(_))) {
        return unreachable();
    }
    let text = String::from_utf8_lossy(&answer);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return invalid("The server did not answer over HTTP.".to_owned());
    };
    let status_line = head.lines().next().unwrap_or_default();
    if status_line.split_whitespace().nth(1) != Some("200") {
        return invalid(format!("The server answered `{status_line}`."));
    }
    classify_openai_models_response(body)
}
