use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use flow_contracts::{
    ApiErrorEnvelope, ApiErrorResponse, ContractError, FieldValidationError, ValidationError,
};
use flow_engine::EngineError;
use thiserror::Error;

use crate::{lock::DirLockError, projects_db::ProjectsDbError};

/// Unified error type for `flow-daemon` persistence, orchestration, and HTTP/WS boundaries.
#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("flow validation failed ({} issue(s))", .0.len())]
    Validation(Vec<ValidationError>),
    #[error("unprocessable entity: {0}")]
    Unprocessable(String),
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
    #[error(transparent)]
    Locked(#[from] DirLockError),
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

fn format_validation_error(err: &ValidationError) -> String {
    match err {
        ValidationError::AgentNotChosen { node_id } => format!("Choose an agent for {node_id}"),
        ValidationError::UnknownAgent { node_id, agent_id } => {
            format!("Agent {agent_id} no longer exists (node {node_id})")
        }
        ValidationError::AgentNotRunnable {
            node_id,
            agent_id,
            reason,
        } => format!("{agent_id} cannot run on node {node_id}: {reason}"),
        ValidationError::DuplicateNodeId { .. }
        | ValidationError::DuplicateEdgeId { .. }
        | ValidationError::MissingNode { .. }
        | ValidationError::MissingPort { .. }
        | ValidationError::IncompatiblePortTypes { .. }
        | ValidationError::InvalidLoopBackTarget { .. }
        | ValidationError::InvalidEndConnection { .. }
        | ValidationError::UnguardedCycle { .. } => format!("{err:?}"),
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
                message: format!(
                    "Flow validation failed with {} error(s): {}",
                    errors.len(),
                    errors
                        .iter()
                        .map(format_validation_error)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                validation_errors: errors.clone(),
            },
        ),
        DaemonError::Unprocessable(message) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiErrorResponse {
                code: "UNPROCESSABLE_ENTITY".to_owned(),
                message: message.clone(),
                validation_errors: Vec::new(),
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
        DaemonError::Locked(lock_err) => (
            StatusCode::CONFLICT,
            ApiErrorResponse {
                code: "DIRECTORY_LOCKED".to_owned(),
                message: lock_err.to_string(),
                validation_errors: Vec::new(),
            },
        ),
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

/// Typed HTTP error response for all SPEC-002 REST endpoints, serializing [`ApiErrorEnvelope`]
/// with the matching HTTP status code (`400`, `404`, `409`, `422`, `500`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec002ApiError(pub ApiErrorEnvelope);

impl Spec002ApiError {
    #[must_use]
    pub fn new(
        status: StatusCode,
        detail: impl Into<String>,
        fields: Vec<FieldValidationError>,
    ) -> Self {
        Self(ApiErrorEnvelope {
            status: status.as_u16(),
            detail: detail.into(),
            fields,
        })
    }

    #[must_use]
    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, detail, Vec::new())
    }

    #[must_use]
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, detail, Vec::new())
    }

    #[must_use]
    pub fn conflict(detail: impl Into<String>, fields: Vec<FieldValidationError>) -> Self {
        Self::new(StatusCode::CONFLICT, detail, fields)
    }

    #[must_use]
    pub fn unprocessable(detail: impl Into<String>, fields: Vec<FieldValidationError>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, detail, fields)
    }

    #[must_use]
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, detail, Vec::new())
    }
}

impl From<ProjectsDbError> for Spec002ApiError {
    fn from(err: ProjectsDbError) -> Self {
        match err {
            ProjectsDbError::DuplicateProjectRootPath => Self::conflict(
                "A project with this root folder already exists",
                vec![FieldValidationError {
                    field: "root_path".to_owned(),
                    code: "duplicate_root_path".to_owned(),
                    message: "A project with this root folder already exists".to_owned(),
                }],
            ),
            ProjectsDbError::DuplicateAgentName => Self::conflict(
                "An agent with this name already exists in this scope",
                vec![FieldValidationError {
                    field: "name".to_owned(),
                    code: "duplicate_name".to_owned(),
                    message: "An agent with this name already exists in this scope".to_owned(),
                }],
            ),
            ProjectsDbError::NotFound(message) => Self::not_found(message),
            ProjectsDbError::Database(db_err) => {
                Self::internal(format!("database error: {db_err}"))
            }
            ProjectsDbError::Serialization(ser_err) => {
                Self::internal(format!("serialization error: {ser_err}"))
            }
        }
    }
}

impl From<DaemonError> for Spec002ApiError {
    fn from(err: DaemonError) -> Self {
        match err {
            DaemonError::NotFound(message) => Self::not_found(message),
            DaemonError::BadRequest(message) => Self::bad_request(message),
            DaemonError::Validation(errors) => Self::unprocessable(
                format!("Flow validation failed with {} error(s)", errors.len()),
                Vec::new(),
            ),
            DaemonError::Unprocessable(message) => Self::unprocessable(message, Vec::new()),
            DaemonError::Locked(lock_err) => Self::conflict(lock_err.to_string(), Vec::new()),
            DaemonError::Database(_)
            | DaemonError::Contract(_)
            | DaemonError::Engine(_)
            | DaemonError::Io(_)
            | DaemonError::Serialization(_)
            | DaemonError::Internal(_) => Self::internal(err.to_string()),
        }
    }
}

impl IntoResponse for Spec002ApiError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        if status.is_server_error() {
            tracing::error!(
                detail = %self.0.detail,
                status = %status,
                "SPEC-002 daemon request failed"
            );
        }
        (status, Json(self.0)).into_response()
    }
}
