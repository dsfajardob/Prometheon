#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Round Dashboard HTTP routes (nested under `/api`, behind the local boundary middleware):
//! `GET /api/sessions/{id}/dashboard` (read-only) and `PUT /api/sessions/{id}/pins`.

use std::collections::HashSet;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, put},
};
use flow_contracts::{
    FieldValidationError, PinDashboardMetricRequest, SessionDashboardResponse, SessionId,
    now_utc_ms,
};
use serde::{Deserialize, Serialize};

use crate::{
    dashboard_db::SessionPinsUpdate, error::Spec002ApiError, routes::AppState,
    secret_scan::ensure_no_secret, sessions_routes::find_session_store_for_write,
};

const MAX_PIN_NAME_BYTES: usize = 128;
const MAX_PIN_LABEL_BYTES: usize = 128;
const MAX_PIN_UNIT_BYTES: usize = 64;

pub fn dashboard_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/dashboard", get(get_session_dashboard))
        .route("/sessions/{id}/pins", put(put_session_pins))
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateSessionPinsBody {
    #[serde(default)]
    pins: Option<Vec<PinDashboardMetricRequest>>,
    #[serde(default)]
    pin_name: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    pin: Option<Vec<PinDashboardMetricRequest>>,
    #[serde(default)]
    unpin: Option<Vec<String>>,
}

fn field_err(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> FieldValidationError {
    FieldValidationError {
        field: field.into(),
        code: code.to_owned(),
        message: message.into(),
    }
}

fn validate_pin_requests(
    prefix: &str,
    requests: &[PinDashboardMetricRequest],
    reject_dups: bool,
) -> Result<(), Spec002ApiError> {
    let (mut errors, mut seen) = (Vec::new(), HashSet::new());
    for (idx, req) in requests.iter().enumerate() {
        let name = req.pin_name.trim();
        if name.is_empty() {
            errors.push(field_err(
                format!("{prefix}[{idx}].pin_name"),
                "required",
                "pin_name must not be empty",
            ));
        } else if name.len() > MAX_PIN_NAME_BYTES {
            errors.push(field_err(
                format!("{prefix}[{idx}].pin_name"),
                "too_long",
                format!("pin_name exceeds {MAX_PIN_NAME_BYTES} bytes"),
            ));
        } else if reject_dups && !seen.insert(name.to_owned()) {
            errors.push(field_err(
                format!("{prefix}[{idx}].pin_name"),
                "duplicate",
                format!("Duplicate pin_name '{name}'"),
            ));
        }
        if let Some(label) = req.label.as_deref() {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                errors.push(field_err(
                    format!("{prefix}[{idx}].label"),
                    "invalid",
                    "label must not be whitespace-only",
                ));
            } else if trimmed.len() > MAX_PIN_LABEL_BYTES {
                errors.push(field_err(
                    format!("{prefix}[{idx}].label"),
                    "too_long",
                    format!("label exceeds {MAX_PIN_LABEL_BYTES} bytes"),
                ));
            }
        }
        if let Some(unit) = req.unit.as_deref() {
            let trimmed = unit.trim();
            if trimmed.is_empty() {
                errors.push(field_err(
                    format!("{prefix}[{idx}].unit"),
                    "invalid",
                    "unit must not be whitespace-only",
                ));
            } else if trimmed.len() > MAX_PIN_UNIT_BYTES {
                errors.push(field_err(
                    format!("{prefix}[{idx}].unit"),
                    "too_long",
                    format!("unit exceeds {MAX_PIN_UNIT_BYTES} bytes"),
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Spec002ApiError::unprocessable(
            "Session pin update validation failed",
            errors,
        ))
    }
}

fn body_to_update(body: UpdateSessionPinsBody) -> Result<SessionPinsUpdate, Spec002ApiError> {
    if let Some(pins) = body.pins {
        let mut mixed = Vec::new();
        for (present, field) in [
            (body.pin_name.is_some(), "pin_name"),
            (body.label.is_some(), "label"),
            (body.unit.is_some(), "unit"),
            (body.pinned.is_some(), "pinned"),
            (body.pin.is_some(), "pin"),
            (body.unpin.is_some(), "unpin"),
        ] {
            if present {
                mixed.push(field_err(
                    field,
                    "conflict",
                    format!("'{field}' cannot be combined with 'pins'"),
                ));
            }
        }
        if !mixed.is_empty() {
            return Err(Spec002ApiError::unprocessable(
                "Session pin update validation failed",
                mixed,
            ));
        }
        validate_pin_requests("pins", &pins, true)?;
        return Ok(SessionPinsUpdate::Replace(pins));
    }
    if let Some(pin_name) = body.pin_name {
        let mut mixed = Vec::new();
        if body.pin.is_some() {
            mixed.push(field_err(
                "pin",
                "conflict",
                "'pin' cannot be combined with 'pin_name'",
            ));
        }
        if body.unpin.is_some() {
            mixed.push(field_err(
                "unpin",
                "conflict",
                "'unpin' cannot be combined with 'pin_name'",
            ));
        }
        if body.pinned == Some(false) {
            if body.label.is_some() {
                mixed.push(field_err(
                    "label",
                    "conflict",
                    "'label' cannot be combined with pinned=false",
                ));
            }
            if body.unit.is_some() {
                mixed.push(field_err(
                    "unit",
                    "conflict",
                    "'unit' cannot be combined with pinned=false",
                ));
            }
        }
        if !mixed.is_empty() {
            return Err(Spec002ApiError::unprocessable(
                "Session pin update validation failed",
                mixed,
            ));
        }
        let trimmed = pin_name.trim();
        if trimmed.is_empty() {
            return Err(Spec002ApiError::unprocessable(
                "Session pin update validation failed",
                vec![field_err(
                    "pin_name",
                    "required",
                    "pin_name must not be empty",
                )],
            ));
        }
        if trimmed.len() > MAX_PIN_NAME_BYTES {
            return Err(Spec002ApiError::unprocessable(
                "Session pin update validation failed",
                vec![field_err(
                    "pin_name",
                    "too_long",
                    format!("pin_name exceeds {MAX_PIN_NAME_BYTES} bytes"),
                )],
            ));
        }
        return Ok(if body.pinned == Some(false) {
            SessionPinsUpdate::Delta {
                pin: Vec::new(),
                unpin: vec![trimmed.to_owned()],
            }
        } else {
            let req = PinDashboardMetricRequest {
                pin_name: trimmed.to_owned(),
                label: body.label,
                unit: body.unit,
            };
            validate_pin_requests("pin", std::slice::from_ref(&req), false)?;
            SessionPinsUpdate::Delta {
                pin: vec![req],
                unpin: Vec::new(),
            }
        });
    }
    let mut stray = Vec::new();
    for (present, field) in [
        (body.label.is_some(), "label"),
        (body.unit.is_some(), "unit"),
        (body.pinned.is_some(), "pinned"),
    ] {
        if present {
            stray.push(field_err(
                field,
                "conflict",
                format!("'{field}' requires 'pin_name'"),
            ));
        }
    }
    if !stray.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session pin update validation failed",
            stray,
        ));
    }
    let pin = body.pin.unwrap_or_default();
    let unpin = body.unpin.unwrap_or_default();
    validate_pin_requests("pin", &pin, true)?;
    let blank: Vec<_> = unpin
        .iter()
        .enumerate()
        .filter(|(_, n)| n.trim().is_empty())
        .map(|(i, _)| {
            field_err(
                format!("unpin[{i}]"),
                "required",
                "unpin entry must not be empty",
            )
        })
        .collect();
    if !blank.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session pin update validation failed",
            blank,
        ));
    }
    Ok(SessionPinsUpdate::Delta { pin, unpin })
}

async fn get_session_dashboard(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionDashboardResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                if store.db().get_session(&sid, project).await?.is_none() {
                    return Ok(None);
                }
                Ok(Some(store.db().get_session_dashboard(&sid).await?))
            }
        })
        .await?;
    Ok(Json(
        found.into_write_result(format!("Session '{sid}' not found"))?,
    ))
}

async fn put_session_pins(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<UpdateSessionPinsBody>,
) -> Result<Json<SessionDashboardResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    if let Err(err) = ensure_no_secret(&body) {
        return Err(Spec002ApiError::unprocessable(
            "Session pin update contains a forbidden secret pattern",
            vec![err],
        ));
    }
    let update = body_to_update(body)?;
    let (store, _session) = find_session_store_for_write(&state, &sid).await?;
    Ok(Json(
        store
            .db()
            .update_session_pins(&sid, update, now_utc_ms())
            .await?,
    ))
}
