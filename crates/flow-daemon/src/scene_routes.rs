#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A scene an agent wrote (ASSET-04E): a page and what it loads, opened in its own browser tab.
//!
//! A path is served only when it equals an entry of the scene's stored list (ASSETPATH-04F), from
//! that entry's kept bytes and with that entry's type. No path on disk is built from a request,
//! so the scene's folder in the project is never read. Every response carries a policy under
//! which the page runs script without an origin of its own (it cannot read the app's storage,
//! and every write it tries fails the origin check), loads only files of this daemon, and can
//! call, post or send nothing. Having no origin, the page loads its own files as another site
//! would: the origin boundary lets a GET or HEAD of a scene's file through (`routes.rs`
//! `is_scene_path`), the resource policy is `cross-origin`, and no CORS header is ever sent, so
//! no other page can read the bytes. A GET: the store is opened read-only, nothing is locked,
//! started or written.

use axum::{
    Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{HeaderName, HeaderValue, Request, StatusCode, header},
    middleware::map_response,
    response::{IntoResponse, Response},
    routing::get,
};
use flow_contracts::{
    ASSET_RELATIVE_PATH_MAX_CHARS, AssetKind, AssetStore, SessionId, is_safe_relative_path,
};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    asset_catalog_routes::{asset_of, session_store},
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
};

/// The policy of every response under a scene's address.
pub const SCENE_CONTENT_SECURITY_POLICY: &str = "sandbox allow-scripts; default-src 'self'; connect-src 'none'; form-action 'none'; base-uri 'none'";

pub fn scene_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/assets/{asset_id}/scene/{*path}",
            get(scene_file),
        )
        .route_layer(map_response(scene_headers))
}

/// The headers of every response of the route, a refusal too.
async fn scene_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SCENE_CONTENT_SECURITY_POLICY),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("cross-origin"),
    );
    response
}

/// Whether `path` can name a file inside a scene: relative, at most
/// [`ASSET_RELATIVE_PATH_MAX_CHARS`] long, plain parts with `/` between them, none of them `.`,
/// `..`, `.git` or `.prometheon`.
fn plain_scene_path(path: &str) -> bool {
    let reserved = |part: &str| {
        part.is_empty()
            || part == "."
            || part.eq_ignore_ascii_case(".git")
            || part.eq_ignore_ascii_case(flow_contracts::WORKSPACE_DIR_NAME)
    };
    path.chars().count() <= ASSET_RELATIVE_PATH_MAX_CHARS as usize
        && !path.contains('\\')
        && path.trim() == path
        && is_safe_relative_path(path)
        && !path.split('/').any(reserved)
}

/// `GET /api/sessions/{id}/assets/{asset_id}/scene/{*path}`: one file of a kept scene. 404 for
/// an unknown session or asset, an asset that is not a scene, and a path that is not plain or not
/// in the scene's list.
async fn scene_file(
    State(state): State<AppState>,
    AxumPath((id, asset_id, path)): AxumPath<(String, String, String)>,
    req: Request<Body>,
) -> Result<Response, Spec002ApiError> {
    let missing = || Spec002ApiError::not_found("This scene has no such file");
    if !plain_scene_path(&path) {
        return Err(missing());
    }
    let sid = SessionId::new(id);
    let store = session_store(&state, &sid).await?;
    let (asset, scene) = asset_of(&store, &sid, &asset_id).await?;
    let entry = (scene.filter(|_| asset.file.kind == AssetKind::Scene))
        .and_then(|scene| scene.files.into_iter().find(|file| file.path == path))
        .ok_or_else(missing)?;
    let blob = (store.asset_store().blob_path(&entry.hash)).map_err(DaemonError::Contract)?;
    let served = match ServeFile::new(&blob).oneshot(req).await {
        Ok(served) => served,
        Err(never) => match never {},
    };
    let mut response = served.map(Body::new).into_response();
    if matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT
    ) {
        let content_type = HeaderValue::from_str(&entry.mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream"));
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, content_type);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::plain_scene_path;

    #[test]
    fn only_a_plain_path_inside_the_scene_is_asked_for() {
        let long = "a/".repeat(120) + "b";
        for (path, plain) in [
            ("index.html", true),
            ("js/app.js", true),
            ("../index.html", false),
            ("js/../../x", false),
            ("/etc/passwd", false),
            ("C:/x", false),
            ("js\\app.js", false),
            (".prometheon/store.db", false),
            ("js/.PROMETHEON/x", false),
            (".git/config", false),
            ("./index.html", false),
            ("js//app.js", false),
            (" index.html", false),
            ("a\0b", false),
            (long.as_str(), false),
        ] {
            assert_eq!(plain_scene_path(path), plain, "{path:?}");
        }
    }
}
