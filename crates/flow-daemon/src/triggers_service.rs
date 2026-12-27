//! The trigger shell: once a second it starts the sessions of the schedules that came due and
//! of the files that stayed unchanged for [`FILE_WATCH_STABLE_SECONDS`], logs the starts a sleep
//! or a stopped daemon missed, starts a queued firing once the earlier session ended, and keeps
//! the computer awake while a session runs when the app settings ask for it. The rules are
//! pure (`flow_engine::triggers`); triggers and their runs are workspace records.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, UNIX_EPOCH},
};

use async_trait::async_trait;
use axum::Json;
use flow_contracts::{
    AppSettings, ContractError, ContractResult, CreateSessionRequest, EmergencyStopCounts,
    FILE_WATCH_STABLE_SECONDS, KeepAwakeGuard, ProjectId, SessionId, SessionPreflightReport,
    SessionStatus, TriggerAttribution, TriggerConfig, TriggerId, TriggerKind, TriggerRunOutcome,
    TriggerRunRecord, TriggerSchedule, now_utc_ms, session_runtime::PauseReason,
    traits::EmergencyStopHook,
};
use flow_engine::{
    TriggerFireDecision, TriggerFireFacts, TriggerRenderContext, ZoneOffsets,
    attention::BlockedTriggerFact, compute_next_fire_times, detect_missed_runs,
    evaluate_trigger_fire, render_trigger_input, render_trigger_launch, schedule_idempotency_key,
    session_engine::lifecycle::is_ended, triggers::MAX_MISSED_SLOTS,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    db::{DaemonDb, WorkspaceDb},
    error::DaemonError,
    projects_db::WorkspaceListEntry,
    recovery,
    routes::AppState,
    sessions_routes::{create_session_as, preflight_session, stop_session_now_as},
    settings::settings_file_path,
    workspace_stores::WorkspaceStore,
};

/// A watched file: its size, its modified time and since when both are unchanged.
type FileSeen = (u64, i64, i64);
/// A run row: key, outcome, session, detail, time.
type RunRow = (String, String, Option<String>, Option<String>, i64);

const TICK: Duration = Duration::from_secs(1);
const MINUTE_MS: i64 = 60_000;
pub(crate) const DAY_MS: i64 = 86_400_000;
/// A schedule slot older than this when the daemon looks is logged as missed, not started.
const MISSED_GRACE_MS: i64 = 120_000;
const STABLE_MS: i64 = FILE_WATCH_STABLE_SECONDS as i64 * 1000;
/// How long a file its ceiling or its checks held back waits before it is tried again.
const HELD_RETRY_MS: i64 = 60_000;
/// Ticks between two looks at whether the computer should be kept awake.
const AWAKE_EVERY_TICKS: u32 = 15;
/// The ticks between two purges of Recently Deleted: a day.
const PURGE_EVERY_TICKS: u32 = 86_400;
/// A workspace whose read found no enabled trigger is not read again for this long. A trigger
/// changed in this daemon clears the marks at once; one another instance writes is seen
/// within this bound.
const QUIET_MS: i64 = 60_000;

/// Where the triggers read the time and the local offset from UTC: the computer's clock in the
/// daemon, one a test sets in tests.
#[async_trait]
pub trait TriggerClock: Send + Sync {
    fn now_utc_ms(&self) -> i64;
    /// The local time's offset from UTC at `at_utc_ms`, in minutes (summer time included).
    async fn utc_offset_minutes(&self, at_utc_ms: i64) -> i32;
}

/// The computer's clock and time zone, the offset as SQLite's `localtime` has it from the OS.
pub struct SystemClock {
    db: DaemonDb,
}

impl SystemClock {
    #[must_use]
    pub const fn new(db: DaemonDb) -> Self {
        Self { db }
    }
}

#[async_trait]
impl TriggerClock for SystemClock {
    fn now_utc_ms(&self) -> i64 {
        now_utc_ms()
    }

    async fn utc_offset_minutes(&self, at_utc_ms: i64) -> i32 {
        let sql = "SELECT CAST(strftime('%s', ?1, 'unixepoch', 'localtime') AS INTEGER) - ?1";
        let secs: Result<i64, _> = sqlx::query_scalar(sql)
            .bind(at_utc_ms.div_euclid(1000))
            .fetch_one(self.db.pool())
            .await;
        secs.ok()
            .and_then(|s| i32::try_from(s / 60).ok())
            .unwrap_or(0)
    }
}

/// A clock for tests: it starts at the time the test gives and runs on at the system's pace, in
/// the offsets the test gives.
#[cfg(any(test, feature = "test-support"))]
pub struct TestClock {
    shift_ms: i64,
    /// The offset before the first change, then each change (time, offset from then on).
    base_minutes: i32,
    changes: Vec<(i64, i32)>,
}

#[cfg(any(test, feature = "test-support"))]
impl TestClock {
    #[must_use]
    pub fn new(now_utc_ms: i64, zone: ZoneOffsets) -> Self {
        match zone {
            ZoneOffsets::Fixed(minutes) => Self::with_changes(now_utc_ms, minutes, Vec::new()),
            ZoneOffsets::Change {
                before_minutes,
                after_minutes,
                at_utc_ms,
            } => Self::with_changes(now_utc_ms, before_minutes, vec![(at_utc_ms, after_minutes)]),
        }
    }

    /// Offsets with any number of changes, oldest first.
    #[must_use]
    pub fn with_changes(now_utc_ms: i64, base_minutes: i32, changes: Vec<(i64, i32)>) -> Self {
        Self {
            shift_ms: now_utc_ms - flow_contracts::now_utc_ms(),
            base_minutes,
            changes,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[async_trait]
impl TriggerClock for TestClock {
    fn now_utc_ms(&self) -> i64 {
        now_utc_ms() + self.shift_ms
    }

    async fn utc_offset_minutes(&self, at_utc_ms: i64) -> i32 {
        (self.changes.iter())
            .take_while(|(at, _)| *at <= at_utc_ms)
            .last()
            .map_or(self.base_minutes, |(_, minutes)| *minutes)
    }
}

/// The clock's offsets as one tick (or one request) reads them: each instant is asked once and
/// shared by every trigger the tick looks at.
pub(crate) struct Offsets {
    clock: Arc<dyn TriggerClock>,
    at: HashMap<i64, i32>,
    days: HashMap<i64, ZoneOffsets>,
}

impl Offsets {
    pub(crate) fn new(clock: Arc<dyn TriggerClock>) -> Self {
        Self {
            clock,
            at: HashMap::new(),
            days: HashMap::new(),
        }
    }

    async fn offset(&mut self, t: i64) -> i32 {
        if let Some(&minutes) = self.at.get(&t) {
            return minutes;
        }
        let minutes = self.clock.utc_offset_minutes(t).await;
        self.at.insert(t, minutes);
        minutes
    }

    /// Day `d` (UTC days since 1970-01-01) with the day before and the day after it: one offset,
    /// or the change in it found to the minute (the clocks change on a whole minute). Zones
    /// change months apart, so three days hold one change at most.
    pub(crate) async fn day(&mut self, d: i64) -> ZoneOffsets {
        if let Some(&zone) = self.days.get(&d) {
            return zone;
        }
        let mut zone = ZoneOffsets::Fixed(self.offset((d - 1) * DAY_MS).await);
        for k in (d - 1)..(d + 2) {
            let before = self.offset(k * DAY_MS).await;
            if self.offset((k + 1) * DAY_MS).await != before {
                zone = self.change_within(k * DAY_MS, before).await;
                break;
            }
        }
        self.days.insert(d, zone);
        zone
    }

    /// The change of offset in the day from `from`, where the offset is `before` and the one at
    /// its end is not.
    async fn change_within(&mut self, from: i64, before: i32) -> ZoneOffsets {
        let (mut lo, mut hi) = (from / MINUTE_MS, (from + DAY_MS) / MINUTE_MS);
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if self.offset(mid * MINUTE_MS).await == before {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        ZoneOffsets::Change {
            before_minutes: before,
            after_minutes: self.offset(hi * MINUTE_MS).await,
            at_utc_ms: hi * MINUTE_MS,
        }
    }

    /// The offset in minutes at `t`.
    pub(crate) async fn at(&mut self, t: i64) -> i32 {
        self.day(t.div_euclid(DAY_MS)).await.minutes_at(t)
    }

    /// The zones of the days around `[from, to]`, probing in 7-day chunks so a long wake only
    /// drills into the chunk that contains an offset change.
    async fn days_between(&mut self, from: i64, to: i64) -> HashMap<i64, ZoneOffsets> {
        let mut zones = HashMap::new();
        if to < from {
            return zones;
        }
        let start = from.div_euclid(DAY_MS) - 1;
        let end = to.div_euclid(DAY_MS) + 1;
        let mut chunk_start = start;
        while chunk_start <= end {
            let chunk_end = (chunk_start + 6).min(end);
            let before = self.offset((chunk_start - 1) * DAY_MS).await;
            let after = self.offset((chunk_end + 1) * DAY_MS).await;
            if before == after {
                let fixed = ZoneOffsets::Fixed(before);
                for d in chunk_start..=chunk_end {
                    self.days.entry(d).or_insert(fixed);
                    zones.insert(d, fixed);
                }
            } else {
                for d in chunk_start..=chunk_end {
                    zones.insert(d, self.day(d).await);
                }
            }
            chunk_start = chunk_end + 1;
        }
        zones
    }
}

/// The engine's view of the zones read: an unread day inherits the nearest boundary offset of
/// `zones` rather than silently defaulting to UTC (`0`).
fn day_zones(zones: &HashMap<i64, ZoneOffsets>) -> impl Fn(i64) -> ZoneOffsets + '_ {
    let min_entry = zones.iter().min_by_key(|(d, _)| **d).map(|(&d, &z)| (d, z));
    let max_entry = zones.iter().max_by_key(|(d, _)| **d).map(|(&d, &z)| (d, z));
    move |d| {
        if let Some(&zone) = zones.get(&d) {
            return zone;
        }
        if let Some((min_d, min_zone)) = min_entry
            && d < min_d
        {
            return ZoneOffsets::Fixed(match min_zone {
                ZoneOffsets::Fixed(m) => m,
                ZoneOffsets::Change { before_minutes, .. } => before_minutes,
            });
        }
        if let Some((max_d, max_zone)) = max_entry
            && d > max_d
        {
            return ZoneOffsets::Fixed(match max_zone {
                ZoneOffsets::Fixed(m) => m,
                ZoneOffsets::Change { after_minutes, .. } => after_minutes,
            });
        }
        ZoneOffsets::Fixed(0)
    }
}

/// The schedule's slots in `(after, now - grace]` (`flow_engine::detect_missed_runs`), each
/// daily start placed with the offsets of its own day. Offset probes stop at the window
/// `detect_missed_runs` can report (`MAX_MISSED_SLOTS`).
pub(crate) async fn missed_slots(
    offsets: &mut Offsets,
    schedule: &TriggerSchedule,
    anchor: i64,
    (after, now): (i64, i64),
    grace_ms: i64,
) -> Result<Vec<i64>, flow_engine::TriggerRuleError> {
    let zones = match schedule {
        TriggerSchedule::Daily { weekdays, .. } => {
            let max_slots = i64::try_from(MAX_MISSED_SLOTS).unwrap_or(100);
            let max_days = if weekdays.is_empty() {
                max_slots.saturating_add(2)
            } else {
                max_slots.saturating_mul(7).saturating_add(2)
            };
            let upper = (now - grace_ms).min(after.saturating_add(max_days.saturating_mul(DAY_MS)));
            offsets.days_between(after, upper).await
        }
        TriggerSchedule::Interval { .. } => HashMap::new(),
    };
    detect_missed_runs(schedule, anchor, after, now, &day_zones(&zones), grace_ms)
}

/// The schedule's next starts after `now` (`flow_engine::compute_next_fire_times`).
pub(crate) async fn next_slots(
    offsets: &mut Offsets,
    schedule: &TriggerSchedule,
    anchor: i64,
    now: i64,
) -> Result<Vec<i64>, flow_engine::TriggerRuleError> {
    let zones = match schedule {
        // The next starts reach five weeks ahead at most (one weekday a week).
        TriggerSchedule::Daily { .. } => offsets.days_between(now, now + 36 * DAY_MS).await,
        TriggerSchedule::Interval { .. } => HashMap::new(),
    };
    compute_next_fire_times(schedule, anchor, now, &day_zones(&zones))
}

/// What the triggers keep between ticks; everything else is in the workspace stores.
pub struct TriggerService {
    clock: Arc<dyn TriggerClock>,
    /// Per trigger: the last time its schedule was looked at.
    last_tick: Mutex<HashMap<TriggerId, i64>>,
    /// Per watched file: its size, its modified time and since when both are unchanged
    /// (`i64::MAX` once it fired; moved on when it was held, so it is tried again later).
    files: Mutex<HashMap<(TriggerId, PathBuf), FileSeen>>,
    /// Old files already present when first seen (`modified` and `ctime` both at or before
    /// `updated_at_utc_ms`): a later `ctime`-only bump (xattr/chmod) never fires them while
    /// `(size, modified)` stays identical.
    preexisting_files: Mutex<HashMap<(TriggerId, PathBuf), (u64, i64)>>,
    /// One firing at a time, so a check and its record cannot interleave with another's.
    firing: tokio::sync::Mutex<()>,
    awake: Mutex<Option<Box<dyn KeepAwakeGuard>>>,
    /// The workspaces whose store a tick opened for writing and has not let go of yet.
    opened: Mutex<HashSet<PathBuf>>,
    /// Per project with no enabled trigger: until when the tick skips its read ([`QUIET_MS`]),
    /// and how many times the marks were cleared (a read from before a clear marks nothing).
    quiet: Mutex<(HashMap<ProjectId, i64>, u64)>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TriggerService {
    #[must_use]
    pub fn new(clock: Arc<dyn TriggerClock>) -> Self {
        Self {
            clock,
            last_tick: Mutex::default(),
            files: Mutex::default(),
            preexisting_files: Mutex::default(),
            firing: tokio::sync::Mutex::default(),
            awake: Mutex::default(),
            opened: Mutex::default(),
            quiet: Mutex::default(),
        }
    }

    /// The clock the triggers read.
    pub fn clock(&self) -> Arc<dyn TriggerClock> {
        Arc::clone(&self.clock)
    }

    pub fn now_utc_ms(&self) -> i64 {
        self.clock.now_utc_ms()
    }

    /// An edited trigger counts its schedule and its files afresh.
    pub fn forget(&self, id: &TriggerId) {
        locked(&self.last_tick).remove(id);
        locked(&self.files).retain(|(t, _), _| t != id);
        locked(&self.preexisting_files).retain(|(t, _), _| t != id);
        self.wake();
    }

    /// Every workspace is read again at the next tick (a trigger or a firing changed).
    pub(crate) fn wake(&self) {
        let mut quiet = locked(&self.quiet);
        quiet.0.clear();
        quiet.1 = quiet.1.wrapping_add(1);
    }

    /// Until when the tick skips the read of `project`'s workspace, if it does.
    #[cfg(any(test, feature = "test-support"))]
    pub fn quiet_until(&self, project: &ProjectId) -> Option<i64> {
        locked(&self.quiet).0.get(project).copied()
    }
}

// ─── STORE ──────────────────────────────────────────────────────────────────

const fn kind_name(kind: &TriggerKind) -> &'static str {
    match kind {
        TriggerKind::Schedule { .. } => "schedule",
        TriggerKind::FileWatch { .. } => "file_watch",
        TriggerKind::LocalCall => "local_call",
    }
}

pub async fn list_triggers(db: &WorkspaceDb) -> Result<Vec<TriggerConfig>, DaemonError> {
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT config_json FROM triggers ORDER BY created_at_utc_ms, id")
            .fetch_all(db.pool())
            .await?;
    rows.iter()
        .map(|raw| Ok(serde_json::from_str(raw)?))
        .collect()
}

pub async fn save_trigger(db: &WorkspaceDb, c: &TriggerConfig) -> Result<(), DaemonError> {
    sqlx::query(
        "INSERT INTO triggers VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT(id) DO UPDATE
         SET name = ?3, enabled = ?4, kind = ?5, daily_ceiling = ?6, config_json = ?7,
             updated_at_utc_ms = ?9",
    )
    .bind(c.id.as_str())
    .bind(c.project_id.as_str())
    .bind(&c.name)
    .bind(c.enabled)
    .bind(kind_name(&c.kind))
    .bind(i64::from(c.daily_ceiling.get()))
    .bind(serde_json::to_string(c)?)
    .bind(c.created_at_utc_ms)
    .bind(c.updated_at_utc_ms)
    .execute(db.pool())
    .await?;
    Ok(())
}

pub async fn delete_trigger(db: &WorkspaceDb, id: &TriggerId) -> Result<bool, DaemonError> {
    sqlx::query("DELETE FROM trigger_runs WHERE trigger_id = ?1")
        .bind(id.as_str())
        .execute(db.pool())
        .await?;
    let gone = sqlx::query("DELETE FROM triggers WHERE id = ?1")
        .bind(id.as_str())
        .execute(db.pool())
        .await?;
    Ok(gone.rows_affected() > 0)
}

/// The trigger's runs, newest first.
pub async fn list_runs(
    db: &WorkspaceDb,
    id: &TriggerId,
    limit: i64,
) -> Result<Vec<TriggerRunRecord>, DaemonError> {
    let rows: Vec<RunRow> = sqlx::query_as(
        "SELECT idempotency_key, outcome, session_id, detail, fired_at_utc_ms FROM trigger_runs
         WHERE trigger_id = ?1 ORDER BY fired_at_utc_ms DESC, rowid DESC LIMIT ?2",
    )
    .bind(id.as_str())
    .bind(limit)
    .fetch_all(db.pool())
    .await?;
    rows.into_iter()
        .map(|(key, outcome, sid, detail, at)| {
            Ok(TriggerRunRecord {
                trigger_id: id.clone(),
                idempotency_key: key,
                outcome: serde_json::from_value(Value::String(outcome))?,
                session_id: sid.map(SessionId::new),
                detail,
                fired_at_utc_ms: at,
            })
        })
        .collect()
}

fn run(c: &TriggerConfig, key: String, outcome: TriggerRunOutcome, at: i64) -> TriggerRunRecord {
    TriggerRunRecord {
        trigger_id: c.id.clone(),
        idempotency_key: key,
        outcome,
        session_id: None,
        detail: None,
        fired_at_utc_ms: at,
    }
}

/// Records a firing with the launch it waits to start, `false` when this trigger and key
/// already fired; `update` instead replaces what became of a recorded one. A recorded firing
/// pokes the "Needs you" watch: the scheduler is no request.
async fn write_run(
    state: &AppState,
    db: &WorkspaceDb,
    r: &TriggerRunRecord,
    launch: Option<&CreateSessionRequest>,
    update: bool,
) -> Result<bool, DaemonError> {
    let sql = if update {
        "INSERT INTO trigger_runs (trigger_id, idempotency_key, outcome, session_id, detail,
             fired_at_utc_ms, launch_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT DO UPDATE SET outcome = ?3, session_id = ?4, detail = ?5"
    } else {
        "INSERT INTO trigger_runs (trigger_id, idempotency_key, outcome, session_id, detail,
             fired_at_utc_ms, launch_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT DO NOTHING"
    };
    let done = sqlx::query(sql)
        .bind(r.trigger_id.as_str())
        .bind(&r.idempotency_key)
        .bind(serde_json::to_value(r.outcome)?.as_str())
        .bind(r.session_id.as_ref().map(SessionId::as_str))
        .bind(&r.detail)
        .bind(r.fired_at_utc_ms)
        .bind(launch.map(serde_json::to_string).transpose()?)
        .execute(db.pool())
        .await?;
    let written = done.rows_affected() == 1;
    if written {
        state.attention.poke();
    }
    Ok(written)
}

/// The local time's offset from UTC at `at`, as the triggers' clock has it.
pub(crate) async fn utc_offset_minutes(state: &AppState, at: i64) -> i32 {
    state.triggers.clock().utc_offset_minutes(at).await
}

async fn active_sessions(store: &WorkspaceStore, id: &TriggerId) -> Result<u32, DaemonError> {
    let sessions = store.db().list_sessions(None).await?;
    let ours = |s: &&flow_contracts::Session| {
        !is_ended(s.status) && (s.trigger_attribution.as_ref()).is_some_and(|a| &a.trigger_id == id)
    };
    Ok(u32::try_from(sessions.iter().filter(ours).count()).unwrap_or(u32::MAX))
}

// ─── FIRING ─────────────────────────────────────────────────────────────────

/// What the rules say of a firing now: the store's history, the trigger's sessions still
/// going and the launch checks of the session it would start. A `waiting` firing is the
/// queued one under `key`, checked again before it starts.
pub(crate) async fn decide(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    (key, waiting): (&str, bool),
    launch: &CreateSessionRequest,
    (now, utc_offset_minutes): (i64, i32),
) -> Result<TriggerFireDecision, DaemonError> {
    let fired: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM trigger_runs WHERE trigger_id = ?1 AND idempotency_key = ?2",
    )
    .bind(config.id.as_str())
    .bind(key)
    .fetch_optional(store.db().pool())
    .await?;
    if !config.enabled {
        return Ok(TriggerFireDecision::Disabled);
    } else if fired.is_some() && !waiting {
        return Ok(TriggerFireDecision::AlreadyFired);
    }
    let mut history = list_runs(store.db(), &config.id, 1000).await?;
    history.retain(|r| r.idempotency_key != key);
    let active_sessions = if waiting {
        0
    } else {
        active_sessions(store, &config.id).await?
    };
    let mut report = SessionPreflightReport {
        can_launch: true,
        skipped_step_ids: Vec::new(),
        checks: Vec::new(),
        auto_disabled_nodes: None,
    };
    let mut refused = None;
    if launch.flow_id.is_some() && launch.turns.is_empty() {
        match preflight_session(axum::extract::State(state.clone()), Json(launch.clone())).await {
            Ok(Json(checked)) => report = checked.report,
            Err(err) => (report.can_launch, refused) = (false, Some(err.0.detail)),
        }
    }
    let facts = TriggerFireFacts {
        idempotency_key: key,
        history: &history,
        active_sessions,
        tokens_used_today: 0,
        daily_token_ceiling: None,
        preflight: &report,
        now_utc_ms: now,
        utc_offset_minutes,
    };
    let mut decision = evaluate_trigger_fire(config, &facts);
    if let TriggerFireDecision::Record { outcome, detail } = &mut decision
        && *outcome == TriggerRunOutcome::BlockedPreflight
        && refused.is_some()
    {
        *detail = refused;
    }
    Ok(decision)
}

/// Starts the session of a recorded firing and records what became of it. A session started
/// while an emergency stop began is paused for it at once.
async fn start(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    key: String,
    launch: CreateSessionRequest,
    fired_at_utc_ms: i64,
) -> Result<TriggerRunRecord, DaemonError> {
    let attribution = TriggerAttribution {
        trigger_id: config.id.clone(),
        trigger_name: config.name.clone(),
        idempotency_key: key.clone(),
        fired_at_utc_ms,
    };
    let mut record = run(config, key, TriggerRunOutcome::Started, fired_at_utc_ms);
    match Box::pin(create_session_as(state.clone(), launch, Some(attribution))).await {
        Ok((_, Json(session))) => record.session_id = Some(session.id),
        Err(err) => {
            let detail = failure_detail(&err.0);
            (record.outcome, record.detail) = (TriggerRunOutcome::Failed, Some(detail));
        }
    }
    write_run(state, store.db(), &record, None, true).await?;
    if let Some(sid) = record.session_id.clone()
        && state.emergency_stop.triggers_suspended()
    {
        let reason = PauseReason::EmergencyStop;
        match Box::pin(stop_session_now_as(state, sid.clone(), reason.clone())).await {
            Ok(_) => {
                let now = state.triggers.now_utc_ms();
                recovery::record_notice(store.db(), &sid, &reason, now).await?;
            }
            Err(err) => tracing::warn!(session = %sid, error = %err.0.detail, "not paused"),
        }
    }
    Ok(record)
}

/// Fires a trigger once under `key`: records the outcome and starts or queues its session.
/// `None` when it is off, held back, or this key already fired (nothing is recorded).
pub async fn fire(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    key: String,
    ctx: &TriggerRenderContext<'_>,
    now: i64,
) -> Result<Option<TriggerRunRecord>, DaemonError> {
    let offset = utc_offset_minutes(state, now).await;
    Box::pin(fire_as(
        state,
        store,
        config,
        (key, None),
        ctx,
        (now, offset),
    ))
    .await
}

/// [`fire`], where a firing its daily ceiling or its launch checks hold back is recorded under
/// `held_key` when there is one: `key` stays free to fire later, and `held_key` records the
/// hold once.
async fn fire_as(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    (key, held_key): (String, Option<String>),
    ctx: &TriggerRenderContext<'_>,
    (now, offset): (i64, i32),
) -> Result<Option<TriggerRunRecord>, DaemonError> {
    let _one = state.triggers.firing.lock().await;
    if state.emergency_stop.triggers_suspended() {
        return Ok(None);
    }
    let launch = render_trigger_launch(&config.launch, ctx);
    let TriggerFireDecision::Record { outcome, detail } =
        decide(state, store, config, (&key, false), &launch, (now, offset)).await?
    else {
        return Ok(None);
    };
    let held = matches!(
        outcome,
        TriggerRunOutcome::BlockedCeiling | TriggerRunOutcome::BlockedPreflight
    );
    let key = match held_key {
        Some(held_key) if held => held_key,
        Some(_) | None => key,
    };
    let record = TriggerRunRecord {
        detail,
        ..run(config, key, outcome, now)
    };
    let queued = outcome == TriggerRunOutcome::Queued;
    if !write_run(state, store.db(), &record, queued.then_some(&launch), false).await? {
        return Ok(None);
    }
    if queued {
        state.triggers.wake();
    }
    if outcome == TriggerRunOutcome::Started {
        let started = start(state, store, config, record.idempotency_key, launch, now);
        return Box::pin(started).await.map(Some);
    }
    tracing::info!(trigger = %config.id, ?outcome, "trigger fired without starting a session");
    Ok(Some(record))
}

/// Starts the waiting firing once the trigger's earlier session has ended, after checking it
/// again; a launch a restart lost is recorded as failed.
async fn drain_queue(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    (now, offset): (i64, i32),
) -> Result<(), DaemonError> {
    let _one = state.triggers.firing.lock().await;
    let sql = "SELECT idempotency_key, fired_at_utc_ms, launch_json FROM trigger_runs
               WHERE trigger_id = ?1 AND outcome = 'queued' ORDER BY rowid LIMIT 1";
    let queued: Option<(String, i64, Option<String>)> = sqlx::query_as(sql)
        .bind(config.id.as_str())
        .fetch_optional(store.db().pool())
        .await?;
    let Some((key, fired_at, launch)) = queued else {
        return Ok(());
    };
    if state.emergency_stop.triggers_suspended() || active_sessions(store, &config.id).await? > 0 {
        return Ok(());
    }
    let mut record = run(config, key.clone(), TriggerRunOutcome::Failed, fired_at);
    let Some(launch) = launch else {
        record.detail = Some("The waiting start was lost at a restart.".to_owned());
        return write_run(state, store.db(), &record, None, true)
            .await
            .map(|_| ());
    };
    let launch: CreateSessionRequest = serde_json::from_str(&launch)?;
    match decide(state, store, config, (&key, true), &launch, (now, offset)).await? {
        TriggerFireDecision::Record {
            outcome: TriggerRunOutcome::Started,
            ..
        } => Box::pin(start(state, store, config, key, launch, fired_at))
            .await
            .map(|_| ()),
        TriggerFireDecision::Record { outcome, detail } => {
            (record.outcome, record.detail) = (outcome, detail);
            write_run(state, store.db(), &record, None, true)
                .await
                .map(|_| ())
        }
        TriggerFireDecision::Disabled | TriggerFireDecision::AlreadyFired => Ok(()),
    }
}

// ─── TICKS ──────────────────────────────────────────────────────────────────

/// The key of a schedule slot: a daily start by its local date, so the hour that repeats when
/// summer time ends fires once. A daily start inside the hour skipped when summer time begins
/// fires at the change (`flow_engine::local_time_to_utc`).
fn slot_key(schedule: &TriggerSchedule, slot: i64, utc_offset_minutes: i32) -> String {
    match schedule {
        TriggerSchedule::Daily { .. } => {
            format!("schedule:daily:{}", local_date(slot, utc_offset_minutes))
        }
        TriggerSchedule::Interval { .. } => schedule_idempotency_key(slot),
    }
}

/// The local date at `at` (`YYYY-MM-DD`).
fn local_date(at: i64, utc_offset_minutes: i32) -> String {
    let ctx = TriggerRenderContext {
        now_utc_ms: at,
        utc_offset_minutes,
        ..TriggerRenderContext::default()
    };
    let local = render_trigger_input("{time}", &ctx);
    local.get(..10).unwrap_or(&local).to_owned()
}

async fn tick_schedule(
    ts: &mut TickStore<'_>,
    config: &TriggerConfig,
    schedule: &TriggerSchedule,
    (now, offsets): (i64, &mut Offsets),
) -> Result<(), DaemonError> {
    let state = ts.state;
    let seen = locked(&state.triggers.last_tick).get(&config.id).copied();
    let last = match seen {
        Some(last) => last,
        None => sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MAX(fired_at_utc_ms) FROM trigger_runs WHERE trigger_id = ?1",
        )
        .bind(config.id.as_str())
        .fetch_one(ts.read.db().pool())
        .await?
        .unwrap_or(0)
        .max(config.updated_at_utc_ms),
    };
    if now <= last {
        return Ok(());
    }
    locked(&state.triggers.last_tick).insert(config.id.clone(), now);
    let anchor = config.updated_at_utc_ms;
    let bad = |err: flow_engine::TriggerRuleError| DaemonError::Unprocessable(err.to_string());
    // Slots older than the grace were missed: one record per wake, at their own times.
    let missed = missed_slots(offsets, schedule, anchor, (last, now), MISSED_GRACE_MS)
        .await
        .map_err(bad)?;
    let due_from = last.max(now - MISSED_GRACE_MS);
    let due = (missed_slots(offsets, schedule, anchor, (due_from, now), 0).await).map_err(bad)?;
    // Only a slot to record opens the store for writing; when it cannot open, the next tick
    // looks at the same slots again.
    if missed.is_empty() && due.is_empty() {
        return Ok(());
    }
    let store = match ts.write().await {
        Ok(store) => store,
        Err(err) => {
            let mut ticks = locked(&state.triggers.last_tick);
            if ticks.get(&config.id) == Some(&now) {
                match seen {
                    Some(seen) => ticks.insert(config.id.clone(), seen),
                    None => ticks.remove(&config.id),
                };
            }
            return Err(err);
        }
    };
    let store = &*store;
    if let (Some(&first), Some(&latest)) = (missed.first(), missed.last()) {
        let mut at = Vec::new();
        for t in [first, latest] {
            let ctx = TriggerRenderContext {
                now_utc_ms: t,
                utc_offset_minutes: offsets.at(t).await,
                ..TriggerRenderContext::default()
            };
            at.push(render_trigger_input("{time}", &ctx));
        }
        let key = format!("missed:{first}:{latest}");
        let mut record = run(config, key, TriggerRunOutcome::Missed, latest);
        record.detail = Some(format!(
            "Missed {} starts, {}: the computer slept or Prometheon was closed.",
            missed.len(),
            at.join(" to ")
        ));
        if write_run(state, store.db(), &record, None, false).await? {
            tracing::info!(trigger = %config.id, count = missed.len(), "missed trigger starts logged");
        }
    }
    let offset_now = offsets.at(now).await;
    for slot in due {
        let offset = offsets.at(slot).await;
        let ctx = TriggerRenderContext {
            now_utc_ms: slot,
            utc_offset_minutes: offset,
            ..TriggerRenderContext::default()
        };
        let key = slot_key(schedule, slot, offset);
        Box::pin(fire_as(
            state,
            store,
            config,
            (key, None),
            &ctx,
            (now, offset_now),
        ))
        .await?;
    }
    Ok(())
}

#[cfg(unix)]
fn changed_ms(meta: &std::fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    meta.ctime()
        .saturating_mul(1000)
        .saturating_add(meta.ctime_nsec() / 1_000_000)
}

#[cfg(not(unix))]
fn changed_ms(meta: &std::fs::Metadata) -> i64 {
    (meta.created().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// `*` and `?` on a file name.
fn name_matches(pattern: &[char], name: &[char]) -> bool {
    match (pattern.split_first(), name.split_first()) {
        (None, None) => true,
        (Some(('*', rest)), _) => {
            name_matches(rest, name) || (!name.is_empty() && name_matches(pattern, &name[1..]))
        }
        (Some((p, prest)), Some((n, nrest))) => (*p == '?' || p == n) && name_matches(prest, nrest),
        (Some(_), None) | (None, Some(_)) => false,
    }
}

async fn tick_files(
    ts: &mut TickStore<'_>,
    config: &TriggerConfig,
    (folder, pattern, include_existing): (&str, Option<&str>, bool),
    (now, offsets): (i64, &mut Offsets),
) -> Result<(), DaemonError> {
    let state = ts.state;
    let Ok(mut entries) = tokio::fs::read_dir(ts.read.paths().workspace_root.join(folder)).await
    else {
        return Ok(());
    };
    let pattern: Option<Vec<char>> = pattern.map(|p| p.chars().collect());
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().await?;
        let chars: Vec<char> = name.chars().collect();
        if !meta.is_file()
            || name.starts_with('.')
            || !(pattern.as_deref()).is_none_or(|p| name_matches(p, &chars))
        {
            continue;
        }
        let modified = (meta.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .unwrap_or(0);
        let (path, size) = (entry.path(), meta.len());
        // A copy (Finder, `cp -p`, `mv`) keeps an old modified time: the status change shows it.
        // An already-seen old file whose content and mtime are unchanged ignores ctime-only bumps
        // (xattr/chmod/indexing).
        if !include_existing {
            let key = (config.id.clone(), path.clone());
            if modified <= config.updated_at_utc_ms && changed_ms(&meta) <= config.updated_at_utc_ms
            {
                locked(&state.triggers.preexisting_files).insert(key, (size, modified));
                continue;
            }
            let same_old = locked(&state.triggers.preexisting_files).get(&key).copied()
                == Some((size, modified));
            if same_old {
                continue;
            }
            locked(&state.triggers.preexisting_files).remove(&key);
        }
        let ready = {
            let mut files = locked(&state.triggers.files);
            let seen =
                (files.entry((config.id.clone(), path.clone()))).or_insert((size, modified, now));
            if (seen.0, seen.1) != (size, modified) {
                *seen = (size, modified, now);
            }
            now.saturating_sub(seen.2) >= STABLE_MS
        };
        if !ready {
            continue;
        }
        // The content's hash keys the firing, so the same file never fires twice, also after
        // a restart or a touch; a changed file does. A file its ceiling or its checks hold back
        // is not fired: it is tried again, its hold recorded once a local day.
        let hashed = path.clone();
        let hash = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
            let mut hasher = blake3::Hasher::new();
            hasher.update_reader(std::fs::File::open(hashed)?)?;
            Ok(hasher.finalize().to_hex().to_string())
        })
        .await
        .map_err(|err| DaemonError::Internal(err.to_string()))??;
        let rel = format!("{}/{name}", folder.trim_end_matches('/'));
        let key = format!("file:{rel}:{hash}");
        let text = if size <= flow_engine::triggers::TRIGGER_TEXT_MAX_BYTES as u64 {
            tokio::fs::read_to_string(&path).await.ok()
        } else {
            None
        };
        let offset = offsets.at(now).await;
        let held_key = format!("file-held:{rel}:{hash}:{}", local_date(now, offset));
        let ctx = TriggerRenderContext {
            now_utc_ms: now,
            utc_offset_minutes: offset,
            file_name: Some(&name),
            file_path: Some(&rel),
            file_text: text.as_deref(),
            call: None,
        };
        // A file whose content fired already opens nothing for writing.
        let mut fired = has_fired(ts.read.db(), config, &key).await?;
        if !fired {
            let store = ts.write().await?;
            let keys = (key.clone(), Some(held_key));
            Box::pin(fire_as(state, &store, config, keys, &ctx, (now, offset))).await?;
            fired = has_fired(store.db(), config, &key).await?;
        }
        let mut files = locked(&state.triggers.files);
        if let Some(seen) = files.get_mut(&(config.id.clone(), path))
            && (seen.0, seen.1) == (size, modified)
        {
            // Done once fired; a held file is looked at again a while later.
            seen.2 = if fired {
                i64::MAX
            } else {
                now.saturating_sub(STABLE_MS).saturating_add(HELD_RETRY_MS)
            };
        }
    }
    Ok(())
}

/// Whether this trigger already recorded a firing under `key`.
async fn has_fired(db: &WorkspaceDb, c: &TriggerConfig, key: &str) -> Result<bool, DaemonError> {
    let sql = "SELECT 1 FROM trigger_runs WHERE trigger_id = ?1 AND idempotency_key = ?2";
    let fired: Option<i64> = sqlx::query_scalar(sql)
        .bind(c.id.as_str())
        .bind(key)
        .fetch_optional(db.pool())
        .await?;
    Ok(fired.is_some())
}

/// One workspace in a tick: its store read outside the cache (no folder lock, nothing kept),
/// and opened for writing only once a trigger has something to record.
struct TickStore<'a> {
    state: &'a AppState,
    read: Arc<WorkspaceStore>,
    written: Option<Arc<WorkspaceStore>>,
}

impl TickStore<'_> {
    async fn write(&mut self) -> Result<Arc<WorkspaceStore>, DaemonError> {
        if let Some(store) = &self.written {
            return Ok(Arc::clone(store));
        }
        let root = self.read.paths().workspace_root.clone();
        let store = self.state.workspaces.open(&root).await?;
        locked(&self.state.triggers.opened).insert(root);
        self.written = Some(Arc::clone(&store));
        Ok(store)
    }
}

/// One look at every enabled trigger of every known workspace at `now`. A held-back app (after
/// an emergency stop) fires nothing. A workspace is read; it is opened for writing only where
/// a trigger has something to record, and let go of once nothing else holds it (a session it
/// started holds it as long as it needs it).
pub async fn tick(state: &AppState, now: i64) {
    if state.emergency_stop.triggers_suspended() {
        return;
    }
    let Ok(entries) = state.db.list_workspaces().await else {
        return;
    };
    // One reading of the offsets for every trigger of this tick.
    let mut offsets = Offsets::new(state.triggers.clock());
    let listed: HashSet<&ProjectId> = entries.iter().map(|e| &e.id).collect();
    locked(&state.triggers.quiet)
        .0
        .retain(|id, _| listed.contains(id));
    for entry in &entries {
        let cleared = {
            let quiet = locked(&state.triggers.quiet);
            if quiet.0.get(&entry.id).is_some_and(|&until| now < until) {
                continue;
            }
            quiet.1
        };
        let Some(read) = state.workspaces.read_uncached(&entry.root_path).await else {
            continue;
        };
        let configs = list_triggers(read.db()).await.unwrap_or_default();
        if !configs.iter().any(|c| c.enabled) {
            let mut quiet = locked(&state.triggers.quiet);
            if quiet.1 == cleared {
                quiet.0.insert(entry.id.clone(), now + QUIET_MS);
            }
        }
        let mut ts = TickStore {
            state,
            read,
            written: None,
        };
        for config in configs.iter().filter(|c| c.enabled) {
            if let Err(err) = Box::pin(tick_one(&mut ts, config, (now, &mut offsets))).await {
                tracing::warn!(trigger = %config.id, error = %err, "trigger tick failed");
            }
        }
        ts.read.db().pool().close().await;
    }
    let opened: Vec<PathBuf> = locked(&state.triggers.opened).iter().cloned().collect();
    for root in opened {
        if state.workspaces.release_unused(&root).await {
            locked(&state.triggers.opened).remove(&root);
        }
    }
}

async fn tick_one(
    ts: &mut TickStore<'_>,
    config: &TriggerConfig,
    (now, offsets): (i64, &mut Offsets),
) -> Result<(), DaemonError> {
    let offset = offsets.at(now).await;
    // A waiting firing opens the store for writing only once nothing holds it back.
    let state = ts.state;
    let queued = "SELECT 1 FROM trigger_runs WHERE trigger_id = ?1 AND outcome = 'queued' LIMIT 1";
    let waiting: Option<i64> = sqlx::query_scalar(queued)
        .bind(config.id.as_str())
        .fetch_optional(ts.read.db().pool())
        .await?;
    if waiting.is_some() && active_sessions(&ts.read, &config.id).await? == 0 {
        let store = ts.write().await?;
        Box::pin(drain_queue(state, &store, config, (now, offset))).await?;
    }
    match &config.kind {
        TriggerKind::Schedule { schedule } => {
            Box::pin(tick_schedule(ts, config, schedule, (now, offsets))).await
        }
        TriggerKind::FileWatch {
            folder,
            pattern,
            include_existing,
        } => {
            let watch = (
                folder.as_str(),
                pattern.as_deref(),
                *include_existing == Some(true),
            );
            Box::pin(tick_files(ts, config, watch, (now, offsets))).await
        }
        TriggerKind::LocalCall => Ok(()),
    }
}

/// Holds the computer awake while a session runs, when the app settings ask for it.
async fn keep_awake(state: &AppState) {
    let raw = tokio::fs::read_to_string(settings_file_path(&state.data_dir)).await;
    let wanted = (raw.ok())
        .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
        .and_then(|s| s.keep_awake_while_running)
        == Some(true);
    let mut running = false;
    if wanted {
        for store in state.workspaces.open_stores_snapshot().await {
            let sessions = store.db().list_sessions(None).await.unwrap_or_default();
            running |= sessions.iter().any(|s| s.status == SessionStatus::Running);
        }
    }
    let mut awake = locked(&state.triggers.awake);
    if !running {
        *awake = None;
    } else if awake.is_none() {
        match flow_harnesses::platform::keep_awake() {
            Ok(guard) => *awake = Some(guard),
            Err(err) => tracing::warn!(error = %err, "the computer cannot be kept awake"),
        }
    }
}

/// Ticks every second until `stop`; the caller awaits the handle on shutdown.
pub fn spawn(state: AppState, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(TICK);
        for n in 0_u32.. {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                _ = every.tick() => {}
            }
            Box::pin(tick(&state, state.triggers.now_utc_ms())).await;
            // At start, then once a day: what waited 7 days in Recently Deleted is purged, and
            // the blobs no record names are swept (against the files' real times).
            if n % PURGE_EVERY_TICKS == 0 {
                let now = state.triggers.now_utc_ms();
                Box::pin(crate::retention::purge_expired(&state, now)).await;
                let real_now = flow_contracts::now_utc_ms();
                Box::pin(crate::retention_gc::sweep_known_workspaces(
                    &state, real_now,
                ))
                .await;
            }
            if n % AWAKE_EVERY_TICKS == 0 {
                keep_awake(&state).await;
            }
        }
        *locked(&state.triggers.awake) = None;
    })
}

/// Needs you: the triggers of the workspace `entry` that are on and whose newest firing did not
/// start its session (held by its checks or its daily ceiling, or failed). Each waits since the
/// first such firing after its last start, so it does not grow younger at every firing, and
/// says why in the words of the newest.
///
/// # Errors
/// The workspace store could not be read.
pub async fn blocked_trigger_facts(
    db: &WorkspaceDb,
    entry: &WorkspaceListEntry,
) -> Result<Vec<BlockedTriggerFact>, DaemonError> {
    let blocked = |r: &&TriggerRunRecord| {
        matches!(
            r.outcome,
            TriggerRunOutcome::BlockedPreflight
                | TriggerRunOutcome::BlockedCeiling
                | TriggerRunOutcome::Failed
        )
    };
    let mut facts = Vec::new();
    // A trigger turned off asks nothing of the person.
    for config in list_triggers(db).await?.into_iter().filter(|c| c.enabled) {
        // The newest firing that started or did not decides: a later start clears it.
        let runs = list_runs(db, &config.id, 30).await?;
        let deciding = runs
            .iter()
            .find(|r| r.outcome == TriggerRunOutcome::Started || blocked(r));
        let Some(newest) = deciding.filter(blocked) else {
            continue;
        };
        let since = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MIN(fired_at_utc_ms) FROM trigger_runs WHERE trigger_id = ?1
             AND outcome IN ('blocked_preflight', 'blocked_ceiling', 'failed')
             AND fired_at_utc_ms > COALESCE((SELECT MAX(fired_at_utc_ms) FROM trigger_runs
                 WHERE trigger_id = ?1 AND outcome = 'started'), -1)",
        )
        .bind(config.id.as_str())
        .fetch_one(db.pool())
        .await?;
        facts.push(BlockedTriggerFact {
            project_id: Some(entry.id.clone()),
            project_name: entry.name.clone(),
            trigger_id: config.id,
            trigger_name: config.name,
            detail: newest.detail.clone(),
            fired_at_utc_ms: since.unwrap_or(newest.fired_at_utc_ms),
        });
    }
    Ok(facts)
}

/// The emergency stop holds triggers back (the coordinator's flag stops every tick and call);
/// this part counts the triggers it held.
pub struct TriggersStopHook {
    pub state: AppState,
}

#[async_trait]
impl EmergencyStopHook for TriggersStopHook {
    fn name(&self) -> &'static str {
        "triggers"
    }

    async fn stop_within(&self, _deadline: Instant) -> ContractResult<EmergencyStopCounts> {
        // The flag is already set: a firing under way finishes (its session paused) first.
        drop(self.state.triggers.firing.lock().await);
        let mut held = 0_u32;
        for store in self.state.workspaces.open_stores_snapshot().await {
            let configs = list_triggers(store.db()).await;
            let configs = configs.map_err(|err| ContractError::Other(err.to_string()))?;
            held = held.saturating_add(
                u32::try_from(configs.iter().filter(|c| c.enabled).count()).unwrap_or(u32::MAX),
            );
        }
        Ok(EmergencyStopCounts {
            triggers_suspended: held,
            ..EmergencyStopCounts::default()
        })
    }
}

/// A refused launch as the trigger run records it: the detail, then each field's message and name,
/// so the person sees which folder or branch to fix.
fn failure_detail(err: &flow_contracts::ApiErrorEnvelope) -> String {
    let fields: Vec<String> = (err.fields.iter())
        .map(|f| format!("{} ({})", f.message, f.field))
        .collect();
    if fields.is_empty() {
        err.detail.clone()
    } else {
        format!("{}: {}", err.detail, fields.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[test]
    fn a_refused_trigger_launch_names_the_fields_to_fix() {
        let err = flow_contracts::ApiErrorEnvelope {
            status: 422,
            detail: "Session folder validation failed".to_owned(),
            fields: vec![flow_contracts::FieldValidationError {
                field: "folder_bindings.0.target_branch".to_owned(),
                code: "unknown_target_branch".to_owned(),
                message: "'gone' is not a local branch of 'Shop'".to_owned(),
            }],
            missing_git_identity: None,
            plugin_refusal: None,
        };
        let detail = super::failure_detail(&err);
        assert!(
            detail.contains("folder_bindings.0.target_branch"),
            "{detail}"
        );
        assert!(
            detail.contains("'gone' is not a local branch of 'Shop'"),
            "{detail}"
        );
        let bare = flow_contracts::ApiErrorEnvelope {
            fields: Vec::new(),
            ..err
        };
        assert_eq!(
            super::failure_detail(&bare),
            "Session folder validation failed"
        );
    }

    #[tokio::test]
    async fn each_daily_start_takes_the_offsets_of_its_own_day_across_two_changes() {
        // Berlin 2027: summer time from 03-28 01:00 UTC to 10-31 01:00 UTC, both Sundays.
        const H: i64 = 3_600_000;
        let (spring, autumn) = (20_905 * DAY_MS + H, 21_122 * DAY_MS + H);
        let clock = TestClock::with_changes(0, 60, vec![(spring, 120), (autumn, 60)]);
        let offsets = &mut Offsets::new(Arc::new(clock));
        let sundays = TriggerSchedule::Daily {
            at_local: "02:30".into(),
            weekdays: vec![flow_contracts::Weekday::Sun],
        };
        // A wake after the whole summer: both changes in one stretch, 32 Sundays.
        let window = (spring - 2 * DAY_MS, autumn + 2 * DAY_MS);
        let missed = missed_slots(offsets, &sundays, 0, window, 0).await;
        let missed = missed.unwrap_or_default();
        assert_eq!(missed.len(), 32);
        // The skipped 02:30 starts at the change; summer Sundays at 00:30 UTC; the 02:30 that
        // happens twice starts once, at its first instant.
        assert_eq!(missed.first(), Some(&spring));
        assert_eq!(missed.get(1), Some(&(spring + 7 * DAY_MS - H / 2)));
        assert_eq!(missed.last(), Some(&(autumn - H / 2)));
        // A dry run from mid-October: the next starts cross the autumn change.
        let next = next_slots(offsets, &sundays, 0, autumn - 10 * DAY_MS).await;
        let week = 7 * DAY_MS;
        let after: Vec<i64> = (1..=3).map(|k| autumn + H / 2 + k * week).collect();
        let want = [vec![autumn - week - H / 2, autumn - H / 2], after].concat();
        assert_eq!(next, Ok(want));
    }

    #[test]
    fn daily_slots_are_keyed_by_local_date_across_summer_time_changes() {
        let daily = TriggerSchedule::Daily {
            at_local: "02:30".into(),
            weekdays: Vec::new(),
        };
        let every = TriggerSchedule::Interval {
            minutes: NonZeroU32::MIN,
        };
        // 2026-10-25: 02:30 local happens twice in Berlin, once at UTC+2 and once at UTC+1.
        let (first, again) = (1_792_888_200_000, 1_792_891_800_000);
        let next_day = first + 86_400_000;
        assert_eq!(slot_key(&daily, first, 120), slot_key(&daily, again, 60));
        assert_eq!(slot_key(&daily, first, 120), "schedule:daily:2026-10-25");
        assert_ne!(slot_key(&daily, first, 120), slot_key(&daily, next_day, 60));
        assert_ne!(slot_key(&every, first, 120), slot_key(&every, again, 60));
    }

    #[test]
    fn day_zones_inherits_nearest_boundary_offset_instead_of_utc_zero() {
        let mut map = HashMap::new();
        map.insert(
            10,
            ZoneOffsets::Change {
                before_minutes: 60,
                after_minutes: 120,
                at_utc_ms: 10 * DAY_MS + 3_600_000,
            },
        );
        map.insert(20, ZoneOffsets::Fixed(180));
        let lookup = day_zones(&map);
        assert_eq!(lookup(5), ZoneOffsets::Fixed(60));
        assert_eq!(lookup(25), ZoneOffsets::Fixed(180));
        assert_eq!(day_zones(&HashMap::new())(5), ZoneOffsets::Fixed(0));
    }

    #[tokio::test]
    async fn missed_slots_bounds_offset_queries_over_multi_year_wake() {
        struct CountingClock {
            inner: TestClock,
            calls: std::sync::atomic::AtomicUsize,
        }
        #[async_trait]
        impl TriggerClock for CountingClock {
            fn now_utc_ms(&self) -> i64 {
                self.inner.now_utc_ms()
            }
            async fn utc_offset_minutes(&self, utc_ms: i64) -> i32 {
                self.calls
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.inner.utc_offset_minutes(utc_ms).await
            }
        }
        const H: i64 = 3_600_000;
        let (spring, autumn) = (20_905 * DAY_MS + H, 21_122 * DAY_MS + H);
        let clock = Arc::new(CountingClock {
            inner: TestClock::with_changes(0, 60, vec![(spring, 120), (autumn, 60)]),
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut offsets = Offsets::new(Arc::clone(&clock) as Arc<dyn TriggerClock>);
        let daily = TriggerSchedule::Daily {
            at_local: "02:30".into(),
            weekdays: Vec::new(),
        };
        let five_years = 5 * 365 * DAY_MS;
        let missed = missed_slots(
            &mut offsets,
            &daily,
            0,
            (spring - 2 * DAY_MS, spring + five_years),
            0,
        )
        .await
        .unwrap_or_default();
        assert_eq!(missed.len(), MAX_MISSED_SLOTS);
        // Days -2 and -1 run at 02:30 UTC+1 (01:30 UTC); the skipped 02:30 on spring day starts
        // at the change (`spring`).
        assert_eq!(missed.first(), Some(&(spring - 2 * DAY_MS + H / 2)));
        assert_eq!(missed.get(1), Some(&(spring - DAY_MS + H / 2)));
        assert_eq!(missed.get(2), Some(&spring));
        let calls = clock.calls.load(std::sync::atomic::Ordering::Relaxed);
        assert!(calls < 150, "expected bounded offset probes, got {calls}");
    }
}
