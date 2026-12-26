#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET`/`PUT /api/projects/{id}/art-direction` (ART-03B) and reference picture upload,
//! promote-from-asset, delete and content streaming routes (ART-03C).
//!
//! `GET` routes open the workspace store read-only (taking no lock and writing nothing). Writes
//! reject secrets, bad colours, unsupported files, limit breaches, control characters and unknown
//! IDs, and save through [`crate::WorkspaceDb::save_art_direction`].

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path as AxumPath, Query, State},
    http::{HeaderName, HeaderValue, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use flow_contracts::{
    ART_REFERENCE_ID_PREFIX, ART_REFERENCE_MAX_BYTES, ART_REFERENCE_NOTE_MAX_CHARS,
    ART_REFERENCE_PRODUCER, ART_REFERENCES_MAX, ArtDirection, ArtDirectionResponse, ArtReference,
    ArtReferenceEdit, ArtReferenceId, AssetHandle, AssetKind, AssetStore, Blake3Hash,
    FieldValidationError, HexColor, NodeId, PaletteColor, ProjectId, UseAsReferenceRequest,
    UsualSize, generate_prefixed_ulid, now_utc_ms,
};
use flow_engine::{
    art_direction::{clean_reference_label, validate_art_direction},
    asset_probe::{ProbedFile, is_hand_in_picture, probe_file_type},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    art_direction_db::ART_DIRECTION_CONFLICT_MESSAGE,
    error::{DaemonError, Spec002ApiError},
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::ensure_no_secret,
    workspace_stores::{WorkspaceLookup, WorkspaceStore, WorkspaceUnavailable},
};

type ApiResult<T> = Result<T, Spec002ApiError>;

/// Enough of a picture's leading bytes to identify PNG, JPEG, GIF or WebP.
const PICTURE_HEAD_BYTES: u64 = 16;
const MAX_SAVE_ATTEMPTS: usize = 5;

/// Builds the sub-router for project art direction endpoints (nested under `/api`).
pub fn art_direction_router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{id}/art-direction",
            get(get_art_direction).put(put_art_direction),
        )
        .route(
            "/projects/{id}/art-direction/references",
            post(upload_reference),
        )
        .route(
            "/projects/{id}/art-direction/references/from-asset",
            post(use_as_reference),
        )
        .route(
            "/projects/{id}/art-direction/references/{reference_id}",
            delete(delete_reference),
        )
        .route(
            "/projects/{id}/art-direction/references/{reference_id}/content",
            get(reference_content),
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
                Some(loaded) => build_response(&store, loaded).await?,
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

    let response = load_after_save(&store, art, saved_revision).await?;
    Ok(Json(response))
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct UploadReferenceQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

fn ref_err(status: StatusCode, field: &str, code: &str, message: &str) -> Spec002ApiError {
    Spec002ApiError::new(
        status,
        message.to_owned(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message: message.to_owned(),
        }],
    )
}

fn too_large() -> Spec002ApiError {
    ref_err(
        StatusCode::PAYLOAD_TOO_LARGE,
        "file",
        "payload_too_large",
        "The picture is larger than 10 MB.",
    )
}

fn too_many() -> Spec002ApiError {
    ref_err(
        StatusCode::UNPROCESSABLE_ENTITY,
        "references",
        "too_many",
        "At most 6 reference pictures. Remove one first.",
    )
}

fn probe_picture(head: &[u8]) -> ApiResult<ProbedFile> {
    probe_file_type(head)
        .filter(is_hand_in_picture)
        .ok_or_else(|| {
            ref_err(
                StatusCode::UNPROCESSABLE_ENTITY,
                "file",
                "unsupported_picture",
                "Upload a PNG, JPEG, WebP or GIF picture.",
            )
        })
}

fn validate_note(note: Option<&str>) -> ApiResult<()> {
    let Some(note) = note else {
        return Ok(());
    };
    let mut errors = Vec::new();
    if note.chars().count() > ART_REFERENCE_NOTE_MAX_CHARS as usize {
        errors.push(FieldValidationError {
            field: "note".to_owned(),
            code: "too_long".to_owned(),
            message: "A reference's line has at most 200 characters.".to_owned(),
        });
    }
    if note.chars().any(char::is_control) {
        errors.push(FieldValidationError {
            field: "note".to_owned(),
            code: "control_character".to_owned(),
            message: "Remove the control character.".to_owned(),
        });
    }
    match errors.first() {
        Some(first) => Err(Spec002ApiError::unprocessable(
            first.message.clone(),
            errors,
        )),
        None => Ok(()),
    }
}

fn resolve_label(raw: Option<&str>, fallback: Option<&str>, probed: ProbedFile) -> String {
    for candidate in [raw, fallback].into_iter().flatten() {
        let cleaned = clean_reference_label(candidate);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    let ext = probed.extensions.first().copied().unwrap_or("img");
    format!("reference.{ext}")
}

async fn build_response(
    store: &WorkspaceStore,
    (art_direction, revision, updated_at_utc_ms): (ArtDirection, u32, i64),
) -> ApiResult<ArtDirectionResponse> {
    let assets_made_before = if revision == 0 {
        None
    } else {
        Some(
            store
                .db()
                .count_assets_made_before(updated_at_utc_ms)
                .await?,
        )
    };
    Ok(ArtDirectionResponse {
        art_direction,
        revision,
        updated_at_utc_ms: Some(updated_at_utc_ms),
        assets_made_before,
    })
}

async fn load_after_save(
    store: &WorkspaceStore,
    fallback: ArtDirection,
    rev: u32,
) -> ApiResult<ArtDirectionResponse> {
    let loaded = store
        .db()
        .get_art_direction()
        .await?
        .unwrap_or((fallback, rev, now_utc_ms()));
    build_response(store, loaded).await
}

async fn inspect_existing_blob(
    store: &WorkspaceStore,
    hash: &Blake3Hash,
) -> ApiResult<(PathBuf, u64, ProbedFile)> {
    let missing =
        || Spec002ApiError::not_found(format!("Asset '{hash}' not found in this project"));
    let blob = store.asset_store().blob_path(hash).map_err(|_| missing())?;
    let meta = tokio::fs::symlink_metadata(&blob)
        .await
        .map_err(|_| missing())?;
    if !meta.file_type().is_file() {
        return Err(missing());
    }
    let file = tokio::fs::File::open(&blob)
        .await
        .map_err(DaemonError::from)?;
    let opened = file.metadata().await.map_err(DaemonError::from)?;
    if !opened.is_file() {
        return Err(missing());
    }
    let size_bytes = opened.len();
    if size_bytes > ART_REFERENCE_MAX_BYTES {
        return Err(too_large());
    }
    let mut head = Vec::with_capacity(PICTURE_HEAD_BYTES as usize);
    file.take(PICTURE_HEAD_BYTES)
        .read_to_end(&mut head)
        .await
        .map_err(DaemonError::from)?;
    Ok((blob, size_bytes, probe_picture(&head)?))
}

async fn mutate_art<F>(
    store: &WorkspaceStore,
    mut edit: F,
) -> ApiResult<(StatusCode, Json<ArtDirectionResponse>)>
where
    F: FnMut(&mut ArtDirection) -> ApiResult<Option<StatusCode>>,
{
    for _ in 0..MAX_SAVE_ATTEMPTS {
        let existing = store.db().get_art_direction().await?;
        let current_rev = existing.as_ref().map_or(0, |(_, rev, _)| *rev);
        let mut art = existing
            .as_ref()
            .map(|(a, _, _)| a.clone())
            .unwrap_or_default();
        let Some(status) = edit(&mut art)? else {
            let resp = match existing {
                Some(loaded) => build_response(store, loaded).await?,
                None => empty_response(),
            };
            return Ok((StatusCode::OK, Json(resp)));
        };
        match store.db().save_art_direction(&art, Some(current_rev)).await {
            Ok(rev) => return Ok((status, Json(load_after_save(store, art, rev).await?))),
            Err(DaemonError::Conflict { .. }) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(Spec002ApiError::conflict(
        ART_DIRECTION_CONFLICT_MESSAGE.to_owned(),
        Vec::new(),
    ))
}

async fn append_reference(
    store: &WorkspaceStore,
    file: AssetHandle,
    note: Option<String>,
) -> ApiResult<(StatusCode, Json<ArtDirectionResponse>)> {
    mutate_art(store, |art| {
        if art.references.iter().any(|r| r.file.hash == file.hash) {
            return Ok(None);
        }
        if art.references.len() >= ART_REFERENCES_MAX as usize {
            return Err(too_many());
        }
        art.references.push(ArtReference {
            id: ArtReferenceId::new(generate_prefixed_ulid(ART_REFERENCE_ID_PREFIX)),
            file: file.clone(),
            note: note.clone(),
            added_at_utc_ms: now_utc_ms(),
        });
        Ok(Some(StatusCode::CREATED))
    })
    .await
}

async fn upload_reference(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<UploadReferenceQuery>,
    body: Body,
) -> ApiResult<(StatusCode, Json<ArtDirectionResponse>)> {
    let root = project_root(&state, id).await?;
    ensure_no_secret(&query)?;
    validate_note(query.note.as_deref())?;

    let cap = usize::try_from(ART_REFERENCE_MAX_BYTES).unwrap_or(usize::MAX);
    let bytes = to_bytes(body, cap).await.map_err(|_| too_large())?;
    let probed = probe_picture(&bytes)?;
    let hash = Blake3Hash::new(blake3::hash(&bytes).to_hex().to_string());

    let store = open_project_store_for_write(&state, &root).await?;
    if let Some(loaded) = store.db().get_art_direction().await? {
        if loaded.0.references.iter().any(|r| r.file.hash == hash) {
            return Ok((StatusCode::OK, Json(build_response(&store, loaded).await?)));
        }
        if loaded.0.references.len() >= ART_REFERENCES_MAX as usize {
            return Err(too_many());
        }
    }

    let label = resolve_label(query.name.as_deref(), None, probed);
    let producer = NodeId::new(ART_REFERENCE_PRODUCER);
    let file = store
        .asset_store()
        .put_bytes(&bytes, &label, probed.kind, probed.mime, &producer)
        .await
        .map_err(DaemonError::Contract)?;
    append_reference(&store, file, query.note).await
}

async fn use_as_reference(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<ArtDirectionResponse>)> {
    let root = project_root(&state, id).await?;
    ensure_no_secret(&body)?;

    let req: UseAsReferenceRequest =
        serde_json::from_value(body).map_err(|_| FieldValidationError {
            field: "body".to_owned(),
            code: "invalid_body".to_owned(),
            message: "The request body is not a valid reference promotion.".to_owned(),
        })?;
    validate_note(req.note.as_deref())?;

    let store = open_project_store_for_write(&state, &root).await?;
    let (_, size_bytes, probed) = inspect_existing_blob(&store, &req.hash).await?;
    let existing_meta = store.db().get_asset_metadata(&req.hash).await?;
    let file = AssetHandle {
        hash: req.hash,
        kind: probed.kind,
        mime: probed.mime.to_owned(),
        size_bytes,
        filename: resolve_label(
            req.name.as_deref(),
            existing_meta.as_ref().map(|m| m.filename.as_str()),
            probed,
        ),
        producer_node: existing_meta
            .map_or_else(|| NodeId::new(ART_REFERENCE_PRODUCER), |m| m.producer_node),
    };
    append_reference(&store, file, req.note).await
}

async fn delete_reference(
    State(state): State<AppState>,
    AxumPath((id, reference_id)): AxumPath<(String, String)>,
) -> ApiResult<Json<ArtDirectionResponse>> {
    let root = project_root(&state, id).await?;
    let store = open_project_store_for_write(&state, &root).await?;
    let ref_id = ArtReferenceId::new(reference_id);
    let (_, body) = mutate_art(&store, |art| {
        let Some(pos) = art.references.iter().position(|r| r.id == ref_id) else {
            return Err(Spec002ApiError::not_found(format!(
                "Reference picture '{ref_id}' not found"
            )));
        };
        art.references.remove(pos);
        Ok(Some(StatusCode::OK))
    })
    .await?;
    Ok(body)
}

async fn reference_content(
    State(state): State<AppState>,
    AxumPath((id, reference_id)): AxumPath<(String, String)>,
    req: Request<Body>,
) -> ApiResult<Response> {
    let root = project_root(&state, id).await?;
    let missing =
        || Spec002ApiError::not_found(format!("Reference picture '{reference_id}' not found"));
    let store = match state.workspaces.lookup(&root).await? {
        WorkspaceLookup::Open(store) => store,
        WorkspaceLookup::Uninitialized(_) => return Err(missing()),
        WorkspaceLookup::Outdated(paths) => {
            return Err(WorkspaceUnavailable::outdated(&paths.workspace_root).into_api_error());
        }
        WorkspaceLookup::Unavailable(reason) => return Err(reason.into_api_error()),
    };
    let ref_id = ArtReferenceId::new(reference_id.clone());
    let reference = store
        .db()
        .get_art_direction()
        .await?
        .and_then(|(art, _, _)| art.references.into_iter().find(|r| r.id == ref_id))
        .ok_or_else(missing)?;
    let (blob, _, probed) = inspect_existing_blob(&store, &reference.file.hash).await?;
    let served = match ServeFile::new(&blob).oneshot(req).await {
        Ok(served) => served,
        Err(never) => match never {},
    };
    let mut response = served.map(Body::new).into_response();
    let status = response.status();
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    // `same-site`: the desktop app's dev page (`127.0.0.1:5173`) loads it from the daemon's port.
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-site"),
    );
    if status == StatusCode::OK || status == StatusCode::PARTIAL_CONTENT {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(probed.mime));
    }
    Ok(response)
}
