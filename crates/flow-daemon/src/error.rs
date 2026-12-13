use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use flow_contracts::{ApiErrorResponse, ContractError, ValidationError};
use flow_engine::EngineError;
use thiserror::Error;

/// Unified error type for `flow-daemon` persistence, orchestration, and HTTP/WS boundaries.
#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("flow validation failed ({} issue(s))", .0.len())]
    Validation(Vec<ValidationError>),
    #[error("resource not found: {0}")]
    NotFound(String),
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("database error: {0}")]
    Database(String),
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("internal error: {0}")]
    Internal(String),
}

impl From<sqlx::Error> for DaemonError {
    fn from(err: sqlx::Error) -> Self {
        Self::Database(err.to_string())
    }
}

/// Pure mapping from [`DaemonError`] to an HTTP status code and typed [`ApiErrorResponse`].
#[must_use]
pub fn error_to_http_parts(err: &DaemonError) -> (StatusCode, ApiErrorResponse) {
    match err {
        DaemonError::Validation(errors) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiErrorResponse {
                code: "VALIDATION_FAILED".to_owned(),
                message: format!("Flow validation failed with {} error(s)", errors.len()),
                validation_errors: errors.clone(),
            },
        ),
        DaemonError::NotFound(message) => (
            StatusCode::NOT_FOUND,
            ApiErrorResponse {
                code: "NOT_FOUND".to_owned(),
                message: message.clone(),
                validation_errors: Vec::new(),
            },
        ),
        DaemonError::BadRequest(message) => (
            StatusCode::BAD_REQUEST,
            ApiErrorResponse {
                code: "BAD_REQUEST".to_owned(),
                message: message.clone(),
                validation_errors: Vec::new(),
            },
        ),
        DaemonError::Contract(contract_err) => match contract_err {
            ContractError::InvalidInput(message) => (
                StatusCode::BAD_REQUEST,
                ApiErrorResponse {
                    code: "INVALID_INPUT".to_owned(),
                    message: message.clone(),
                    validation_errors: Vec::new(),
                },
            ),
            ContractError::Cas(message) if message.contains("not found") => (
                StatusCode::NOT_FOUND,
                ApiErrorResponse {
                    code: "ASSET_NOT_FOUND".to_owned(),
                    message: message.clone(),
                    validation_errors: Vec::new(),
                },
            ),
            ContractError::Io(_)
            | ContractError::Git(_)
            | ContractError::Cas(_)
            | ContractError::Harness(_)
            | ContractError::Database(_)
            | ContractError::Cancelled
            | ContractError::Other(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ApiErrorResponse {
                    code: "INTERNAL_ERROR".to_owned(),
                    message: contract_err.to_string(),
                    validation_errors: Vec::new(),
                },
            ),
        },
        DaemonError::Engine(engine_err) => match engine_err {
            EngineError::Validation(errors) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                ApiErrorResponse {
                    code: "VALIDATION_FAILED".to_owned(),
                    message: format!("Flow validation failed with {} error(s)", errors.len()),
                    validation_errors: errors.clone(),
                },
            ),
            EngineError::Contract(_) | EngineError::Cancelled | EngineError::Execution(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ApiErrorResponse {
                    code: "ENGINE_ERROR".to_owned(),
                    message: engine_err.to_string(),
                    validation_errors: Vec::new(),
                },
            ),
        },
        DaemonError::Database(_)
        | DaemonError::Io(_)
        | DaemonError::Serialization(_)
        | DaemonError::Internal(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorResponse {
                code: "INTERNAL_ERROR".to_owned(),
                message: err.to_string(),
                validation_errors: Vec::new(),
            },
        ),
    }
}

impl IntoResponse for DaemonError {
    fn into_response(self) -> Response {
        let (status, body) = error_to_http_parts(&self);
        if status.is_server_error() {
            tracing::error!(error = %self, status = %status, "daemon request failed");
        }
        (status, Json(body)).into_response()
    }
}
