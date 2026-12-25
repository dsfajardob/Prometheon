#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET` and `PUT /api/projects/{id}/art-direction` (ART-03B).
//!
//! `GET` opens the workspace store read-only (taking no lock and writing nothing) and answers an
//! empty [`ArtDirection`] with `revision: 0` when none was saved. `PUT` rejects secrets, bad
//! colours, limit breaches, control characters and unknown reference IDs with 422 naming the
//! offending field, rejects stale `base_revision` with 409, and saves through
//! [`crate::WorkspaceDb::save_art_direction`].

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    ART_REFERENCE_PRODUCER, ArtDirection, ArtDirectionResponse, ArtReference, ArtReferenceEdit,
    ArtReferenceId, AssetHandle, AssetKind, Blake3Hash, FieldValidationError, HexColor, NodeId,
    PaletteColor, ProjectId, UsualSize, now_utc_ms,
};
use flow_engine::art_direction::validate_art_direction;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    art_direction_db::ART_DIRECTION_CONFLICT_MESSAGE,
    error::{DaemonError, Spec002ApiError},
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::ensure_no_secret,
    workspace_stores::{WorkspaceLookup, WorkspaceUnavailable},
};

type ApiResult<T> = Result<T, Spec002ApiError>;

/// Builds the sub-router for project art direction endpoints (nested under `/api`).
pub fn art_direction_router() -> Router<AppState> {
    Router::new().route(
        "/projects/{id}/art-direction",
        get(get_art_direction).put(put_art_direction),
    )
}

#[derive(Deserialize)]
struct RawPaletteColor {
    hex: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct RawSaveArtDirectionRequest {
    style: String,
    palette: Vec<RawPaletteColor>,
    avoid: Vec<String>,
    sizes: Vec<UsualSize>,
    references: Vec<ArtReferenceEdit>,
    #[serde(default)]
    base_revision: Option<u32>,
}

async fn project_root(state: &AppState, id: String) -> ApiResult<PathBuf> {
    let project_id = ProjectId::new(id);
    state
        .db
        .get_workspace(&project_id)
        .await?
        .map(|entry| entry.root_path)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{project_id}' not found")))
}

fn empty_response() -> ArtDirectionResponse {
    ArtDirectionResponse {
        art_direction: ArtDirection::default(),
        revision: 0,
        updated_at_utc_ms: None,
        assets_made_before: None,
    }
}

fn stale_revision_error(message: String, current_revision: i64) -> Spec002ApiError {
    Spec002ApiError::conflict(
        message,
        vec![FieldValidationError {
            field: "base_revision".to_owned(),
            code: "stale_revision".to_owned(),
            message: current_revision.to_string(),
        }],
    )
}

fn parse_palette(raw: &[RawPaletteColor]) -> (Vec<PaletteColor>, Vec<FieldValidationError>) {
    let mut palette = Vec::with_capacity(raw.len());
    let mut errors = Vec::new();
    for (i, color) in raw.iter().enumerate() {
        match HexColor::new(&color.hex) {
            Ok(hex) => palette.push(PaletteColor {
                hex,
                name: color.name.clone(),
            }),
            Err(message) => {
                errors.push(FieldValidationError {
                    field: format!("palette[{i}].hex"),
                    code: "invalid_color".to_owned(),
                    message,
                });
                if let Ok(fallback) = HexColor::new("#000") {
                    palette.push(PaletteColor {
                        hex: fallback,
                        name: color.name.clone(),
                    });
                }
            }
        }
    }
    (palette, errors)
}

fn placeholder_reference(edit: &ArtReferenceEdit) -> ArtReference {
    ArtReference {
        id: edit.id.clone(),
        file: AssetHandle {
            hash: Blake3Hash::new(""),
            kind: AssetKind::Image,
            mime: String::new(),
            size_bytes: 0,
            filename: String::new(),
            producer_node: NodeId::new(ART_REFERENCE_PRODUCER),
        },
        note: edit.note.clone(),
        added_at_utc_ms: 0,
    }
}

fn resolve_references(
    existing: &[ArtReference],
    edits: &[ArtReferenceEdit],
) -> ApiResult<Vec<ArtReference>> {
    let by_id: BTreeMap<&ArtReferenceId, &ArtReference> =
        existing.iter().map(|r| (&r.id, r)).collect();
    let mut seen = BTreeSet::new();
    let mut kept = Vec::with_capacity(edits.len());
    let mut errors = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        match by_id.get(&edit.id) {
            None => errors.push(FieldValidationError {
                field: format!("references[{i}].id"),
                code: "unknown_reference".to_owned(),
                message: format!("Unknown reference picture '{}'.", edit.id),
            }),
            Some(_) if !seen.insert(&edit.id) => errors.push(FieldValidationError {
                field: format!("references[{i}].id"),
                code: "duplicate_reference".to_owned(),
                message: format!("Duplicate reference picture '{}'.", edit.id),
            }),
            Some(found) => {
                let mut next = (*found).clone();
                next.note.clone_from(&edit.note);
                kept.push(next);
            }
        }
    }
    if let Some(first) = errors.first() {
        return Err(Spec002ApiError::unprocessable(
            first.message.clone(),
            errors,
        ));
    }
    Ok(kept)
}

async fn get_art_direction(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<ArtDirectionResponse>> {
    let root = project_root(&state, id).await?;
    match state.workspaces.lookup(&root).await? {
        WorkspaceLookup::Open(store) => {
            let response = match store.db().get_art_direction().await? {
                Some((art_direction, revision, updated_at_utc_ms)) => ArtDirectionResponse {
                    art_direction,
                    revision,
                    updated_at_utc_ms: Some(updated_at_utc_ms),
                    assets_made_before: None,
                },
                None => empty_response(),
            };
            Ok(Json(response))
        }
        WorkspaceLookup::Uninitialized(_) => Ok(Json(empty_response())),
        WorkspaceLookup::Outdated(paths) => {
            Err(WorkspaceUnavailable::outdated(&paths.workspace_root).into_api_error())
        }
        WorkspaceLookup::Unavailable(reason) => Err(reason.into_api_error()),
    }
}

async fn put_art_direction(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<ArtDirectionResponse>> {
    let root = project_root(&state, id).await?;
    ensure_no_secret(&body)?;

    let raw: RawSaveArtDirectionRequest =
        serde_json::from_value(body).map_err(|_| FieldValidationError {
            field: "body".to_owned(),
            code: "invalid_body".to_owned(),
            message: "The request body is not a valid art direction.".to_owned(),
        })?;

    let (palette, mut errors) = parse_palette(&raw.palette);
    let probe = ArtDirection {
        style: raw.style.clone(),
        palette: palette.clone(),
        avoid: raw.avoid.clone(),
        sizes: raw.sizes.clone(),
        references: raw.references.iter().map(placeholder_reference).collect(),
    };
    errors.extend(validate_art_direction(&probe));
    if let Some(first) = errors.first() {
        return Err(Spec002ApiError::unprocessable(
            first.message.clone(),
            errors,
        ));
    }

    let store = open_project_store_for_write(&state, &root).await?;
    let existing = store.db().get_art_direction().await?;
    let current_revision = existing.as_ref().map_or(0, |(_, rev, _)| *rev);
    if let Some(expected) = raw.base_revision
        && expected != current_revision
    {
        return Err(stale_revision_error(
            ART_DIRECTION_CONFLICT_MESSAGE.to_owned(),
            i64::from(current_revision),
        ));
    }

    let existing_refs = existing
        .map(|(art, _, _)| art.references)
        .unwrap_or_default();
    let references = resolve_references(&existing_refs, &raw.references)?;

    let art = ArtDirection {
        style: raw.style,
        palette,
        avoid: raw.avoid,
        sizes: raw.sizes,
        references,
    };
    let saved_revision = match store.db().save_art_direction(&art, raw.base_revision).await {
        Ok(rev) => rev,
        Err(DaemonError::Conflict {
            message,
            current_version,
        }) => return Err(stale_revision_error(message, current_version)),
        Err(err) => return Err(err.into()),
    };

    let (art_direction, revision, updated_at_utc_ms) = store
        .db()
        .get_art_direction()
        .await?
        .unwrap_or((art, saved_revision, now_utc_ms()));
    Ok(Json(ArtDirectionResponse {
        art_direction,
        revision,
        updated_at_utc_ms: Some(updated_at_utc_ms),
        assets_made_before: None,
    }))
}
