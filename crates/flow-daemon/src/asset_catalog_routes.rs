#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The files a session collected (ASSETPATH-04F), read only: a page of the list, one file with
//! its earlier versions, and its kept bytes. The session id finds its workspace's store, opened
//! read-only; nothing here takes a lock, starts a process or writes. Whether the folder still
//! holds the file is read without following a link and changes nothing.

use std::{
    collections::BTreeSet,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderName, HeaderValue, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use flow_contracts::{
    ASSET_FILE_MAX_BYTES, AssetCatalogId, AssetCatalogRecord, AssetDetailResponse, AssetInProject,
    AssetMadeBy, AssetStore, AssetUsedBy, Blake3Hash, CardId, SESSION_ASSETS_PAGE_MAX,
    SceneManifest, Session, SessionAssetsResponse, SessionId, TurnId,
};
use flow_engine::{
    asset_paths::{ProjectFileSeen, asset_in_project},
    passive_mime,
};
use tokio::io::AsyncReadExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    asset_catalog_db::record_place_key,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    session_storage::checked,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn asset_catalog_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/assets", get(list_assets))
        .route("/sessions/{id}/assets/{asset_id}", get(asset_detail))
        .route(
            "/sessions/{id}/assets/{asset_id}/content",
            get(asset_content),
        )
}

#[derive(Debug, Default, serde::Deserialize)]
struct PageQuery {
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    tree: bool,
}

/// The store and session record of `sid`, opened read-only: 404 for an unknown session.
pub(crate) async fn session_store_and_session(
    state: &AppState,
    sid: &SessionId,
) -> ApiResult<(Arc<WorkspaceStore>, Session)> {
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                let session = store.db().get_session(&sid, project).await?;
                Ok(session.map(|session| (store, session)))
            }
        })
        .await?;
    found.into_write_result(format!("Session '{sid}' not found"))
}

/// The store of the session `sid`, opened read-only: 404 for an unknown session.
pub(crate) async fn session_store(
    state: &AppState,
    sid: &SessionId,
) -> ApiResult<Arc<WorkspaceStore>> {
    session_store_and_session(state, sid)
        .await
        .map(|(store, _)| store)
}

/// The kept file `aid` of the session `sid` (or a child session in `sid`'s tree) with its
/// scene's files: 404 for an unknown one or one of an unrelated session.
pub(crate) async fn asset_of(
    store: &WorkspaceStore,
    sid: &SessionId,
    aid: &str,
) -> ApiResult<(AssetCatalogRecord, Option<SceneManifest>)> {
    let found = store
        .db()
        .get_catalog_asset(&AssetCatalogId::new(aid))
        .await?;
    let Some((record, scene)) = found else {
        return Err(Spec002ApiError::not_found(format!(
            "Asset '{aid}' not found"
        )));
    };
    let in_scope = match record.session_id.as_ref() {
        Some(owner) if owner == sid => true,
        Some(owner) => store.db().session_tree_ids(sid).await?.contains(owner),
        None => false,
    };
    if !in_scope {
        return Err(Spec002ApiError::not_found(format!(
            "Asset '{aid}' not found"
        )));
    }
    Ok((record, scene))
}

async fn list_assets(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<SessionAssetsResponse>> {
    let sid = SessionId::new(id);
    let store = session_store(&state, &sid).await?;
    let before = page.before.map(AssetCatalogId::new);
    let limit = page.limit.unwrap_or(SESSION_ASSETS_PAGE_MAX);
    let listed = store
        .db()
        .list_session_assets_scoped(&sid, before.as_ref(), limit, page.tree)
        .await?;
    Ok(Json(listed))
}

async fn asset_detail(
    State(state): State<AppState>,
    AxumPath((id, asset_id)): AxumPath<(String, String)>,
) -> ApiResult<Json<AssetDetailResponse>> {
    let sid = SessionId::new(id);
    let (store, session) = session_store_and_session(&state, &sid).await?;
    let (asset, scene) = asset_of(&store, &sid, &asset_id).await?;
    let db = store.db();
    let versions = db
        .asset_versions(&record_place_key(&asset), &asset.relative_path)
        .await?
        .into_iter()
        .filter(|earlier| earlier.version < asset.version)
        .collect();
    let made = match &asset.made_by {
        AssetMadeBy::Try { try_id } => db.get_asset_try(try_id).await?,
        AssetMadeBy::NotReported => None,
    };
    let in_project = in_project(&store, &asset, scene.as_ref()).await?;
    let used_by = asset_used_by(&store, &session, &asset).await?;
    Ok(Json(AssetDetailResponse {
        asset,
        versions,
        made,
        scene,
        in_project,
        used_by: Some(used_by),
    }))
}

async fn asset_used_by(
    store: &WorkspaceStore,
    session: &Session,
    asset: &AssetCatalogRecord,
) -> Result<Vec<AssetUsedBy>, DaemonError> {
    let mut cards: BTreeSet<CardId> = asset.card_id.iter().cloned().collect();
    let mut turns: BTreeSet<TurnId> = asset.turn_id.iter().cloned().collect();
    let owner_sid = asset.session_id.as_ref().unwrap_or(&session.id);
    for sid in [
        Some(owner_sid),
        (owner_sid != &session.id).then_some(&session.id),
    ]
    .into_iter()
    .flatten()
    {
        cards.extend(
            store
                .db()
                .comment_card_ids_for_asset(sid, &asset.id)
                .await?,
        );
    }
    for turn in &session.turns {
        for out in turn
            .outputs
            .iter()
            .filter(|o| o.asset_hash.as_ref() == Some(&asset.file.hash))
        {
            turns.insert(turn.id.clone());
            if let Some(code) = out.card_code.as_deref()
                && let Some(card) = session.cards.iter().find(|c| c.code == code)
            {
                cards.insert(card.id.clone());
            }
        }
    }
    for rec in session
        .assets
        .iter()
        .filter(|r| r.blake3_hash.as_ref() == Some(&asset.file.hash))
    {
        turns.extend(rec.turn_id.clone());
    }
    let mut used: Vec<AssetUsedBy> = cards
        .into_iter()
        .map(|card_id| AssetUsedBy::Card { card_id })
        .chain(
            turns
                .into_iter()
                .map(|turn_id| AssetUsedBy::Turn { turn_id }),
        )
        .collect();
    if let Some(project_id) = &session.project_id
        && is_art_direction_reference(store, asset.file.hash.as_str()).await?
    {
        used.push(AssetUsedBy::ArtDirectionReference {
            project_id: project_id.clone(),
        });
    }
    Ok(used)
}

async fn is_art_direction_reference(
    store: &WorkspaceStore,
    hash: &str,
) -> Result<bool, DaemonError> {
    let raw_sources = [
        store.db().workspace_project_settings_raw().await?,
        tokio::fs::read_to_string(&store.paths().settings_file)
            .await
            .ok(),
    ];
    Ok(raw_sources.into_iter().flatten().any(|raw| {
        serde_json::from_str::<serde_json::Value>(&raw)
            .is_ok_and(|val| art_direction_has_hash(&val, hash))
    }))
}

fn art_direction_has_hash(root: &serde_json::Value, hash: &str) -> bool {
    let Some(ad) = root.get("art_direction") else {
        return false;
    };
    ["references", "reference_images", "reference_assets"]
        .iter()
        .filter_map(|key| ad.get(*key)?.as_array())
        .flatten()
        .any(|item| value_matches_hash(item, hash))
}

fn value_matches_hash(item: &serde_json::Value, hash: &str) -> bool {
    item.as_str() == Some(hash)
        || ["hash", "blake3_hash", "asset_hash"]
            .iter()
            .any(|k| item.get(*k).and_then(serde_json::Value::as_str) == Some(hash))
        || item
            .get("file")
            .is_some_and(|f| value_matches_hash(f, hash))
}

/// Whether the folder the file was collected in still holds the kept bytes (for a scene: its
/// entry page). A folder the project no longer links is not checked.
async fn in_project(
    store: &WorkspaceStore,
    asset: &AssetCatalogRecord,
    scene: Option<&SceneManifest>,
) -> ApiResult<AssetInProject> {
    let root: PathBuf = match &asset.folder_id {
        Some(id) => match store.db().get_linked_folder(id).await? {
            Some(folder) => folder.path,
            None => return Ok(AssetInProject::NotChecked),
        },
        None => store.paths().workspace_root.clone(),
    };
    let rel = match scene {
        Some(scene) => format!("{}/{}", asset.relative_path, scene.entry),
        None => asset.relative_path.clone(),
    };
    let seen = seen_at(&root, &rel, asset.file.size_bytes).await;
    Ok(asset_in_project(&asset.file, &seen))
}

/// What is at `root/rel`, looked at without following a link and hashed only when it has the
/// kept size and is at most [`ASSET_FILE_MAX_BYTES`].
async fn seen_at(root: &Path, rel: &str, kept_size: u64) -> ProjectFileSeen {
    let Ok(at) = checked(root, rel).await else {
        return ProjectFileSeen::NotAPlainFile;
    };
    let meta = match tokio::fs::symlink_metadata(&at).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound || err.kind() == ErrorKind::NotADirectory => {
            return ProjectFileSeen::NotThere;
        }
        Err(_) => return ProjectFileSeen::NotAPlainFile,
    };
    if !meta.file_type().is_file() {
        return ProjectFileSeen::NotAPlainFile;
    }
    let size_bytes = meta.len();
    let hash = if size_bytes == kept_size && size_bytes <= ASSET_FILE_MAX_BYTES {
        match hash_of(&at, &meta).await {
            Ok(Some(hash)) => Some(hash),
            Ok(None) => return ProjectFileSeen::NotAPlainFile,
            Err(_) => None,
        }
    } else {
        None
    };
    ProjectFileSeen::Plain { size_bytes, hash }
}

/// The hash of the file at `at`, read once up to its seen size; None when the file opened is
/// not the plain file seen (on Unix: another device or inode, so a link put there is never read).
async fn hash_of(at: &Path, seen: &std::fs::Metadata) -> std::io::Result<Option<Blake3Hash>> {
    let file = tokio::fs::File::open(at).await?;
    let opened = file.metadata().await?;
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        seen.dev() == opened.dev() && seen.ino() == opened.ino()
    };
    #[cfg(not(unix))]
    let same = true;
    if !(same && opened.is_file() && opened.len() == seen.len()) {
        return Ok(None);
    }
    let (mut reader, mut hasher) = (file.take(seen.len()), blake3::Hasher::new());
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buf).await?;
        let Some(chunk) = buf.get(..read).filter(|chunk| !chunk.is_empty()) else {
            break;
        };
        hasher.update(chunk);
    }
    Ok(Some(Blake3Hash::new(
        hasher.finalize().to_hex().to_string(),
    )))
}

/// The name a download is saved under: ASCII letters, digits, `.`, `-` and `_` only.
fn download_name(name: &str) -> String {
    let safe: String = (name.chars())
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    if safe.trim_matches('.').is_empty() {
        "asset".to_owned()
    } else {
        safe
    }
}

/// The kept bytes, streamed from the store, with the type of the row. Nothing served here may
/// run on this origin or be read by another one, and a type that is not passive is a download.
async fn asset_content(
    State(state): State<AppState>,
    AxumPath((id, asset_id)): AxumPath<(String, String)>,
    req: Request<Body>,
) -> ApiResult<Response> {
    let sid = SessionId::new(id);
    let store = session_store(&state, &sid).await?;
    let (asset, _) = asset_of(&store, &sid, &asset_id).await?;
    let blob = (store.asset_store().blob_path(&asset.file.hash)).map_err(DaemonError::Contract)?;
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
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    if status == StatusCode::OK || status == StatusCode::PARTIAL_CONTENT {
        let mime = asset.file.mime.as_str();
        let content_type = HeaderValue::from_str(mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream"));
        headers.insert(header::CONTENT_TYPE, content_type);
        if passive_mime(mime).is_none() {
            let name = download_name(&asset.file.filename);
            let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
                .unwrap_or(HeaderValue::from_static("attachment"));
            headers.insert(header::CONTENT_DISPOSITION, disposition);
        }
    }
    Ok(response)
}
