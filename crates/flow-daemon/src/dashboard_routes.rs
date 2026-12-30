//! Round Dashboard HTTP routes (nested under `/api`, behind the local boundary middleware):
//! `GET /api/sessions/{id}/dashboard` (read-only) and `PUT /api/sessions/{id}/pins`.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, patch, put},
};
use flow_contracts::{
    ActivityCalendarResponse, ActivityDayDetail, ActivityDaySession, DashboardFilterOption,
    FieldValidationError, FlowId, HomeStripDay, HomeStripResponse, PinDashboardMetricRequest,
    ProjectDashboardFilter, ProjectDashboardResponse, ProjectId, ProjectTileDef, ProjectTileId,
    ProjectTileInput, ProjectTilePatch, ProjectTileSource, SessionDashboardResponse, SessionId,
    now_utc_ms,
};
use flow_engine::activity_calendar::{
    ActivityFact, ActivityFactKind, MAX_CALENDAR_MONTHS, activity_calendar, calendar_window,
    day_sessions, parse_day_iso,
};
use flow_engine::{bucket_starts, dashboard_csv, tile_view};
use serde::{Deserialize, Serialize};

use crate::{
    dashboard_db::SessionPinsUpdate,
    error::Spec002ApiError,
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::ensure_no_secret,
    sessions_routes::find_session_store_for_write,
    triggers_service::list_triggers,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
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

// ─── PROJECT DASHBOARD (EPC-012 FTR-PROJECTDASH) ────────────────────────────

const MAX_TILE_TITLE_BYTES: usize = 128;
/// Every Dashboard read computes each tile over the window, so a project keeps at most this many.
pub const MAX_PROJECT_TILES: usize = 24;
const HOME_STRIP_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;

pub fn project_dashboard_router() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/dashboard", get(get_project_dashboard))
        .route(
            "/projects/{id}/dashboard/csv",
            get(get_project_dashboard_csv),
        )
        .route(
            "/projects/{id}/dashboard/tiles",
            get(list_project_tiles).post(create_project_tile),
        )
        .route(
            "/projects/{id}/dashboard/tiles/{tile_id}",
            patch(patch_project_tile).delete(delete_project_tile),
        )
        .route("/dashboard/home-strip", get(get_home_strip))
}

/// The project's store for reading: `None` when it cannot be read now (it is not opened, nor
/// upgraded: a GET changes nothing), and the Dashboard is then empty.
async fn project_store_ro(
    state: &AppState,
    pid: &ProjectId,
) -> Result<Option<Arc<WorkspaceStore>>, Spec002ApiError> {
    let entry = (state.db.get_workspace(pid).await?)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{pid}' not found")))?;
    Ok(match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => Some(store),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Outdated(_)
        | WorkspaceLookup::Uninitialized(_) => None,
    })
}

async fn project_store_rw(
    state: &AppState,
    pid: &ProjectId,
) -> Result<Arc<WorkspaceStore>, Spec002ApiError> {
    let entry = (state.db.get_workspace(pid).await?)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{pid}' not found")))?;
    open_project_store_for_write(state, &entry.root_path).await
}

fn check_title(title: &str) -> Result<String, Spec002ApiError> {
    let title = title.trim();
    if title.is_empty() || title.len() > MAX_TILE_TITLE_BYTES {
        let message = format!("A tile needs a title of at most {MAX_TILE_TITLE_BYTES} bytes.");
        return Err(Spec002ApiError::unprocessable(
            message.clone(),
            vec![field_err("title", "invalid", message)],
        ));
    }
    Ok(title.to_owned())
}

fn check_source(source: &ProjectTileSource) -> Result<(), Spec002ApiError> {
    match source {
        ProjectTileSource::Measure { .. } => Ok(()),
        ProjectTileSource::Pin { pin_name } => {
            let request = PinDashboardMetricRequest {
                pin_name: pin_name.clone(),
                label: None,
                unit: None,
            };
            validate_pin_requests("source", std::slice::from_ref(&request), false)
        }
    }
}

async fn build_dashboard(
    state: &AppState,
    pid: &ProjectId,
    filter: ProjectDashboardFilter,
) -> Result<ProjectDashboardResponse, Spec002ApiError> {
    let store = project_store_ro(state, pid).await?;
    let (bucket, starts) = bucket_starts(&filter, now_utc_ms());
    let from = starts.first().copied().unwrap_or(0);
    let to = filter.to_utc_ms.unwrap_or_else(now_utc_ms);
    let (mut tiles, mut records, mut window, mut triggers) = (vec![], vec![], vec![], vec![]);
    if let Some(store) = &store {
        tiles = store.db().list_project_tiles(pid).await?;
        records = store.db().list_session_measures(&filter, from, to).await?;
        let unfiltered = ProjectDashboardFilter::default();
        window = store
            .db()
            .list_session_measures(&unfiltered, from, to)
            .await?;
        triggers = list_triggers(store.db()).await?;
    }
    let flow_names: BTreeMap<FlowId, String> = (state.db.list_flows().await?)
        .into_iter()
        .map(|f| (f.id, f.name))
        .collect();
    let used_flows: BTreeSet<&FlowId> = window.iter().filter_map(|r| r.flow_id.as_ref()).collect();
    let used_triggers: BTreeSet<&str> = window
        .iter()
        .filter_map(|r| r.trigger_id.as_ref().map(|t| t.0.as_str()))
        .collect();
    let flows = used_flows
        .into_iter()
        .map(|id| DashboardFilterOption {
            id: id.as_str().to_owned(),
            label: flow_names
                .get(id)
                .cloned()
                .unwrap_or_else(|| "A removed flow".to_owned()),
        })
        .collect();
    let triggers = triggers
        .into_iter()
        .filter(|t| used_triggers.contains(t.id.0.as_str()))
        .map(|t| DashboardFilterOption {
            id: t.id.0,
            label: t.name,
        })
        .collect();
    let tiles = tiles
        .into_iter()
        .map(|tile| tile_view(tile, &records, &starts, bucket))
        .collect();
    Ok(ProjectDashboardResponse {
        project_id: pid.clone(),
        filter,
        bucket,
        bucket_starts_utc_ms: starts,
        tiles,
        flows,
        triggers,
    })
}

async fn get_project_dashboard(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(filter): Query<ProjectDashboardFilter>,
) -> Result<Json<ProjectDashboardResponse>, Spec002ApiError> {
    Ok(Json(
        build_dashboard(&state, &ProjectId::new(id), filter).await?,
    ))
}

async fn get_project_dashboard_csv(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(filter): Query<ProjectDashboardFilter>,
) -> Result<Response, Spec002ApiError> {
    let dashboard = build_dashboard(&state, &ProjectId::new(id), filter).await?;
    let name = format!("dashboard-{}.csv", dashboard.project_id);
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        dashboard_csv(&dashboard),
    )
        .into_response())
}

async fn list_project_tiles(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<ProjectTileDef>>, Spec002ApiError> {
    let pid = ProjectId::new(id);
    Ok(Json(match project_store_ro(&state, &pid).await? {
        Some(store) => store.db().list_project_tiles(&pid).await?,
        None => vec![],
    }))
}

async fn create_project_tile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<ProjectTileInput>,
) -> Result<(StatusCode, Json<ProjectTileDef>), Spec002ApiError> {
    let pid = ProjectId::new(id);
    ensure_no_secret(&input)?;
    let title = check_title(&input.title)?;
    check_source(&input.source)?;
    let store = project_store_rw(&state, &pid).await?;
    let existing = store.db().list_project_tiles(&pid).await?;
    if existing.len() >= MAX_PROJECT_TILES {
        let message =
            format!("A Dashboard holds at most {MAX_PROJECT_TILES} tiles; remove one first.");
        return Err(Spec002ApiError::unprocessable(
            message.clone(),
            vec![field_err("tiles", "too_many", message)],
        ));
    }
    let next = existing
        .iter()
        .map(|t| t.position.saturating_add(1))
        .max()
        .unwrap_or(0);
    let tile = ProjectTileDef {
        id: ProjectTileId::generate(),
        project_id: pid,
        title,
        source: input.source,
        mode: input.mode,
        position: input.position.unwrap_or(next),
    };
    store.db().save_project_tile(&tile).await?;
    Ok((StatusCode::CREATED, Json(tile)))
}

async fn patch_project_tile(
    State(state): State<AppState>,
    AxumPath((id, tile_id)): AxumPath<(String, String)>,
    Json(patch): Json<ProjectTilePatch>,
) -> Result<Json<ProjectTileDef>, Spec002ApiError> {
    let (pid, tid) = (ProjectId::new(id), ProjectTileId::new(tile_id));
    ensure_no_secret(&patch)?;
    let store = project_store_rw(&state, &pid).await?;
    let mut tile = (store.db().list_project_tiles(&pid).await?)
        .into_iter()
        .find(|t| t.id == tid)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Tile '{tid}' not found")))?;
    if let Some(title) = &patch.title {
        tile.title = check_title(title)?;
    }
    if let Some(mode) = patch.mode {
        tile.mode = mode;
    }
    if let Some(position) = patch.position {
        tile.position = position;
    }
    store.db().save_project_tile(&tile).await?;
    Ok(Json(tile))
}

async fn delete_project_tile(
    State(state): State<AppState>,
    AxumPath((id, tile_id)): AxumPath<(String, String)>,
) -> Result<StatusCode, Spec002ApiError> {
    let (pid, tid) = (ProjectId::new(id), ProjectTileId::new(tile_id));
    let store = project_store_rw(&state, &pid).await?;
    if store.db().delete_project_tile(&pid, &tid).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Spec002ApiError::not_found(format!(
            "Tile '{tid}' not found"
        )))
    }
}

fn whole(value: f64) -> u64 {
    if value.is_finite() && value > 0.0 {
        value.round() as u64
    } else {
        0
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HomeStripQuery {
    #[serde(default)]
    project_id: Option<String>,
}

/// The last 30 days across every known workspace that can be read now (or a single project when
/// `project_id` is given), from the stored numbers of the sessions that finished in them (never
/// totals the client made up).
async fn get_home_strip(
    State(state): State<AppState>,
    Query(query): Query<HomeStripQuery>,
) -> Result<Json<HomeStripResponse>, Spec002ApiError> {
    let project_id = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ProjectId::from);
    let to = now_utc_ms();
    let first_day = (to - (HOME_STRIP_DAYS - 1) * DAY_MS).div_euclid(DAY_MS) * DAY_MS;
    let mut records = Vec::new();
    for entry in state.db.list_workspaces().await? {
        if project_id.as_ref().is_some_and(|pid| pid != &entry.id) {
            continue;
        }
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            let filter = ProjectDashboardFilter::default();
            records.extend(
                store
                    .db()
                    .list_session_measures(&filter, first_day, to)
                    .await?,
            );
        }
    }
    let mut strip = HomeStripResponse {
        from_utc_ms: first_day,
        to_utc_ms: to,
        sessions: 0,
        succeeded: 0,
        failed: 0,
        cards_done: 0,
        tokens: 0,
        duration_ms: 0,
        reported_cost_usd: None,
        days: (0..HOME_STRIP_DAYS)
            .map(|d| HomeStripDay {
                day_start_utc_ms: first_day + d * DAY_MS,
                sessions: 0,
                tokens: 0,
            })
            .collect(),
    };
    for r in records.iter().filter(|r| !r.from_pin) {
        let day = usize::try_from((r.ended_at_utc_ms - first_day).div_euclid(DAY_MS)).ok();
        let slot = day.and_then(|d| strip.days.get_mut(d));
        match r.name.as_str() {
            // A session inside a tree counts as no session; its work adds into the totals.
            "succeeded" if r.top_session_id.is_some() => {}
            "succeeded" => {
                strip.sessions += 1;
                if r.value > 0.5 {
                    strip.succeeded += 1;
                } else {
                    strip.failed += 1;
                }
                if let Some(slot) = slot {
                    slot.sessions += 1;
                }
            }
            "tokens" => {
                strip.tokens = strip.tokens.saturating_add(whole(r.value));
                if let Some(slot) = slot {
                    slot.tokens = slot.tokens.saturating_add(whole(r.value));
                }
            }
            "duration_ms" => strip.duration_ms = strip.duration_ms.saturating_add(whole(r.value)),
            "cards_done" => {
                strip.cards_done = strip
                    .cards_done
                    .saturating_add(u32::try_from(whole(r.value)).unwrap_or(u32::MAX));
            }
            "reported_cost_usd" => {
                strip.reported_cost_usd = Some(strip.reported_cost_usd.unwrap_or(0.0) + r.value);
            }
            _ => {}
        }
    }
    Ok(Json(strip))
}

// ─── ACTIVITY CALENDAR (EPC-012 FTR-CALENDAR) ───────────────────────────────

/// The widest offset from UTC a place has, in minutes (UTC+14).
const MAX_OFFSET_MINUTES: i32 = 14 * 60;

pub fn activity_calendar_router() -> Router<AppState> {
    Router::new()
        .route("/activity/calendar", get(get_activity_calendar))
        .route("/activity/calendar/{day_iso}", get(get_activity_day))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CalendarQuery {
    #[serde(default)]
    months: Option<u32>,
    #[serde(default)]
    offset_minutes: Option<i32>,
    #[serde(default)]
    project_id: Option<String>,
}

impl CalendarQuery {
    fn offset(&self) -> i32 {
        self.offset_minutes
            .unwrap_or(0)
            .clamp(-MAX_OFFSET_MINUTES, MAX_OFFSET_MINUTES)
    }

    fn project_id(&self) -> Option<ProjectId> {
        self.project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ProjectId::from)
    }
}

/// What happened in one workspace since `since_utc_ms`: sessions started, cards delivered and
/// tokens of the runs, read from its stored rows. Only top sessions count as started; the runs
/// of a session inside a tree are its top session's.
async fn workspace_facts(
    store: &WorkspaceStore,
    since_utc_ms: i64,
) -> Result<Vec<ActivityFact>, Spec002ApiError> {
    let pool = store.db().pool();
    let map = |err: sqlx::Error| Spec002ApiError::from(crate::error::DaemonError::from(err));
    let mut facts = Vec::new();
    let started: Vec<(String, i64)> = sqlx::query_as(
        "SELECT id, created_at_utc_ms FROM sessions
             WHERE created_at_utc_ms >= ?1 AND parent_session_id IS NULL",
    )
    .bind(since_utc_ms)
    .fetch_all(pool)
    .await
    .map_err(map)?;
    for (id, at) in started {
        facts.push(ActivityFact {
            session_id: SessionId::new(id),
            at_utc_ms: at,
            kind: ActivityFactKind::Started,
        });
    }
    let delivered: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT session_id, delivered_at_utc_ms, COALESCE(json_array_length(record_json, '$.cards'), 0)
         FROM deliveries WHERE session_id IS NOT NULL AND delivered_at_utc_ms >= ?1",
    )
    .bind(since_utc_ms)
    .fetch_all(pool)
    .await
    .map_err(map)?;
    for (id, at, cards) in delivered {
        let cards = u32::try_from(cards).unwrap_or(0);
        facts.push(ActivityFact {
            session_id: SessionId::new(id),
            at_utc_ms: at,
            kind: ActivityFactKind::Delivered { cards },
        });
    }
    let runs: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT COALESCE(s.top_session_id, i.session_id), i.started_at_utc_ms,
            i.input_tokens + i.output_tokens
         FROM invocations i LEFT JOIN sessions s ON s.id = i.session_id
         WHERE i.session_id IS NOT NULL AND i.started_at_utc_ms >= ?1",
    )
    .bind(since_utc_ms)
    .fetch_all(pool)
    .await
    .map_err(map)?;
    for (id, at, tokens) in runs {
        let tokens = u64::try_from(tokens).unwrap_or(0);
        facts.push(ActivityFact {
            session_id: SessionId::new(id),
            at_utc_ms: at,
            kind: ActivityFactKind::Tokens { tokens },
        });
    }
    Ok(facts)
}

/// The facts of every known workspace that can be read now (or one project when `project_id`
/// is given); none is opened for writing.
async fn all_facts(
    state: &AppState,
    since_utc_ms: i64,
    project_id: Option<&ProjectId>,
) -> Result<
    Vec<(
        crate::projects_db::WorkspaceListEntry,
        Arc<WorkspaceStore>,
        Vec<ActivityFact>,
    )>,
    Spec002ApiError,
> {
    let mut out = Vec::new();
    for entry in state.db.list_workspaces().await? {
        if project_id.is_some_and(|pid| pid != &entry.id) {
            continue;
        }
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            let facts = workspace_facts(&store, since_utc_ms).await?;
            out.push((entry, store, facts));
        }
    }
    Ok(out)
}

/// The first moment that can fall in the window, a day early for the offset.
fn window_since(now: i64, months: u32, offset: i32) -> i64 {
    let (first, _) = calendar_window(now, months, offset);
    (first - 1) * 86_400_000
}

async fn get_activity_calendar(
    State(state): State<AppState>,
    Query(query): Query<CalendarQuery>,
) -> Result<Json<ActivityCalendarResponse>, Spec002ApiError> {
    let (now, months, offset) = (now_utc_ms(), query.months.unwrap_or(6), query.offset());
    let project_id = query.project_id();
    let facts: Vec<ActivityFact> = (all_facts(
        &state,
        window_since(now, months, offset),
        project_id.as_ref(),
    )
    .await?)
        .into_iter()
        .flat_map(|(_, _, f)| f)
        .collect();
    Ok(Json(activity_calendar(&facts, now, months, offset)))
}

async fn get_activity_day(
    State(state): State<AppState>,
    AxumPath(day_iso): AxumPath<String>,
    Query(query): Query<CalendarQuery>,
) -> Result<Json<ActivityDayDetail>, Spec002ApiError> {
    let Some(day) = parse_day_iso(&day_iso) else {
        let message = "The day is a date written YYYY-MM-DD.".to_owned();
        return Err(Spec002ApiError::unprocessable(
            message.clone(),
            vec![field_err("day_iso", "invalid", message)],
        ));
    };
    let (now, months, offset) = (now_utc_ms(), MAX_CALENDAR_MONTHS, query.offset());
    let project_id = query.project_id();
    let workspaces = all_facts(
        &state,
        window_since(now, months, offset),
        project_id.as_ref(),
    )
    .await?;
    let facts: Vec<ActivityFact> = workspaces
        .iter()
        .flat_map(|(_, _, f)| f.iter().cloned())
        .collect();
    let calendar = activity_calendar(&facts, now, months, offset);
    let found = calendar
        .days
        .into_iter()
        .find(|d| d.day_iso == day_iso && d.in_range);
    let day_row = found.ok_or_else(|| {
        Spec002ApiError::not_found(format!(
            "{day_iso} is not in the last {MAX_CALENDAR_MONTHS} months"
        ))
    })?;
    let mut sessions = Vec::new();
    for (entry, store, facts) in &workspaces {
        let numbers = day_sessions(facts, day, offset);
        if numbers.is_empty() {
            continue;
        }
        let listed = store
            .db()
            .list_sessions(Some((&entry.id, entry.name.as_str())))
            .await?;
        for session in listed {
            if let Some((started, delivered_cards, tokens)) = numbers.get(&session.id) {
                sessions.push(ActivityDaySession {
                    session_id: session.id.clone(),
                    title: session.title.clone(),
                    project_name: session.project_name.clone(),
                    status: session.status,
                    started: *started,
                    delivered_cards: *delivered_cards,
                    tokens: *tokens,
                });
            }
        }
    }
    sessions.sort_by(|a, b| {
        (&a.project_name, &a.title, &a.session_id).cmp(&(&b.project_name, &b.title, &b.session_id))
    });
    Ok(Json(ActivityDayDetail {
        day: day_row,
        sessions,
    }))
}
