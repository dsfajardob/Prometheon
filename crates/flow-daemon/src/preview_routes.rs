//! HTTP routes for isolated folder/worktree previews and command acceptance (FTR-PREVIEW).

use axum::routing::{get, post};
use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
};
use flow_contracts::{
    CardId, CardKind, LinkedFolder, PreviewInstance, PreviewLogResponse, PreviewMode, SessionCard,
    SessionId, StartPreviewRequest, now_utc_ms,
};
use flow_engine::{PreviewRefusal, accept_proposed_preview_command};
use serde::Deserialize;

use crate::preview_manager::{field_err, map_preview_refusal, nf, preview_env};
use crate::projects_routes::find_folder_across_workspaces;
use crate::{definitions::ensure_no_secret, error::Spec002ApiError, routes::AppState};

type ApiRes<T> = Result<Json<T>, Spec002ApiError>;
type St = State<AppState>;
type PathId = AxumPath<String>;
#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    session_id: Option<SessionId>,
    card_id: Option<CardId>,
    folder_id: Option<String>,
}

pub fn preview_router() -> Router<AppState> {
    Router::new()
        .route("/previews", get(list_previews))
        .route("/previews/start", post(start_preview))
        .route("/previews/{id}/open", post(open_preview))
        .route("/previews/{id}/stop", post(stop_preview))
        .route("/previews/{id}/logs", get(get_preview_logs))
        .route("/folders/{id}/preview/accept", post(accept_folder_preview))
}

async fn list_previews(State(s): St, Query(q): Query<ListQuery>) -> Json<Vec<PreviewInstance>> {
    Json(
        s.previews
            .list((
                q.session_id.as_ref(),
                q.card_id.as_ref(),
                q.folder_id.as_deref(),
            ))
            .await,
    )
}
async fn start_preview(
    State(s): St,
    Json(req): Json<StartPreviewRequest>,
) -> Result<(StatusCode, Json<PreviewInstance>), Spec002ApiError> {
    let fid = &req.folder_id;
    let found = find_folder_across_workspaces(&s, fid, true).await?;
    let (_, store, mut folder) = found.into_write_result(format!("Folder '{fid}' not found"))?;
    let (mut dir, mut key) = (folder.path.clone(), format!("folder:{}", folder.id));
    if let Some(sid) = req.session_id.as_ref() {
        let db = store.db();
        let ses = db
            .get_session(sid, None)
            .await?
            .ok_or_else(|| nf("Session", sid))?;
        let wt_of = |c| {
            store
                .paths()
                .card_worktree(sid, &folder.id, c)
                .filter(|d| d.is_dir())
        };
        let wt = if let Some(cid) = req.card_id.as_ref() {
            if !ses.cards.iter().any(|c| &c.id == cid) {
                return Err(nf("Card", cid));
            }
            key = format!("card:{sid}:{}:{cid}", folder.id);
            wt_of(cid)
        } else {
            key = format!("session:{sid}:{}", folder.id);
            let is_int = |c: &&SessionCard| c.kind == Some(CardKind::Integration);
            ses.cards
                .iter()
                .rev()
                .filter(is_int)
                .find_map(|c| wt_of(&c.id))
        };
        dir = wt.unwrap_or(dir);
    } else if req.card_id.is_some() {
        let (u, m) = (
            StatusCode::UNPROCESSABLE_ENTITY,
            "session_id required with card_id".into(),
        );
        return Err(field_err(u, "session_id", "required", m));
    }
    let root = &store.paths().workspace_root;
    let env = preview_env(&s.environment.catalog, root).await?;
    let (inst, warn) = s.previews.start(&folder, &req, dir, key, &env).await?;
    let ack = req.acknowledge_first_start_warning == Some(true);
    let unw = folder.preview_first_start_warned_at_utc_ms.is_none();
    if warn || (inst.mode == PreviewMode::StaticFiles && unw && ack) {
        folder.preview_first_start_warned_at_utc_ms = Some(now_utc_ms());
        store.db().upsert_linked_folder(&folder).await?;
    }
    Ok((StatusCode::CREATED, Json(inst)))
}
async fn open_preview(State(s): St, AxumPath(id): PathId) -> ApiRes<PreviewInstance> {
    Ok(Json(s.previews.open(&id).await?))
}
async fn stop_preview(State(s): St, AxumPath(id): PathId) -> ApiRes<PreviewInstance> {
    Ok(Json(s.previews.stop(&id).await?))
}
async fn get_preview_logs(State(s): St, AxumPath(id): PathId) -> ApiRes<PreviewLogResponse> {
    let logs = s.previews.get_logs(&id).await;
    logs.map(Json).ok_or_else(|| nf("Preview", &id))
}
async fn accept_folder_preview(State(s): St, AxumPath(id): PathId) -> ApiRes<LinkedFolder> {
    let found = find_folder_across_workspaces(&s, &id, true).await?;
    let (_, store, mut folder) = found.into_write_result(format!("Folder '{id}' not found"))?;
    let prop = folder.proposed_preview_command.as_deref().map(str::trim);
    let cur = folder.preview_command.as_deref().map(str::trim);
    let (prop, cur) = (
        prop.filter(|t| !t.is_empty()),
        cur.filter(|t| !t.is_empty()),
    );
    let (field, cand) = match (prop, cur) {
        (Some(p), _) => ("proposed_preview_command", p),
        (None, Some(c)) => ("preview_command", c),
        (None, None) => return Err(map_preview_refusal(PreviewRefusal::CommandUnread)),
    };
    if let Err(e) = ensure_no_secret(&cand) {
        let u = StatusCode::UNPROCESSABLE_ENTITY;
        return Err(field_err(u, field, "secret_detected", e.message));
    }
    let now = now_utc_ms();
    if prop.is_some() {
        accept_proposed_preview_command(&mut folder, now).map_err(map_preview_refusal)?;
    } else {
        folder.preview_command_read_at_utc_ms = Some(now);
    }
    store.db().upsert_linked_folder(&folder).await?;
    crate::folder_probe::probe_existing_folder(&mut folder, false).await;
    Ok(Json(folder))
}
