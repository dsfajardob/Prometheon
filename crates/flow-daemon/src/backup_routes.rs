//! HTTP routes for workspace disk usage, single-file BLAKE3 backups, restore preview/execution
//! (with active-run conflict guard), and opt-in daily backup scheduling (HC2, HC8).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use flow_contracts::{
    BlobSweepReport, CreateBackupRequest, CreateBackupResponse, DailyBackupSchedule,
    FieldValidationError, ProjectId, RestoreBackupRequest, RestoreBackupResponse, RestorePreview,
    StorageSettingsResponse, StorageUsageBreakdown, StorageUsageCategory as Cat,
    StorageUsageCategoryEntry, StorageUsageResponse, UpdateStorageSettingsRequest, WorkspacePaths,
    now_utc_ms,
};
use flow_engine::is_daily_backup_due;
use serde::Deserialize;
use tokio::{
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    backup::{
        CreateBackupOptions, create_workspace_backup, preview_workspace_restore,
        restore_workspace_backup, scan_workspace_storage_usage,
    },
    error::{DaemonError, Spec002ApiError},
    retention_gc::sweep_known_workspaces,
    routes::AppState,
    settings::{read_daily_backup_schedule, update_daily_backup_schedule},
    workspace_stores::{ExclusiveClosedMode, is_blank_or_relative_path, validate_workspace_dir},
};

/// Polling cadence for checking whether the opt-in 24-hour workspace backup is due.
pub const DAILY_BACKUP_CHECK_INTERVAL: Duration = Duration::from_secs(60);

const ALL_CATS: [Cat; 7] = [
    Cat::Database,
    Cat::Assets,
    Cat::Runs,
    Cat::Worktrees,
    Cat::Documents,
    Cat::Backups,
    Cat::Other,
];

#[derive(Debug, Default, Deserialize)]
struct UsageQuery {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    workspace_root: Option<PathBuf>,
}

/// Summary of one opt-in daily automatic backup tick.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DailyBackupTickReport {
    pub ran: bool,
    pub backed_up: Vec<PathBuf>,
    pub skipped: usize,
    pub failed: usize,
}

/// Sub-router exposing the 6 storage/backup endpoints under `/api`.
pub fn backup_router() -> Router<AppState> {
    Router::new()
        .route("/storage/usage", get(get_storage_usage))
        .route("/storage/backup", post(create_backup))
        .route("/storage/restore/preview", post(preview_restore))
        .route("/storage/restore", post(restore_backup))
        .route("/storage/settings", patch(patch_storage_settings))
        .route("/storage/gc", post(run_blob_gc))
}

fn require_absolute_path(path: &Path, field: &str) -> Result<(), Spec002ApiError> {
    if !is_blank_or_relative_path(path) {
        return Ok(());
    }
    let message = format!("'{field}' must be an explicit absolute path");
    Err(Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: "invalid_path".to_owned(),
            message,
        }],
    ))
}

async fn resolve_workspace(
    state: &AppState,
    pid: Option<&ProjectId>,
    root: Option<&Path>,
) -> Result<(WorkspacePaths, Option<ProjectId>, Option<String>), Spec002ApiError> {
    let data_dir = Some(state.data_dir.as_path());
    match (pid, root) {
        (Some(pid), maybe_root) => {
            let entry =
                state.db.get_workspace(pid).await?.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Project '{pid}' not found"))
                })?;
            let paths = validate_workspace_dir(&entry.root_path, data_dir).await?;
            if let Some(raw) = maybe_root
                && validate_workspace_dir(raw, data_dir).await?.workspace_root
                    != paths.workspace_root
            {
                return Err(Spec002ApiError::bad_request(
                    "project_id and workspace_root refer to different workspaces",
                ));
            }
            Ok((paths, Some(entry.id), Some(entry.name)))
        }
        (None, Some(raw)) => {
            let paths = validate_workspace_dir(raw, data_dir).await?;
            for entry in state.db.list_workspaces().await? {
                if let Ok(known) = validate_workspace_dir(&entry.root_path, data_dir).await
                    && known.workspace_root == paths.workspace_root
                {
                    return Ok((paths, Some(entry.id), Some(entry.name)));
                }
            }
            let name = paths
                .workspace_root
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned);
            Ok((paths, None, name))
        }
        (None, None) => Err(Spec002ApiError::bad_request(
            "project_id or workspace_root is required",
        )),
    }
}

fn aggregate_usage(
    workspaces: Vec<StorageUsageBreakdown>,
    daily_backup: DailyBackupSchedule,
) -> StorageUsageResponse {
    let mut totals: BTreeMap<_, _> = ALL_CATS.into_iter().map(|c| (c, (0_u64, 0_u64))).collect();
    let (mut total_bytes, mut total_files) = (0_u64, 0_u64);
    for ws in &workspaces {
        total_bytes = total_bytes.saturating_add(ws.total_bytes);
        total_files = total_files.saturating_add(ws.total_files);
        for item in &ws.categories {
            if let Some((b, f)) = totals.get_mut(&item.category) {
                *b = b.saturating_add(item.bytes);
                *f = f.saturating_add(item.file_count);
            }
        }
    }
    let categories = ALL_CATS
        .into_iter()
        .map(|category| {
            let (bytes, file_count) = totals.get(&category).copied().unwrap_or((0, 0));
            StorageUsageCategoryEntry {
                category,
                bytes,
                file_count,
            }
        })
        .collect();
    StorageUsageResponse {
        total_bytes,
        total_files,
        categories,
        workspaces,
        daily_backup,
        measured_at_utc_ms: now_utc_ms(),
    }
}

/// `POST /api/storage/gc`: sweeps the blobs no record names from every known workspace now
/// ([`crate::retention_gc`]) and answers what went.
async fn run_blob_gc(State(state): State<AppState>) -> Json<BlobSweepReport> {
    Json(Box::pin(sweep_known_workspaces(&state, now_utc_ms())).await)
}

async fn get_storage_usage(
    State(state): State<AppState>,
    Query(query): Query<UsageQuery>,
) -> Result<Json<StorageUsageResponse>, Spec002ApiError> {
    let pid = query
        .project_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(ProjectId::new);
    let mut breakdowns = Vec::new();
    if pid.is_some() || query.workspace_root.is_some() {
        let (paths, id, _) =
            resolve_workspace(&state, pid.as_ref(), query.workspace_root.as_deref()).await?;
        breakdowns.push(scan_workspace_storage_usage(&paths, id).await?);
    } else {
        for entry in state.db.list_workspaces().await? {
            if let Ok(paths) = validate_workspace_dir(&entry.root_path, Some(&state.data_dir)).await
            {
                breakdowns.push(scan_workspace_storage_usage(&paths, Some(entry.id)).await?);
            }
        }
    }
    let daily_backup = read_daily_backup_schedule(&state.data_dir).await?;
    Ok(Json(aggregate_usage(breakdowns, daily_backup)))
}

async fn create_backup(
    State(state): State<AppState>,
    Json(req): Json<CreateBackupRequest>,
) -> Result<(StatusCode, Json<CreateBackupResponse>), Spec002ApiError> {
    if let Some(dest) = req.destination.as_deref() {
        require_absolute_path(dest, "destination")?;
    }
    let (paths, project_id, workspace_name) = resolve_workspace(
        &state,
        req.project_id.as_ref(),
        req.workspace_root.as_deref(),
    )
    .await?;
    let opts = CreateBackupOptions {
        project_id,
        workspace_name,
        destination: req.destination,
    };
    let created = create_workspace_backup(&paths, opts).await?;
    Ok((
        StatusCode::CREATED,
        Json(CreateBackupResponse {
            archive_path: created.path,
            manifest: created.manifest,
        }),
    ))
}

async fn preview_restore(
    State(state): State<AppState>,
    Json(req): Json<RestoreBackupRequest>,
) -> Result<Json<RestorePreview>, Spec002ApiError> {
    require_absolute_path(&req.archive_path, "archive_path")?;
    let (paths, _, _) = resolve_workspace(
        &state,
        req.project_id.as_ref(),
        req.workspace_root.as_deref(),
    )
    .await?;
    Ok(Json(
        preview_workspace_restore(&paths, &req.archive_path).await?,
    ))
}

async fn ensure_no_active_runs(state: &AppState) -> Result<(), Spec002ApiError> {
    if state.run_manager.has_active_runs().await {
        return Err(Spec002ApiError::active_runs_conflict(
            "Cannot restore a backup while runs are actively executing; wait for them to finish or stop them first.",
        ));
    }
    Ok(())
}

async fn restore_backup(
    State(state): State<AppState>,
    Json(req): Json<RestoreBackupRequest>,
) -> Result<Json<RestoreBackupResponse>, Spec002ApiError> {
    ensure_no_active_runs(&state).await?;
    require_absolute_path(&req.archive_path, "archive_path")?;
    let (paths, _, _) = resolve_workspace(
        &state,
        req.project_id.as_ref(),
        req.workspace_root.as_deref(),
    )
    .await?;

    let restored = state
        .workspaces
        .with_exclusive_closed(
            &paths,
            ExclusiveClosedMode::EvictForMaintenance,
            |_| async {
                ensure_no_active_runs(&state).await?;
                Ok::<_, Spec002ApiError>(
                    restore_workspace_backup(&paths, &req.archive_path).await?,
                )
            },
        )
        .await
        .map_err(|err| {
            if err.0.status == StatusCode::CONFLICT.as_u16()
                && state.workspaces.has_active_runs(&paths.workspace_root)
            {
                Spec002ApiError::active_runs_conflict(
                    "Cannot restore a backup while runs are actively executing; wait for them to finish or stop them first.",
                )
            } else {
                err
            }
        })?
        .ok_or_else(|| Spec002ApiError::internal("workspace restore did not execute"))?;

    Ok(Json(RestoreBackupResponse {
        preview: restored.preview,
        fallback_backup_path: restored.fallback_backup_path,
    }))
}

async fn patch_storage_settings(
    State(state): State<AppState>,
    Json(req): Json<UpdateStorageSettingsRequest>,
) -> Result<Json<StorageSettingsResponse>, Spec002ApiError> {
    let daily_backup = match req.daily_backup_enabled {
        Some(enabled) => update_daily_backup_schedule(&state, |s| s.enabled = enabled).await?,
        None => read_daily_backup_schedule(&state.data_dir).await?,
    };
    Ok(Json(StorageSettingsResponse { daily_backup }))
}

/// Runs one opt-in daily backup check at `now_ms`: does nothing unless enabled and >=24h elapsed.
pub async fn run_daily_backup_tick(
    state: &AppState,
    now_ms: i64,
) -> Result<DailyBackupTickReport, Spec002ApiError> {
    if !is_daily_backup_due(&read_daily_backup_schedule(&state.data_dir).await?, now_ms) {
        return Ok(DailyBackupTickReport::default());
    }
    let mut report = DailyBackupTickReport {
        ran: true,
        ..DailyBackupTickReport::default()
    };
    for entry in state.db.list_workspaces().await? {
        let Ok(paths) = validate_workspace_dir(&entry.root_path, Some(&state.data_dir)).await
        else {
            report.skipped += 1;
            continue;
        };
        if !tokio::fs::symlink_metadata(&paths.root)
            .await
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            report.skipped += 1;
            continue;
        }
        let opts = CreateBackupOptions {
            project_id: Some(entry.id),
            workspace_name: Some(entry.name),
            destination: None,
        };
        match create_workspace_backup(&paths, opts).await {
            Ok(created) => report.backed_up.push(created.path),
            Err(DaemonError::Unprocessable(m)) if m.contains("empty backup archive") => {
                report.skipped += 1;
            }
            Err(err) => {
                tracing::warn!(workspace = %paths.workspace_root.display(), error = %err, "daily workspace backup failed");
                report.failed += 1;
            }
        }
    }
    if report.failed == 0 || !report.backed_up.is_empty() {
        let _ =
            update_daily_backup_schedule(state, |s| s.last_backup_at_utc_ms = Some(now_ms)).await?;
    }
    Ok(report)
}

/// Spawns the background opt-in daily backup scheduler; cancels cleanly on `stop`.
#[must_use]
pub fn spawn_daily_backup_scheduler(state: AppState, stop: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval_at(
            Instant::now() + DAILY_BACKUP_CHECK_INTERVAL,
            DAILY_BACKUP_CHECK_INTERVAL,
        );
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                _ = tick.tick() => {
                    if let Err(err) = run_daily_backup_tick(&state, now_utc_ms()).await {
                        tracing::warn!(detail = %err.0.detail, "daily backup scheduler tick failed");
                    }
                }
            }
        }
    })
}
