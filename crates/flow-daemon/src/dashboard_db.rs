#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Workspace-scoped SQLite persistence for Round Dashboard pins, points, and the 20-round
//! unpinned KPI retention window (`<workspace>/.prometheon/store.db`, HC8). A point's value is
//! stored with key-shaped values masked (MASKING).

use std::collections::{BTreeMap, HashSet};

use flow_contracts::{
    DashboardPointRecord, DashboardValueKind, FlowDefaultPinDef, FlowId, PinDashboardMetricRequest,
    ProjectDashboardFilter, ProjectId, ProjectTileDef, ProjectTileId, ReportKpiToolArgs,
    SessionDashboardPin, SessionDashboardResponse, SessionId, SessionMeasureRecord, SessionStatus,
    triggers::TriggerId,
};
use flow_engine::dashboard_pins::{
    ROUND_SECONDS_PIN, ROUND_TOKENS_PIN, available_unpinned_kpis, min_retained_unpinned_round,
    pin_metric_with_backfill, prune_unpinned_points,
};
use serde_json::Value;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteExecutor, Transaction, sqlite::SqliteRow};

use crate::{db::WorkspaceDb, error::DaemonError};

/// Mutation requested by `PUT /api/sessions/{id}/pins`.
#[derive(Clone, Debug)]
pub enum SessionPinsUpdate {
    Replace(Vec<PinDashboardMetricRequest>),
    Delta {
        pin: Vec<PinDashboardMetricRequest>,
        unpin: Vec<String>,
    },
}

const UPSERT_PINNED_SQL: &str = "INSERT INTO dashboard_points
    (session_id, round, pin_name, value_json, value_kind, unit, flow_version_id, recorded_at_utc_ms)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
    ON CONFLICT(session_id, round, pin_name) DO UPDATE SET
        value_json = excluded.value_json, value_kind = excluded.value_kind,
        unit = excluded.unit, flow_version_id = excluded.flow_version_id,
        recorded_at_utc_ms = excluded.recorded_at_utc_ms";

const UPSERT_UNPINNED_SQL: &str = "INSERT INTO unpinned_kpis
    (session_id, round, kpi_name, value_json, value_kind, unit, flow_version_id, recorded_at_utc_ms)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
    ON CONFLICT(session_id, round, kpi_name) DO UPDATE SET
        value_json = excluded.value_json, value_kind = excluded.value_kind,
        unit = excluded.unit, flow_version_id = excluded.flow_version_id,
        recorded_at_utc_ms = excluded.recorded_at_utc_ms";

const SELECT_PINNED_SQL: &str = "SELECT session_id, round, pin_name AS name, value_json,
    value_kind, unit, flow_version_id, recorded_at_utc_ms
    FROM dashboard_points WHERE session_id = ?1 ORDER BY round ASC, pin_name ASC";

const SELECT_UNPINNED_SQL: &str = "SELECT session_id, round, kpi_name AS name, value_json,
    value_kind, unit, flow_version_id, recorded_at_utc_ms
    FROM unpinned_kpis WHERE session_id = ?1 ORDER BY round ASC, kpi_name ASC";

#[must_use]
pub const fn dashboard_value_kind_to_str(kind: DashboardValueKind) -> &'static str {
    match kind {
        DashboardValueKind::Number => "number",
        DashboardValueKind::List => "list",
        DashboardValueKind::Text => "text",
        DashboardValueKind::Boolean => "boolean",
        DashboardValueKind::Json => "json",
    }
}

pub fn dashboard_value_kind_from_str(raw: &str) -> Result<DashboardValueKind, DaemonError> {
    match raw {
        "number" => Ok(DashboardValueKind::Number),
        "list" => Ok(DashboardValueKind::List),
        "text" => Ok(DashboardValueKind::Text),
        "boolean" => Ok(DashboardValueKind::Boolean),
        "json" => Ok(DashboardValueKind::Json),
        other => Err(DaemonError::Database(format!(
            "invalid value_kind: '{other}'"
        ))),
    }
}

/// Guards 1-indexed round persistence and API boundaries against `round == 0`.
pub fn ensure_valid_round(round: u32) -> Result<(), DaemonError> {
    if round == 0 {
        return Err(DaemonError::Unprocessable(
            "round must be at least 1".to_owned(),
        ));
    }
    Ok(())
}

fn trim_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn row_to_point(row: &SqliteRow) -> Result<DashboardPointRecord, DaemonError> {
    let raw_round: i64 = row.try_get("round")?;
    let round = u32::try_from(raw_round)
        .map_err(|_| DaemonError::Database(format!("invalid round: {raw_round}")))?;
    ensure_valid_round(round)?;
    let kind_raw: String = row.try_get("value_kind")?;
    Ok(DashboardPointRecord {
        session_id: SessionId::new(row.try_get::<String, _>("session_id")?),
        round,
        pin_name: row.try_get("name")?,
        value_json: row.try_get("value_json")?,
        value_kind: dashboard_value_kind_from_str(&kind_raw)?,
        unit: row.try_get("unit")?,
        flow_version_id: row.try_get("flow_version_id")?,
        recorded_at_utc_ms: row.try_get("recorded_at_utc_ms")?,
    })
}

/// Inserts initial `session_pins` from a flow's `default_pins` inside an existing transaction.
pub(crate) async fn init_default_pins_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &SessionId,
    default_pins: &[FlowDefaultPinDef],
    pinned_at_utc_ms: i64,
) -> Result<(), DaemonError> {
    for pin in default_pins {
        let name = pin.name.trim();
        if name.is_empty() {
            continue;
        }
        sqlx::query(
            "INSERT INTO session_pins (session_id, pin_name, label, unit, is_default, pinned_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, 1, ?5) ON CONFLICT(session_id, pin_name) DO NOTHING",
        )
        .bind(session_id.as_str())
        .bind(name)
        .bind(trim_opt(pin.label.as_deref()))
        .bind(trim_opt(pin.unit.as_deref()))
        .bind(pinned_at_utc_ms)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn load_pins<'e, E: SqliteExecutor<'e>>(
    exec: E,
    sid: &SessionId,
) -> Result<Vec<SessionDashboardPin>, DaemonError> {
    let rows = sqlx::query(
        "SELECT pin_name, label, unit, is_default, pinned_at_utc_ms FROM session_pins
         WHERE session_id = ?1 ORDER BY pinned_at_utc_ms ASC, pin_name ASC",
    )
    .bind(sid.as_str())
    .fetch_all(exec)
    .await?;
    rows.iter()
        .map(|r| {
            let is_default: i64 = r.try_get("is_default")?;
            Ok(SessionDashboardPin {
                pin_name: r.try_get("pin_name")?,
                label: r.try_get("label")?,
                unit: r.try_get("unit")?,
                is_default: is_default != 0,
                pinned_at_utc_ms: r.try_get("pinned_at_utc_ms")?,
            })
        })
        .collect()
}

async fn load_points<'e, E: SqliteExecutor<'e>>(
    exec: E,
    sid: &SessionId,
    pinned: bool,
) -> Result<Vec<DashboardPointRecord>, DaemonError> {
    let sql = if pinned {
        SELECT_PINNED_SQL
    } else {
        SELECT_UNPINNED_SQL
    };
    let rows = sqlx::query(sql).bind(sid.as_str()).fetch_all(exec).await?;
    rows.iter().map(row_to_point).collect()
}

async fn upsert_point_tx(
    tx: &mut Transaction<'_, Sqlite>,
    point: &DashboardPointRecord,
    pinned: bool,
) -> Result<(), DaemonError> {
    ensure_valid_round(point.round)?;
    let sql = if pinned {
        UPSERT_PINNED_SQL
    } else {
        UPSERT_UNPINNED_SQL
    };
    sqlx::query(sql)
        .bind(point.session_id.as_str())
        .bind(i64::from(point.round))
        .bind(point.pin_name.trim())
        .bind(flow_engine::mask_json_text(&point.value_json).as_ref())
        .bind(dashboard_value_kind_to_str(point.value_kind))
        .bind(trim_opt(point.unit.as_deref()))
        .bind(trim_opt(point.flow_version_id.as_deref()))
        .bind(point.recorded_at_utc_ms)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn prune_unpinned_before_tx(
    tx: &mut Transaction<'_, Sqlite>,
    sid: &SessionId,
    min_round: u32,
) -> Result<(), DaemonError> {
    if min_round > 1 {
        sqlx::query("DELETE FROM unpinned_kpis WHERE session_id = ?1 AND round < ?2")
            .bind(sid.as_str())
            .bind(i64::from(min_round))
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

impl WorkspaceDb {
    /// Initializes `session_pins` from `FlowConfigFile.default_pins` idempotently.
    pub async fn init_session_pins(
        &self,
        sid: &SessionId,
        default_pins: &[FlowDefaultPinDef],
        pinned_at_utc_ms: i64,
    ) -> Result<(), DaemonError> {
        if default_pins.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        init_default_pins_in_tx(&mut tx, sid, default_pins, pinned_at_utc_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Reads the Round Dashboard state for `sid` (strictly read-only).
    pub async fn get_session_dashboard(
        &self,
        sid: &SessionId,
    ) -> Result<SessionDashboardResponse, DaemonError> {
        let pins = load_pins(self.pool(), sid).await?;
        let points = load_points(self.pool(), sid, true).await?;
        let unpinned = load_points(self.pool(), sid, false).await?;
        let available_unpinned_kpis = available_unpinned_kpis(&unpinned, &pins);
        Ok(SessionDashboardResponse {
            session_id: sid.clone(),
            pins,
            points,
            available_unpinned_kpis,
        })
    }

    /// Persists one KPI from `report_kpi` into `dashboard_points` (if pinned) or `unpinned_kpis`.
    pub async fn record_reported_kpi(
        &self,
        point: &DashboardPointRecord,
    ) -> Result<(), DaemonError> {
        ensure_valid_round(point.round)?;
        let name = point.pin_name.trim();
        if name.is_empty() {
            return Err(DaemonError::Unprocessable(
                "pin_name must not be empty".to_owned(),
            ));
        }
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let is_pinned: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM session_pins WHERE session_id = ?1 AND pin_name = ?2",
        )
        .bind(point.session_id.as_str())
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?;
        upsert_point_tx(&mut tx, point, is_pinned.is_some()).await?;
        if is_pinned.is_none() {
            let max_r: Option<i64> = sqlx::query_scalar(
                "SELECT MAX(r) FROM (
                    SELECT MAX(round) AS r FROM dashboard_points WHERE session_id = ?1
                    UNION ALL SELECT MAX(round) AS r FROM unpinned_kpis WHERE session_id = ?1)",
            )
            .bind(point.session_id.as_str())
            .fetch_one(&mut *tx)
            .await?;
            let latest = max_r
                .and_then(|r| u32::try_from(r).ok())
                .unwrap_or(point.round)
                .max(point.round);
            prune_unpinned_before_tx(
                &mut tx,
                &point.session_id,
                min_retained_unpinned_round(latest),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Lists KPIs recorded during `round` so `SessionDriver` can feed `extract_round_dashboard_points`.
    pub async fn list_round_reported_kpis(
        &self,
        sid: &SessionId,
        round: u32,
    ) -> Result<Vec<ReportKpiToolArgs>, DaemonError> {
        ensure_valid_round(round)?;
        let rows = sqlx::query(
            "SELECT kpi_name AS name, value_json, unit, recorded_at_utc_ms
             FROM unpinned_kpis WHERE session_id = ?1 AND round = ?2
             UNION ALL
             SELECT pin_name AS name, value_json, unit, recorded_at_utc_ms
             FROM dashboard_points WHERE session_id = ?1 AND round = ?2
             ORDER BY recorded_at_utc_ms ASC, name ASC",
        )
        .bind(sid.as_str())
        .bind(i64::from(round))
        .fetch_all(self.pool())
        .await?;

        let round_run_ids = crate::dashboard_recorder::list_round_run_ids(self, sid, round).await?;
        let mut tool_reported: Vec<ReportKpiToolArgs> = Vec::new();
        if !round_run_ids.is_empty() {
            let mut qb = QueryBuilder::<Sqlite>::new(
                "SELECT tc.args_json
                 FROM tool_calls tc
                 INNER JOIN invocations i ON i.id = tc.invocation_id
                 WHERE tc.tool = 'report_kpi' AND tc.is_error = 0
                   AND i.session_id = ",
            );
            qb.push_bind(sid.as_str());
            qb.push(" AND i.run_id IN (");
            let mut sep = qb.separated(", ");
            for run_id in &round_run_ids {
                sep.push_bind(run_id.as_str());
            }
            qb.push(") ORDER BY tc.started_at_utc_ms ASC, tc.seq ASC");
            let tc_rows = qb.build().fetch_all(self.pool()).await?;
            for row in tc_rows {
                let raw: String = row.try_get("args_json")?;
                if let Ok(args) = serde_json::from_str::<ReportKpiToolArgs>(&raw) {
                    let name = args.name.trim();
                    if !name.is_empty() && !args.value.is_null() {
                        tool_reported.push(ReportKpiToolArgs {
                            name: name.to_owned(),
                            value: args.value,
                            unit: trim_opt(args.unit.as_deref()),
                        });
                    }
                }
            }
        }

        let mut parsed: Vec<(String, String, Option<String>)> = Vec::with_capacity(rows.len());
        let mut synthesis_ran = false;
        for row in rows {
            let name: String = row.try_get("name")?;
            if name.trim() == ROUND_TOKENS_PIN {
                synthesis_ran = true;
            }
            let raw: String = row.try_get("value_json")?;
            let unit: Option<String> = row.try_get("unit")?;
            parsed.push((name, raw, unit));
        }

        if synthesis_ran {
            return Ok(tool_reported);
        }

        let tool_reported_names: HashSet<&str> =
            tool_reported.iter().map(|k| k.name.as_str()).collect();
        let mut out = Vec::with_capacity(parsed.len());
        for (name, raw, unit) in parsed {
            let trimmed = name.trim();
            let is_builtin = trimmed == ROUND_TOKENS_PIN || trimmed == ROUND_SECONDS_PIN;
            if (!is_builtin || tool_reported_names.contains(trimmed))
                && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                out.push(ReportKpiToolArgs { name, value, unit });
            }
        }
        Ok(out)
    }

    /// Persists extracted points for a completed `round` and prunes unpinned KPIs past 20 rounds.
    pub async fn record_round_dashboard_points(
        &self,
        sid: &SessionId,
        round: u32,
        extracted: &[DashboardPointRecord],
    ) -> Result<(), DaemonError> {
        ensure_valid_round(round)?;
        for point in extracted {
            ensure_valid_round(point.round)?;
        }
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let active_pins = load_pins(&mut *tx, sid).await?;
        let pinned_names: HashSet<&str> = active_pins.iter().map(|p| p.pin_name.trim()).collect();
        let existing_unpinned = load_points(&mut *tx, sid, false).await?;
        let max_pinned: Option<i64> =
            sqlx::query_scalar("SELECT MAX(round) FROM dashboard_points WHERE session_id = ?1")
                .bind(sid.as_str())
                .fetch_one(&mut *tx)
                .await?;
        let latest = max_pinned
            .and_then(|r| u32::try_from(r).ok())
            .unwrap_or(round)
            .max(round);
        let mut merged: BTreeMap<(u32, String), DashboardPointRecord> = existing_unpinned
            .into_iter()
            .map(|p| ((p.round, p.pin_name.trim().to_owned()), p))
            .collect();
        for point in extracted {
            let name = point.pin_name.trim();
            if name.is_empty() {
                continue;
            }
            if pinned_names.contains(name) {
                upsert_point_tx(&mut tx, point, true).await?;
            } else {
                merged.insert((point.round, name.to_owned()), point.clone());
            }
        }
        let all_unpinned: Vec<_> = merged.into_values().collect();
        let retention = prune_unpinned_points(&all_unpinned, &active_pins, latest);
        for point in &retention.retained {
            if !pinned_names.contains(point.pin_name.trim()) {
                upsert_point_tx(&mut tx, point, false).await?;
            }
        }
        prune_unpinned_before_tx(&mut tx, sid, retention.min_unpinned_round).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Applies dynamic pin/unpin changes with 20-round backfill from `unpinned_kpis`.
    pub async fn update_session_pins(
        &self,
        sid: &SessionId,
        update: SessionPinsUpdate,
        now_utc_ms: i64,
    ) -> Result<SessionDashboardResponse, DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let existing_pins = load_pins(&mut *tx, sid).await?;
        let pinned_pts = load_points(&mut *tx, sid, true).await?;
        let unpinned_pts = load_points(&mut *tx, sid, false).await?;
        let latest = pinned_pts
            .iter()
            .chain(&unpinned_pts)
            .map(|p| p.round)
            .max()
            .unwrap_or(0);
        let retained_all: Vec<_> = pinned_pts.iter().chain(&unpinned_pts).cloned().collect();
        let (to_pin, to_unpin): (Vec<PinDashboardMetricRequest>, Vec<String>) = match update {
            SessionPinsUpdate::Replace(reqs) => {
                let wanted: HashSet<String> =
                    reqs.iter().map(|r| r.pin_name.trim().to_owned()).collect();
                let remove = existing_pins
                    .iter()
                    .filter(|p| !wanted.contains(p.pin_name.trim()))
                    .map(|p| p.pin_name.clone())
                    .collect();
                (reqs, remove)
            }
            SessionPinsUpdate::Delta { pin, unpin } => {
                let kept: HashSet<String> =
                    pin.iter().map(|r| r.pin_name.trim().to_owned()).collect();
                let remove = unpin
                    .into_iter()
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty() && !kept.contains(n))
                    .collect();
                (pin, remove)
            }
        };

        let min_unpinned = min_retained_unpinned_round(latest);
        for name in &to_unpin {
            let trimmed = name.trim();
            sqlx::query("DELETE FROM session_pins WHERE session_id = ?1 AND pin_name = ?2")
                .bind(sid.as_str())
                .bind(trimmed)
                .execute(&mut *tx)
                .await?;
            for pt in pinned_pts
                .iter()
                .filter(|p| p.pin_name.trim() == trimmed && p.round >= min_unpinned)
            {
                upsert_point_tx(&mut tx, pt, false).await?;
            }
            sqlx::query("DELETE FROM dashboard_points WHERE session_id = ?1 AND pin_name = ?2")
                .bind(sid.as_str())
                .bind(trimmed)
                .execute(&mut *tx)
                .await?;
        }
        for req in &to_pin {
            let res = pin_metric_with_backfill(req, &existing_pins, &retained_all, now_utc_ms)
                .map_err(|err| DaemonError::Unprocessable(err.to_string()))?;
            sqlx::query(
                "INSERT INTO session_pins (session_id, pin_name, label, unit, is_default, pinned_at_utc_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(session_id, pin_name) DO UPDATE SET
                    label = excluded.label, unit = excluded.unit,
                    is_default = excluded.is_default, pinned_at_utc_ms = excluded.pinned_at_utc_ms",
            )
            .bind(sid.as_str())
            .bind(res.pin.pin_name.trim())
            .bind(trim_opt(res.pin.label.as_deref()))
            .bind(trim_opt(res.pin.unit.as_deref()))
            .bind(i64::from(res.pin.is_default))
            .bind(res.pin.pinned_at_utc_ms)
            .execute(&mut *tx)
            .await?;
            for pt in &res.backfilled_points {
                upsert_point_tx(&mut tx, pt, true).await?;
            }
            sqlx::query("DELETE FROM unpinned_kpis WHERE session_id = ?1 AND kpi_name = ?2")
                .bind(sid.as_str())
                .bind(&res.pin.pin_name)
                .execute(&mut *tx)
                .await?;
        }
        if latest > 0 {
            prune_unpinned_before_tx(&mut tx, sid, min_unpinned).await?;
        }
        let pins = load_pins(&mut *tx, sid).await?;
        let points = load_points(&mut *tx, sid, true).await?;
        let unpinned = load_points(&mut *tx, sid, false).await?;
        let available_unpinned_kpis = available_unpinned_kpis(&unpinned, &pins);
        tx.commit().await?;
        Ok(SessionDashboardResponse {
            session_id: sid.clone(),
            pins,
            points,
            available_unpinned_kpis,
        })
    }
}

// ─── PROJECT DASHBOARD (EPC-012 FTR-PROJECTDASH) ────────────────────────────

fn wire<T: serde::Serialize>(value: &T) -> Result<String, DaemonError> {
    let value = serde_json::to_value(value)?;
    Ok(value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned))
}

fn tile_from_row(row: &SqliteRow) -> Result<ProjectTileDef, DaemonError> {
    let source: String = row.try_get("source_json")?;
    let mode: String = row.try_get("mode")?;
    let position: i64 = row.try_get("position")?;
    Ok(ProjectTileDef {
        id: ProjectTileId::new(row.try_get::<String, _>("id")?),
        project_id: ProjectId::new(row.try_get::<String, _>("project_id")?),
        title: row.try_get("title")?,
        source: serde_json::from_str(&source)?,
        mode: serde_json::from_value(Value::String(mode))?,
        position: u32::try_from(position).unwrap_or(u32::MAX),
    })
}

fn measure_from_row(row: &SqliteRow) -> Result<SessionMeasureRecord, DaemonError> {
    let kind: String = row.try_get("value_kind")?;
    Ok(SessionMeasureRecord {
        session_id: SessionId::new(row.try_get::<String, _>("session_id")?),
        name: row.try_get("name")?,
        from_pin: row.try_get::<i64, _>("from_pin")? != 0,
        value_kind: dashboard_value_kind_from_str(&kind)?,
        unit: row.try_get("unit")?,
        flow_id: row
            .try_get::<Option<String>, _>("flow_id")?
            .map(FlowId::new),
        flow_version_id: row.try_get("flow_version_id")?,
        trigger_id: row
            .try_get::<Option<String>, _>("trigger_id")?
            .map(TriggerId),
        value: row.try_get("value")?,
        ended_at_utc_ms: row.try_get("ended_at_utc_ms")?,
        top_session_id: row
            .try_get::<Option<String>, _>("top_session_id")?
            .map(SessionId::new),
    })
}

impl WorkspaceDb {
    /// The tiles of a project's Dashboard, in their order.
    pub async fn list_project_tiles(
        &self,
        project: &ProjectId,
    ) -> Result<Vec<ProjectTileDef>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, project_id, title, source_json, mode, position FROM project_tiles
             WHERE project_id = ?1 ORDER BY position ASC, id ASC",
        )
        .bind(project.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(tile_from_row).collect()
    }

    /// Saves a tile, new or changed.
    pub async fn save_project_tile(&self, tile: &ProjectTileDef) -> Result<(), DaemonError> {
        sqlx::query(
            "INSERT INTO project_tiles (id, project_id, title, source_json, mode, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, source_json = excluded.source_json,
                mode = excluded.mode, position = excluded.position",
        )
        .bind(tile.id.as_str())
        .bind(tile.project_id.as_str())
        .bind(&tile.title)
        .bind(serde_json::to_string(&tile.source)?)
        .bind(wire(&tile.mode)?)
        .bind(i64::from(tile.position))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Removes a tile; `false` when the project has no such tile.
    pub async fn delete_project_tile(
        &self,
        project: &ProjectId,
        id: &ProjectTileId,
    ) -> Result<bool, DaemonError> {
        let done = sqlx::query("DELETE FROM project_tiles WHERE id = ?1 AND project_id = ?2")
            .bind(id.as_str())
            .bind(project.as_str())
            .execute(self.pool())
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Replaces the numbers kept for a session (it finished again, or for the first time).
    pub async fn replace_session_measures(
        &self,
        sid: &SessionId,
        records: &[SessionMeasureRecord],
    ) -> Result<(), DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM session_measures WHERE session_id = ?1")
            .bind(sid.as_str())
            .execute(&mut *tx)
            .await?;
        for r in records {
            sqlx::query(
                "INSERT INTO session_measures (session_id, name, from_pin, value_kind, unit, flow_id,
                    flow_version_id, trigger_id, value, ended_at_utc_ms, top_session_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )
            .bind(sid.as_str())
            .bind(&r.name)
            .bind(r.from_pin)
            .bind(dashboard_value_kind_to_str(r.value_kind))
            .bind(r.unit.as_deref())
            .bind(r.flow_id.as_ref().map(FlowId::as_str))
            .bind(r.flow_version_id.as_deref())
            .bind(r.trigger_id.as_ref().map(|t| t.0.as_str()))
            .bind(r.value)
            .bind(r.ended_at_utc_ms)
            .bind(r.top_session_id.as_ref().map(SessionId::as_str))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The numbers of the sessions that ended in `[from, to]`, for the flow and trigger given.
    pub async fn list_session_measures(
        &self,
        filter: &ProjectDashboardFilter,
        from_utc_ms: i64,
        to_utc_ms: i64,
    ) -> Result<Vec<SessionMeasureRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT session_id, name, from_pin, value_kind, unit, flow_id, flow_version_id,
                trigger_id, value, ended_at_utc_ms, top_session_id
             FROM session_measures
             WHERE ended_at_utc_ms BETWEEN ?1 AND ?2 AND (?3 IS NULL OR flow_id = ?3)
                AND (?4 IS NULL OR trigger_id = ?4)
             ORDER BY ended_at_utc_ms ASC, session_id ASC, from_pin ASC, name ASC",
        )
        .bind(from_utc_ms)
        .bind(to_utc_ms)
        .bind(filter.flow_id.as_ref().map(FlowId::as_str))
        .bind(filter.trigger_id.as_ref().map(|t| t.0.as_str()))
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(measure_from_row).collect()
    }
}

/// Keeps the numbers of a session that just finished with `status`: the built-in measures from
/// its runs and cards, and each pin's last value (so a pin removed later still counts). Lines
/// changed are left out until the per-card change sets exist (a saved `code_diff` is only the
/// patch of a run that was reset, not the session's work). A session inside a tree keeps its
/// numbers under its own id, filed under its top session's flow, version and trigger, so they
/// add into that tree's totals.
pub async fn record_session_measures(
    db: &WorkspaceDb,
    sid: &SessionId,
    status: SessionStatus,
    ended_at_utc_ms: i64,
) -> Result<(), DaemonError> {
    let Some(mut session) = db.get_session(sid, None).await? else {
        return Ok(());
    };
    session.status = status;
    let top = if let Some(link) = &session.child_of {
        db.get_session(&link.top_session_id, None).await?
    } else {
        None
    };
    let filed = top.as_ref().unwrap_or(&session);
    let invocations = crate::invocations_routes::read_invocations(
        db,
        crate::invocations_routes::InvocationScope::Session,
        sid.as_str(),
    )
    .await?;
    let points = load_points(db.pool(), sid, true).await?;
    let trigger: Option<String> = sqlx::query_scalar(
        "SELECT trigger_id FROM trigger_runs WHERE session_id = ?1 ORDER BY fired_at_utc_ms LIMIT 1",
    )
    .bind(filed.id.as_str())
    .fetch_optional(db.pool())
    .await?;
    let trigger = trigger.map(TriggerId);
    let version = (filed.launch_snapshot.as_ref())
        .and_then(|snap| snap.flow.definition_version)
        .map(|v| format!("v{v}"));
    let mut records = flow_engine::session_measures(&flow_engine::MeasureSources {
        session: &session,
        invocations: &invocations,
        diff: None,
        pin_points: &points,
        flow_version_id: version.as_deref(),
        trigger_id: trigger.as_ref(),
        ended_at_utc_ms,
    });
    for r in &mut records {
        r.flow_id.clone_from(&filed.flow_id);
    }
    db.replace_session_measures(sid, &records).await
}
