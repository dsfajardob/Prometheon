//! The trigger shell: once a second it starts the sessions of the schedules that came due and
//! of the files that stayed unchanged for [`FILE_WATCH_STABLE_SECONDS`], logs the starts a sleep
//! or a stopped daemon missed, starts a queued firing once the earlier session ended, and keeps
//! the computer awake while a session runs when the app settings ask for it. The rules are
//! pure (`flow_engine::triggers`); triggers and their runs are workspace records.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, UNIX_EPOCH},
};

use async_trait::async_trait;
use axum::Json;
use flow_contracts::{
    AppSettings, AttentionItem, AttentionKind, ContractError, ContractResult, CreateSessionRequest,
    EmergencyStopCounts, FILE_WATCH_STABLE_SECONDS, KeepAwakeGuard, SessionId,
    SessionPreflightReport, SessionStatus, TriggerAttribution, TriggerConfig, TriggerId,
    TriggerKind, TriggerRunOutcome, TriggerRunRecord, TriggerSchedule, now_utc_ms,
    traits::EmergencyStopHook,
};
use flow_engine::{
    TriggerFireDecision, TriggerFireFacts, TriggerRenderContext, detect_missed_runs,
    evaluate_trigger_fire, render_trigger_input, render_trigger_launch, schedule_idempotency_key,
    session_engine::lifecycle::is_ended,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    db::WorkspaceDb,
    error::DaemonError,
    routes::AppState,
    sessions_routes::{create_session_as, preflight_session},
    settings::settings_file_path,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

/// A watched file: its size, its modified time and since when both are unchanged.
type FileSeen = (u64, i64, i64);
/// A run row: key, outcome, session, detail, time.
type RunRow = (String, String, Option<String>, Option<String>, i64);

const TICK: Duration = Duration::from_secs(1);
/// A schedule slot older than this when the daemon looks is logged as missed, not started.
const MISSED_GRACE_MS: i64 = 120_000;
const STABLE_MS: i64 = FILE_WATCH_STABLE_SECONDS as i64 * 1000;
/// Ticks between two looks at whether the computer should be kept awake.
const AWAKE_EVERY_TICKS: u32 = 15;

/// What the triggers keep between ticks; everything else is in the workspace stores.
#[derive(Default)]
pub struct TriggerService {
    /// Per trigger: the last time its schedule was looked at.
    last_tick: Mutex<HashMap<TriggerId, i64>>,
    /// Per watched file: its size, its modified time and since when both are unchanged
    /// (`i64::MAX` once it fired).
    files: Mutex<HashMap<(TriggerId, PathBuf), FileSeen>>,
    /// The launch of a firing waiting for an earlier session (lost on restart: re-rendered).
    queued: Mutex<HashMap<TriggerId, CreateSessionRequest>>,
    /// One firing at a time, so a check and its record cannot interleave with another's.
    firing: tokio::sync::Mutex<()>,
    awake: Mutex<Option<Box<dyn KeepAwakeGuard>>>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TriggerService {
    /// An edited trigger counts its schedule and its files afresh.
    pub fn forget(&self, id: &TriggerId) {
        locked(&self.last_tick).remove(id);
        locked(&self.files).retain(|(t, _), _| t != id);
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

/// Records a firing; `false` when this trigger and key already fired.
async fn insert_run(db: &WorkspaceDb, r: &TriggerRunRecord) -> Result<bool, DaemonError> {
    let done = sqlx::query("INSERT OR IGNORE INTO trigger_runs VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
        .bind(r.trigger_id.as_str())
        .bind(&r.idempotency_key)
        .bind(serde_json::to_value(r.outcome)?.as_str())
        .bind(r.session_id.as_ref().map(SessionId::as_str))
        .bind(&r.detail)
        .bind(r.fired_at_utc_ms)
        .execute(db.pool())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// The local time's offset from UTC at `now`, as the OS has it (summer time included).
pub(crate) async fn utc_offset_minutes(state: &AppState, now: i64) -> i32 {
    let sql = "SELECT CAST(strftime('%s', ?1, 'unixepoch', 'localtime') AS INTEGER) - ?1";
    let secs: Result<i64, _> = sqlx::query_scalar(sql)
        .bind(now.div_euclid(1000))
        .fetch_one(state.db.pool())
        .await;
    secs.ok()
        .and_then(|s| i32::try_from(s / 60).ok())
        .unwrap_or(0)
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
/// going and the launch checks of the session it would start.
pub(crate) async fn decide(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    key: &str,
    launch: &CreateSessionRequest,
    now: i64,
) -> Result<TriggerFireDecision, DaemonError> {
    let history = list_runs(store.db(), &config.id, 1000).await?;
    let active_sessions = active_sessions(store, &config.id).await?;
    let mut report = SessionPreflightReport {
        can_launch: true,
        skipped_step_ids: Vec::new(),
        checks: Vec::new(),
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
        utc_offset_minutes: utc_offset_minutes(state, now).await,
    };
    Ok(match evaluate_trigger_fire(config, &facts) {
        TriggerFireDecision::Record {
            outcome: TriggerRunOutcome::BlockedPreflight,
            detail,
        } => TriggerFireDecision::Record {
            outcome: TriggerRunOutcome::BlockedPreflight,
            detail: refused.or(detail),
        },
        other @ (TriggerFireDecision::Disabled
        | TriggerFireDecision::AlreadyFired
        | TriggerFireDecision::Record { .. }) => other,
    })
}

/// Starts the session of a recorded firing and records what became of it.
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
    let (outcome, session_id, detail) =
        match create_session_as(state.clone(), launch, Some(attribution)).await {
            Ok((_, Json(session))) => (TriggerRunOutcome::Started, Some(session.id), None),
            Err(err) => (TriggerRunOutcome::Failed, None, Some(err.0.detail)),
        };
    let record = TriggerRunRecord {
        trigger_id: config.id.clone(),
        idempotency_key: key,
        outcome,
        session_id,
        detail,
        fired_at_utc_ms,
    };
    sqlx::query(
        "UPDATE trigger_runs SET outcome = ?3, session_id = ?4, detail = ?5
         WHERE trigger_id = ?1 AND idempotency_key = ?2",
    )
    .bind(record.trigger_id.as_str())
    .bind(&record.idempotency_key)
    .bind(serde_json::to_value(outcome)?.as_str())
    .bind(record.session_id.as_ref().map(SessionId::as_str))
    .bind(&record.detail)
    .execute(store.db().pool())
    .await?;
    Ok(record)
}

/// Fires a trigger once under `key`: records the outcome and starts or queues its session.
/// `None` when it is off or this key already fired (nothing is recorded).
pub async fn fire(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    key: String,
    ctx: &TriggerRenderContext<'_>,
    now: i64,
) -> Result<Option<TriggerRunRecord>, DaemonError> {
    let _one = state.triggers.firing.lock().await;
    let launch = render_trigger_launch(&config.launch, ctx);
    let TriggerFireDecision::Record { outcome, detail } =
        decide(state, store, config, &key, &launch, now).await?
    else {
        return Ok(None);
    };
    let record = TriggerRunRecord {
        trigger_id: config.id.clone(),
        idempotency_key: key,
        outcome,
        session_id: None,
        detail,
        fired_at_utc_ms: now,
    };
    if !insert_run(store.db(), &record).await? {
        return Ok(None);
    }
    match outcome {
        TriggerRunOutcome::Started => {
            let started = start(state, store, config, record.idempotency_key, launch, now);
            return started.await.map(Some);
        }
        TriggerRunOutcome::Queued => {
            locked(&state.triggers.queued).insert(config.id.clone(), launch);
        }
        TriggerRunOutcome::SkippedOverlap
        | TriggerRunOutcome::BlockedCeiling
        | TriggerRunOutcome::BlockedPreflight
        | TriggerRunOutcome::Failed => {
            tracing::info!(trigger = %config.id, ?outcome, "trigger fired without a session");
        }
    }
    Ok(Some(record))
}

/// Starts the waiting firing once the trigger's earlier session has ended.
async fn drain_queue(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    now: i64,
) -> Result<(), DaemonError> {
    let _one = state.triggers.firing.lock().await;
    let sql = "SELECT idempotency_key, fired_at_utc_ms FROM trigger_runs
               WHERE trigger_id = ?1 AND outcome = 'queued' ORDER BY rowid LIMIT 1";
    let queued: Option<(String, i64)> = sqlx::query_as(sql)
        .bind(config.id.as_str())
        .fetch_optional(store.db().pool())
        .await?;
    let Some((key, fired_at)) = queued else {
        return Ok(());
    };
    if active_sessions(store, &config.id).await? > 0 {
        return Ok(());
    }
    let ctx = TriggerRenderContext {
        now_utc_ms: fired_at,
        utc_offset_minutes: utc_offset_minutes(state, now).await,
        ..TriggerRenderContext::default()
    };
    let waiting = locked(&state.triggers.queued).remove(&config.id);
    let launch = waiting.unwrap_or_else(|| render_trigger_launch(&config.launch, &ctx));
    start(state, store, config, key, launch, fired_at).await?;
    Ok(())
}

// ─── TICKS ──────────────────────────────────────────────────────────────────

async fn tick_schedule(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    schedule: &TriggerSchedule,
    now: i64,
) -> Result<(), DaemonError> {
    let seen = locked(&state.triggers.last_tick).get(&config.id).copied();
    let last = match seen {
        Some(last) => last,
        None => sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MAX(fired_at_utc_ms) FROM trigger_runs WHERE trigger_id = ?1",
        )
        .bind(config.id.as_str())
        .fetch_one(store.db().pool())
        .await?
        .unwrap_or(0)
        .max(config.updated_at_utc_ms),
    };
    if now <= last {
        return Ok(());
    }
    locked(&state.triggers.last_tick).insert(config.id.clone(), now);
    let offset = utc_offset_minutes(state, now).await;
    let anchor = config.updated_at_utc_ms;
    let slots = detect_missed_runs(schedule, anchor, last, now, offset, 0)
        .map_err(|err| DaemonError::Unprocessable(err.to_string()))?;
    for slot in slots {
        let key = schedule_idempotency_key(slot);
        let ctx = TriggerRenderContext {
            now_utc_ms: slot,
            utc_offset_minutes: offset,
            ..TriggerRenderContext::default()
        };
        if now - slot <= MISSED_GRACE_MS {
            fire(state, store, config, key, &ctx, now).await?;
            continue;
        }
        let when = render_trigger_input("{time}", &ctx);
        let missed = TriggerRunRecord {
            trigger_id: config.id.clone(),
            idempotency_key: key,
            outcome: TriggerRunOutcome::Failed,
            session_id: None,
            detail: Some(format!(
                "Missed the start of {when}: the computer slept or Prometheon was closed."
            )),
            fired_at_utc_ms: now,
        };
        if insert_run(store.db(), &missed).await? {
            tracing::info!(trigger = %config.id, slot, "missed trigger start logged");
        }
    }
    Ok(())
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
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    (folder, pattern, include_existing): (&str, Option<&str>, bool),
    now: i64,
) -> Result<(), DaemonError> {
    let Ok(mut entries) = tokio::fs::read_dir(store.paths().workspace_root.join(folder)).await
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
        if modified <= config.updated_at_utc_ms && !include_existing {
            continue;
        }
        let (path, size) = (entry.path(), meta.len());
        let ready = {
            let mut files = locked(&state.triggers.files);
            let seen =
                (files.entry((config.id.clone(), path.clone()))).or_insert((size, modified, now));
            if (seen.0, seen.1) != (size, modified) {
                *seen = (size, modified, now);
            }
            let ready = now.saturating_sub(seen.2) >= STABLE_MS;
            if ready {
                seen.2 = i64::MAX;
            }
            ready
        };
        if !ready {
            continue;
        }
        // The content's hash keys the firing, so the same file never fires twice, also after
        // a restart or a touch; a changed file does.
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
        let ctx = TriggerRenderContext {
            now_utc_ms: now,
            utc_offset_minutes: utc_offset_minutes(state, now).await,
            file_name: Some(&name),
            file_path: Some(&rel),
            file_text: text.as_deref(),
            call: None,
        };
        fire(state, store, config, key, &ctx, now).await?;
    }
    Ok(())
}

/// One look at every enabled trigger of every known workspace at `now`. A held-back app (after
/// an emergency stop) fires nothing.
pub async fn tick(state: &AppState, now: i64) {
    if state.emergency_stop.triggers_suspended() {
        return;
    }
    let Ok(entries) = state.db.list_workspaces().await else {
        return;
    };
    for entry in entries {
        let Ok(WorkspaceLookup::Open(read)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let configs = list_triggers(read.db()).await.unwrap_or_default();
        let configs: Vec<_> = configs.into_iter().filter(|c| c.enabled).collect();
        if configs.is_empty() {
            continue;
        }
        drop(read);
        let store = match state.workspaces.open(&entry.root_path).await {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(workspace = %entry.root_path.display(), error = %err, "triggers not checked");
                continue;
            }
        };
        for config in &configs {
            if let Err(err) = tick_one(state, &store, config, now).await {
                tracing::warn!(trigger = %config.id, error = %err, "trigger tick failed");
            }
        }
    }
}

async fn tick_one(
    state: &AppState,
    store: &WorkspaceStore,
    config: &TriggerConfig,
    now: i64,
) -> Result<(), DaemonError> {
    drain_queue(state, store, config, now).await?;
    match &config.kind {
        TriggerKind::Schedule { schedule } => {
            tick_schedule(state, store, config, schedule, now).await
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
            tick_files(state, store, config, watch, now).await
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
            tick(&state, now_utc_ms()).await;
            if n % AWAKE_EVERY_TICKS == 0 {
                keep_awake(&state).await;
            }
        }
        *locked(&state.triggers.awake) = None;
    })
}

/// Needs you: a trigger whose latest firing was held by its checks or its daily ceiling.
pub async fn blocked_trigger_items(state: &AppState) -> Vec<AttentionItem> {
    let mut items = Vec::new();
    let Ok(entries) = state.db.list_workspaces().await else {
        return items;
    };
    for entry in entries {
        let Ok(WorkspaceLookup::Open(store)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        for config in list_triggers(store.db()).await.unwrap_or_default() {
            let latest = list_runs(store.db(), &config.id, 1)
                .await
                .unwrap_or_default();
            let Some(run) = latest.into_iter().next().filter(|r| {
                matches!(
                    r.outcome,
                    TriggerRunOutcome::BlockedPreflight | TriggerRunOutcome::BlockedCeiling
                )
            }) else {
                continue;
            };
            items.push(AttentionItem {
                id: format!("att_trigger_{}", config.id),
                kind: AttentionKind::BlockedTrigger,
                session_id: SessionId::new(String::new()),
                session_title: String::new(),
                project_id: Some(entry.id.clone()),
                project_name: entry.name.clone(),
                turn_id: None,
                card_code: None,
                sentence: format!(
                    "Trigger '{}' did not start its session. {}",
                    config.name,
                    run.detail.unwrap_or_default()
                ),
                action_label: "Open trigger".to_owned(),
                waiting_since_utc_ms: run.fired_at_utc_ms,
                gate: None,
            });
        }
    }
    items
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
