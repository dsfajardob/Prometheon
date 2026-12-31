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
    #[error("{}", .0.first().map_or("field validation failed", |f| f.message.as_str()))]
    FieldValidation(Vec<FieldValidationError>),
    #[error("unprocessable entity: {0}")]
    Unprocessable(String),
    #[error("resource not found: {0}")]
    NotFound(String),
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("database error: {0}")]
    Database(String),
    /// SQLite refused a write because it holds the store open only for reading: the file or its
    /// folder cannot be written, or the store was replaced under the open connection. Never the
    /// request's own fault; its words are for the screen, the SQLite words go to the log.
    #[error("{}", READ_ONLY_STORE_TEXT)]
    ReadOnlyStore,
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error(transparent)]
    Locked(#[from] DirLockError),
    /// Another process holds the OS lock on this data folder's canonical `state.db`; nothing in
    /// the folder was opened or changed. The holder fields are `None` when its record could not be
    /// read or names a process that is no longer alive.
    #[error("{}", crate::lock::format_state_db_locked(
        .db_path, *.pid, .executable.as_deref(), *.origin, *.started_at_utc_ms
    ))]
    DataDirLocked {
        db_path: std::path::PathBuf,
        pid: Option<u32>,
        executable: Option<String>,
        origin: Option<crate::lock::LockOrigin>,
        started_at_utc_ms: Option<i64>,
    },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("internal error: {0}")]
    Internal(String),
    /// `--host` names an address other than this computer's loopback; nothing was bound.
    #[error(
        "refusing to listen on `{0}`: the daemon binds only loopback (127.0.0.1, ::1 or localhost)"
    )]
    NonLoopbackBind(String),
    /// A write against a version of a record that another write has replaced since.
    #[error("{message}")]
    Conflict {
        message: String,
        current_version: i64,
    },
    /// A store written by a newer Prometheon: it is never written or downgraded by this one.
    #[error("{0}")]
    NewerStore(String),
    /// A store migration failed; `note` names the pre-migration backup and whether it was put back.
    #[error("store migration failed: {source}; {note}")]
    MigrationFailed {
        source: Box<DaemonError>,
        note: String,
    },
}

/// What a person reads when SQLite could only read the saved data a change was to be written to.
pub const READ_ONLY_STORE_TEXT: &str = "The change was not saved: Prometheon could open its saved \
     data only for reading. Check that you can write to the project folder (and its .prometheon \
     folder), then try again.";

/// Whether SQLite refused a write because the store is open read-only (`SQLITE_READONLY` or one
/// of its extended codes).
#[must_use]
pub(crate) fn is_read_only_refusal(err: &sqlx::Error) -> bool {
    const SQLITE_READONLY: i32 = 8;
    err.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .and_then(|code| code.parse::<i32>().ok())
        .is_some_and(|code| code & 0xff == SQLITE_READONLY)
}

impl From<sqlx::Error> for DaemonError {
    fn from(err: sqlx::Error) -> Self {
        if is_read_only_refusal(&err) {
            tracing::warn!(error = %err, "a write was refused: the store is open read-only");
            return Self::ReadOnlyStore;
        }
        Self::Database(err.to_string())
    }
}

impl From<FieldValidationError> for DaemonError {
    fn from(err: FieldValidationError) -> Self {
        Self::FieldValidation(vec![err])
    }
}

impl From<Vec<FieldValidationError>> for DaemonError {
    fn from(errors: Vec<FieldValidationError>) -> Self {
        Self::FieldValidation(errors)
    }
}

fn api_error(code: &str, message: String) -> ApiErrorResponse {
    ApiErrorResponse {
        code: code.to_owned(),
        message,
        validation_errors: Vec::new(),
        fields: None,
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
                        .map(|e| format!("{e:?}"))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                validation_errors: errors.clone(),
                fields: None,
            },
        ),
        DaemonError::FieldValidation(fields) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiErrorResponse {
                code: "UNPROCESSABLE_ENTITY".to_owned(),
                message: fields
                    .first()
                    .map_or_else(|| "Validation failed".to_owned(), |f| f.message.clone()),
                validation_errors: Vec::new(),
                fields: Some(fields.clone()),
            },
        ),
        DaemonError::Unprocessable(m) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            api_error("UNPROCESSABLE_ENTITY", m.clone()),
        ),
        DaemonError::NotFound(m) => (StatusCode::NOT_FOUND, api_error("NOT_FOUND", m.clone())),
        DaemonError::BadRequest(m) => {
            (StatusCode::BAD_REQUEST, api_error("BAD_REQUEST", m.clone()))
        }
        DaemonError::Contract(ContractError::InvalidInput(m)) => (
            StatusCode::BAD_REQUEST,
            api_error("INVALID_INPUT", m.clone()),
        ),
        DaemonError::Contract(ContractError::Cas(m)) if m.contains("not found") => (
            StatusCode::NOT_FOUND,
            api_error("ASSET_NOT_FOUND", m.clone()),
        ),
        DaemonError::Contract(
            ContractError::Io(_)
            | ContractError::Git(_)
            | ContractError::GitHookRejected { .. }
            | ContractError::GitSigningBlocked { .. }
            | ContractError::Cas(_)
            | ContractError::Harness(_)
            | ContractError::Database(_)
            | ContractError::Cancelled
            | ContractError::Other(_),
        )
        | DaemonError::Database(_)
        | DaemonError::Io(_)
        | DaemonError::Serialization(_)
        | DaemonError::MigrationFailed { .. }
        | DaemonError::Internal(_)
        | DaemonError::NonLoopbackBind(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            api_error("INTERNAL_ERROR", err.to_string()),
        ),
        DaemonError::ReadOnlyStore => (
            StatusCode::INTERNAL_SERVER_ERROR,
            api_error("STORE_READ_ONLY", err.to_string()),
        ),
        DaemonError::Engine(EngineError::Validation(errors)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiErrorResponse {
                code: "VALIDATION_FAILED".to_owned(),
                message: format!("Flow validation failed with {} error(s)", errors.len()),
                validation_errors: errors.clone(),
                fields: None,
            },
        ),
        DaemonError::Engine(
            EngineError::Contract(_) | EngineError::Cancelled | EngineError::Execution(_),
        ) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            api_error("ENGINE_ERROR", err.to_string()),
        ),
        DaemonError::Locked(lock_err) => (
            StatusCode::CONFLICT,
            api_error("DIRECTORY_LOCKED", lock_err.to_string()),
        ),
        DaemonError::DataDirLocked { .. } => (
            StatusCode::CONFLICT,
            api_error("DATA_DIR_LOCKED", err.to_string()),
        ),
        DaemonError::Conflict { message, .. } => (
            StatusCode::CONFLICT,
            api_error("CONCURRENCY_CONFLICT", message.clone()),
        ),
        DaemonError::NewerStore(message) => (
            StatusCode::CONFLICT,
            api_error("STORE_NEWER_THAN_APP", message.clone()),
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
            missing_git_identity: None,
            plugin_refusal: None,
            language_refusal: None,
            theme_refusal: None,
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
    pub fn active_runs_conflict(detail: impl Into<String>) -> Self {
        let message = detail.into();
        Self::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "runs".to_owned(),
                code: "active_runs_conflict".to_owned(),
                message,
            }],
        )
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
            ProjectsDbError::Database(db_err) => Self::from(DaemonError::from(db_err)),
            ProjectsDbError::Serialization(ser_err) => {
                Self::internal(format!("serialization error: {ser_err}"))
            }
        }
    }
}

impl From<FieldValidationError> for Spec002ApiError {
    fn from(err: FieldValidationError) -> Self {
        Self::unprocessable(err.message.clone(), vec![err])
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
            DaemonError::FieldValidation(fields) => {
                let detail = fields
                    .first()
                    .map_or_else(|| "Validation failed".to_owned(), |f| f.message.clone());
                Self::unprocessable(detail, fields)
            }
            DaemonError::Unprocessable(message) => Self::unprocessable(message, Vec::new()),
            DaemonError::Locked(lock_err) => Self::conflict(lock_err.to_string(), Vec::new()),
            DaemonError::NewerStore(message) => Self::conflict(message, Vec::new()),
            DaemonError::DataDirLocked { .. } => Self::conflict(err.to_string(), Vec::new()),
            DaemonError::Conflict {
                message,
                current_version,
            } => Self::conflict(
                message,
                vec![FieldValidationError {
                    field: "updated_at_utc_ms".to_owned(),
                    code: "stale_version".to_owned(),
                    message: current_version.to_string(),
                }],
            ),
            DaemonError::Database(_)
            | DaemonError::ReadOnlyStore
            | DaemonError::Contract(_)
            | DaemonError::Engine(_)
            | DaemonError::Io(_)
            | DaemonError::Serialization(_)
            | DaemonError::MigrationFailed { .. }
            | DaemonError::Internal(_)
            | DaemonError::NonLoopbackBind(_) => Self::internal(err.to_string()),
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

#[cfg(test)]
mod tests {
    use super::{DaemonError, READ_ONLY_STORE_TEXT, Spec002ApiError};
    use sqlx::sqlite::SqliteConnectOptions;

    /// A write SQLite refuses on a store it holds read-only reaches the screen in plain words.
    #[tokio::test]
    async fn a_write_refused_by_a_read_only_store_is_told_in_plain_words()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let file = tmp.path().join("store.db");
        let made = SqliteConnectOptions::new()
            .filename(&file)
            .create_if_missing(true);
        let pool = sqlx::SqlitePool::connect_with(made).await?;
        sqlx::query("CREATE TABLE t (x)").execute(&pool).await?;
        pool.close().await;
        let read_only = SqliteConnectOptions::new().filename(&file).read_only(true);
        let pool = sqlx::SqlitePool::connect_with(read_only).await?;
        let refused = sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&pool)
            .await
            .err()
            .ok_or("a read-only store took a write")?;
        let err = DaemonError::from(refused);
        assert!(matches!(err, DaemonError::ReadOnlyStore), "{err:?}");
        let api = Spec002ApiError::from(err);
        assert_eq!(
            (api.0.status, api.0.detail.as_str()),
            (500, READ_ONLY_STORE_TEXT)
        );
        pool.close().await;
        Ok(())
    }
}
