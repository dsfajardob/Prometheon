//! The user's app settings: `GET`, `PUT` and `PATCH /api/settings` over
//! `{data_dir}/settings.json`.
//!
//! Configuration only (hard constraints 2 and 8). The routes of this file are merged into the
//! API router by `routes::build_router`.

use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock, Weak},
};

use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{
    AppSettings, CoordinatorSettings, DaemonSettingsFile, DailyBackupSchedule,
    DisclaimerAcceptance, FieldValidationError, HarnessId, ProcessWatchSettings,
    SETTINGS_SCHEMA_VERSION, UnknownKeys,
};
use flow_engine::{validate_local_server_url, validate_preferences};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::{
    definitions::{atomic_write_file, ensure_no_secret},
    env_policy::{all_billing_names, harness_facts},
    error::Spec002ApiError,
    routes::AppState,
    stored_files::{SETTINGS_NESTED_GROUPS, merge_over_stored, refuse_newer_file},
};

pub(crate) const KNOWN_KEYS: [&str; 26] = [
    "default_orchestrator_harness",
    "workspace_root",
    "default_max_parallel_cards",
    "skill_library_path",
    "legacy_code_check_command",
    "local_model_server_url",
    "stall_warn_minutes",
    "stall_stop_minutes",
    "after_restart",
    "concurrency",
    "keep_awake_while_running",
    "profile",
    "locale",
    "start_page",
    "default_cli",
    "default_yolo",
    "appearance",
    "notifications",
    "confirmations",
    "builder_billing_opt_in",
    "process_watch",
    "kept_rounds",
    "plan_prices",
    "cost_limits",
    "plan_meter",
    "setup_completed",
];

/// Upper bound on `ProcessWatchSettings::max_per_run` so one settings file cannot hold unbounded
/// watched process rows in memory or per store write.
pub const MAX_PROCESS_WATCH_PER_RUN: u32 = 1_000;

/// Clamps `ProcessWatchSettings::max_per_run` to [`MAX_PROCESS_WATCH_PER_RUN`].
#[must_use]
pub fn clamp_process_watch(mut settings: ProcessWatchSettings) -> ProcessWatchSettings {
    settings.max_per_run = settings.max_per_run.min(MAX_PROCESS_WATCH_PER_RUN);
    settings
}

type ProcessWatchSlots = Mutex<HashMap<PathBuf, Weak<RwLock<ProcessWatchSettings>>>>;

fn process_watch_slots() -> &'static ProcessWatchSlots {
    static SLOTS: OnceLock<ProcessWatchSlots> = OnceLock::new();
    SLOTS.get_or_init(ProcessWatchSlots::default)
}

fn canonical_data_dir_key(data_dir: &Path) -> PathBuf {
    std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

/// Loads `AppSettings::process_watch` from `{data_dir}/settings.json` once at daemon boot and
/// returns the shared in-memory handle updated whenever `/api/settings` writes `settings.json`.
pub async fn load_live_process_watch_settings(
    data_dir: &Path,
) -> Arc<RwLock<ProcessWatchSettings>> {
    let initial = read_user_settings(data_dir)
        .await
        .map_or_default(|s| clamp_process_watch(s.process_watch_or_default()));
    let key = canonical_data_dir_key(data_dir);
    let mut slots = crate::lock::lock_mutex(process_watch_slots());
    slots.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = slots.get(&key).and_then(Weak::upgrade) {
        *crate::lock::write_rwlock(&existing) = initial;
        return existing;
    }
    let handle = Arc::new(RwLock::new(initial));
    slots.insert(key, Arc::downgrade(&handle));
    handle
}

fn update_live_process_watch_settings(data_dir: &Path, settings: ProcessWatchSettings) {
    let key = canonical_data_dir_key(data_dir);
    let existing = crate::lock::lock_mutex(process_watch_slots())
        .get(&key)
        .and_then(Weak::upgrade);
    if let Some(handle) = existing {
        *crate::lock::write_rwlock(&handle) = clamp_process_watch(settings);
    }
}

/// The settings key of the disclaimer acceptance. It is no setting a settings write names
/// (not in [`KNOWN_KEYS`]): every write keeps the stored value, and only
/// [`write_disclaimer_acceptance`] changes it.
const DISCLAIMER_ACCEPTANCE_KEY: &str = "disclaimer_acceptance";

/// The settings key of the emergency stop's hold on triggers
/// (`DaemonSettingsFile::triggers_held_since_utc_ms`). Like the acceptance it is no setting:
/// every write keeps the stored value, and only [`hold_triggers_locked`] and
/// [`release_triggers_locked`] change it.
const TRIGGERS_HELD_KEY: &str = "triggers_held_since_utc_ms";

/// The settings key of the opt-in daily workspace backup schedule
/// (`DaemonSettingsFile::daily_backup`). Carried across every settings write and changed only by
/// `/api/storage/settings` or the daily backup scheduler.
const DAILY_BACKUP_KEY: &str = "daily_backup";

/// The settings key of the app's coordinator settings (`DaemonSettingsFile::coordinator`).
/// Carried across every settings write; only `/api/settings/orchestrator` changes it.
const COORDINATOR_KEY: &str = "coordinator";

/// Returns `{data_dir}/settings.json`.
#[must_use]
pub fn settings_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

/// The sub-router of the settings routes (nested under `/api`).
pub fn settings_router() -> Router<AppState> {
    Router::new().route(
        "/settings",
        get(get_settings).put(put_settings).patch(patch_settings),
    )
}

/// The local model server address in the app settings, when one is set.
pub async fn read_local_model_server_url(data_dir: &Path) -> Option<String> {
    let raw = tokio::fs::read_to_string(settings_file_path(data_dir))
        .await
        .ok()?;
    serde_json::from_str::<AppSettings>(&raw)
        .ok()?
        .local_model_server_url
        .filter(|url| !url.trim().is_empty())
}

fn invalid_field(field: &str, code: &str, message: String) -> Spec002ApiError {
    Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

fn parse_opt<T: DeserializeOwned>(
    obj: &Map<String, Value>,
    field: &str,
    errors: &mut Vec<FieldValidationError>,
) -> Option<T> {
    let val = obj.get(field).filter(|v| !v.is_null())?;
    serde_json::from_value::<T>(val.clone()).map_or_else(
        |err| {
            errors.push(FieldValidationError {
                field: field.to_owned(),
                code: "invalid_field".to_owned(),
                message: format!("Invalid value for '{field}': {err}"),
            });
            None
        },
        Some,
    )
}

/// The most a plan price may say it costs a month: a typo of zeros is refused, not summed.
pub(crate) const MAX_PLAN_MONTHLY_USD: f64 = 100_000.0;

/// FTR-PRICING: a plan price is a sum of dollars up to [`MAX_PLAN_MONTHLY_USD`] (one per CLI
/// and day, named); each limit is a positive amount. FTR-METER: a window warns before it turns
/// critical, both within 1..=100.
fn money_errors(settings: &AppSettings) -> Vec<FieldValidationError> {
    let refuse = |field: &str, message: &str| FieldValidationError {
        field: field.to_owned(),
        code: "out_of_range".to_owned(),
        message: message.to_owned(),
    };
    let mut errors = Vec::new();
    let prices = settings.plan_prices.as_deref().unwrap_or_default();
    let mut days = std::collections::BTreeSet::new();
    for p in prices {
        let usd_ok =
            p.monthly_usd.is_finite() && (0.0..=MAX_PLAN_MONTHLY_USD).contains(&p.monthly_usd);
        if !usd_ok || p.plan_name.trim().is_empty() {
            errors.push(refuse(
                "plan_prices",
                "A plan price is a name and 0 to 100,000 dollars a month.",
            ));
        }
        if !days.insert((p.harness_id.clone(), p.effective_from)) {
            errors.push(refuse("plan_prices", "One plan price per CLI and day."));
        }
    }
    if let Some(limits) = &settings.cost_limits {
        let bad_usd = (limits.max_session_billed_usd).is_some_and(|v| !(v.is_finite() && v > 0.0));
        if bad_usd || limits.artifact_limit_bytes == 0 {
            errors.push(refuse("cost_limits", "Each limit is more than 0."));
        }
    }
    if let Some(t) = settings.plan_meter
        && !(0 < t.warn_percent && t.warn_percent < t.critical_percent && t.critical_percent <= 100)
    {
        errors.push(refuse(
            "plan_meter",
            "The warning comes before critical, both from 1 to 100 percent.",
        ));
    }
    errors
}

fn parse_settings_object(raw: &Value) -> Result<AppSettings, Spec002ApiError> {
    let Some(obj) = raw.as_object() else {
        return Err(invalid_field(
            "settings",
            "invalid_settings",
            "Settings payload must be a JSON object.".to_owned(),
        ));
    };
    ensure_no_secret(raw)?;

    let mut errors = Vec::new();
    let mut settings = AppSettings {
        default_orchestrator_harness: parse_opt::<HarnessId>(
            obj,
            "default_orchestrator_harness",
            &mut errors,
        ),
        workspace_root: parse_opt::<PathBuf>(obj, "workspace_root", &mut errors),
        default_max_parallel_cards: parse_opt::<NonZeroU32>(
            obj,
            "default_max_parallel_cards",
            &mut errors,
        ),
        skill_library_path: parse_opt::<PathBuf>(obj, "skill_library_path", &mut errors),
        legacy_code_check_command: parse_opt::<String>(
            obj,
            "legacy_code_check_command",
            &mut errors,
        ),
        local_model_server_url: parse_opt::<String>(obj, "local_model_server_url", &mut errors),
        stall_warn_minutes: parse_opt::<NonZeroU32>(obj, "stall_warn_minutes", &mut errors),
        stall_stop_minutes: parse_opt::<NonZeroU32>(obj, "stall_stop_minutes", &mut errors),
        after_restart: parse_opt(obj, "after_restart", &mut errors),
        concurrency: parse_opt(obj, "concurrency", &mut errors),
        keep_awake_while_running: parse_opt(obj, "keep_awake_while_running", &mut errors),
        profile: parse_opt(obj, "profile", &mut errors),
        locale: parse_opt(obj, "locale", &mut errors),
        start_page: parse_opt(obj, "start_page", &mut errors),
        default_cli: parse_opt(obj, "default_cli", &mut errors),
        default_yolo: parse_opt(obj, "default_yolo", &mut errors),
        appearance: parse_opt(obj, "appearance", &mut errors),
        notifications: parse_opt(obj, "notifications", &mut errors),
        confirmations: parse_opt(obj, "confirmations", &mut errors),
        builder_billing_opt_in: parse_opt(obj, "builder_billing_opt_in", &mut errors),
        process_watch: parse_opt::<ProcessWatchSettings>(obj, "process_watch", &mut errors)
            .map(clamp_process_watch),
        kept_rounds: parse_opt::<NonZeroU32>(obj, "kept_rounds", &mut errors),
        disclaimer_acceptance: None,
        plan_prices: parse_opt(obj, "plan_prices", &mut errors),
        cost_limits: parse_opt(obj, "cost_limits", &mut errors),
        plan_meter: parse_opt(obj, "plan_meter", &mut errors),
        setup_completed: parse_opt(obj, "setup_completed", &mut errors),
    };
    errors.extend(money_errors(&settings));
    if let Some(raw_url) = settings.local_model_server_url.take() {
        match validate_local_server_url(&raw_url) {
            Ok(url) => settings.local_model_server_url = Some(url),
            Err(err) => errors.push(FieldValidationError {
                field: "local_model_server_url".to_owned(),
                code: err.code().to_owned(),
                message: err.to_string(),
            }),
        }
    }
    let (warn, stop) = (
        settings.stall_warn_minutes_or_default(),
        settings.stall_stop_minutes_or_default(),
    );
    if warn >= stop {
        let field = match settings.stall_warn_minutes {
            Some(_) => "stall_warn_minutes",
            None => "stall_stop_minutes",
        };
        errors.push(FieldValidationError {
            field: field.to_owned(),
            code: "out_of_range".to_owned(),
            message: format!(
                "The stall warning ({warn} min) must come before the stop ({stop} min)."
            ),
        });
    }
    if settings.kept_rounds.is_some_and(|n| n.get() < 2) {
        errors.push(FieldValidationError {
            field: "kept_rounds".to_owned(),
            code: "out_of_range".to_owned(),
            message: "Keep at least 2 rounds.".to_owned(),
        });
    }
    // The language is a tag, the folder name of its pack (D-092). Whether a pack with that tag
    // is installed is not asked here: a tag without a usable pack shows English and is kept.
    if let Some(tag) = settings.locale.as_ref().and_then(|l| l.language.as_ref())
        && !flow_engine::is_safe_language_tag(tag.as_str())
    {
        errors.push(FieldValidationError {
            field: "locale.language".to_owned(),
            code: "invalid_language_tag".to_owned(),
            message: "The language is a tag such as en, es or pt-BR.".to_owned(),
        });
    }
    // The theme pack id is a safe folder name (or `base` for the built-in look). Whether the
    // pack is installed is not asked here: a missing or unusable pack shows `base` and is kept.
    if let Some(pack_id) = settings
        .appearance
        .as_ref()
        .and_then(|a| a.theme_pack.as_ref())
        && !crate::themes_routes::is_safe_theme_id(pack_id.as_str())
    {
        errors.push(FieldValidationError {
            field: "appearance.theme_pack".to_owned(),
            code: "invalid_theme_pack_id".to_owned(),
            message: "A theme pack id is 2 to 40 lowercase letters, digits, '-' or '_', starting with a letter.".to_owned(),
        });
    }
    if !errors.is_empty() {
        let detail = if errors.len() == 1 {
            errors[0].message.clone()
        } else {
            "Settings validation failed".to_owned()
        };
        return Err(Spec002ApiError::unprocessable(detail, errors));
    }
    Ok(settings)
}

async fn read_settings_raw(path: &Path) -> Result<Option<String>, Spec002ApiError> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(Spec002ApiError::internal(format!(
            "Failed to read settings file: {err}"
        ))),
    }
}

fn corrupt_settings_error(path: &Path, err: &serde_json::Error) -> Spec002ApiError {
    Spec002ApiError::internal(format!(
        "Cannot read settings file '{}' because it is not valid JSON ({err}). Fix its JSON syntax or remove the file, then try again.",
        path.display()
    ))
}

/// The settings file as a JSON object, `None` when there is none. A file that does not parse is
/// an error (it is never replaced), and one stamped with a newer `schema_version` than
/// [`SETTINGS_SCHEMA_VERSION`] is refused (409) so this version never writes over it.
async fn read_settings_file(path: &Path) -> Result<Option<Map<String, Value>>, Spec002ApiError> {
    let Some(text) = read_settings_raw(path).await? else {
        return Ok(None);
    };
    let stored = serde_json::from_str::<Map<String, Value>>(&text)
        .map_err(|err| corrupt_settings_error(path, &err))?;
    refuse_newer_file(
        &stored,
        &path.display().to_string(),
        SETTINGS_SCHEMA_VERSION,
    )?;
    Ok(Some(stored))
}

async fn get_settings(State(state): State<AppState>) -> Result<Json<AppSettings>, Spec002ApiError> {
    read_user_settings(&state.data_dir).await.map(Json)
}

/// The user's settings as stored, read key by key; the defaults when no file exists. Writes
/// nothing.
pub(crate) async fn read_user_settings(data_dir: &Path) -> Result<AppSettings, Spec002ApiError> {
    let path = settings_file_path(data_dir);
    let Some(raw) = read_settings_raw(&path).await? else {
        return Ok(AppSettings::default());
    };
    parse_settings_lenient(&raw).map_err(|err| corrupt_settings_error(&path, &err))
}

/// Strictly read-only synchronous read of the user's settings (for diagnostics). Returns
/// defaults when the file does not exist or cannot be parsed.
pub(crate) fn read_user_settings_best_effort_sync(data_dir: &Path) -> AppSettings {
    let Ok(raw) = std::fs::read_to_string(settings_file_path(data_dir)) else {
        return AppSettings::default();
    };
    parse_settings_lenient(&raw).unwrap_or_default()
}

/// Reads the settings file key by key: a key whose value does not parse (an enum value a newer
/// version wrote, say) is skipped and logged, so one bad key never fails the whole read.
fn parse_settings_lenient(text: &str) -> Result<AppSettings, serde_json::Error> {
    let mut file: Map<String, Value> = serde_json::from_str(text)?;
    lift_kept_rounds(&mut file);
    let mut kept = Map::new();
    for (key, value) in file {
        if !KNOWN_KEYS.contains(&key.as_str()) {
            continue;
        }
        let single = Value::Object(Map::from_iter([(key.clone(), value.clone())]));
        match serde_json::from_value::<AppSettings>(single) {
            Ok(_) => {
                kept.insert(key, value);
            }
            Err(err) => {
                tracing::warn!(setting = %key, error = %err, "skipped a setting that does not parse");
            }
        }
    }
    let mut parsed: AppSettings = serde_json::from_value(Value::Object(kept))?;
    parsed.process_watch = parsed.process_watch.map(clamp_process_watch);
    Ok(parsed)
}

/// Reads a stored `kept_rounds` of 1 (the app accepted it before 2 became the least) as 2, so it
/// neither keeps 1 round nor refuses a later write that does not touch it.
fn lift_kept_rounds(file: &mut Map<String, Value>) {
    if let Some(value) = file.get_mut("kept_rounds")
        && value.as_u64() == Some(1)
    {
        *value = Value::from(2_u32);
    }
}

/// Takes out of `stored` every known key the patch does not name whose value does not parse on
/// its own (a value a newer version wrote): it is neither checked nor lost, and is written back
/// as it was.
fn set_aside_unparsed(
    stored: &mut Map<String, Value>,
    patch: &Map<String, Value>,
) -> Map<String, Value> {
    let unparsed: Vec<String> = stored
        .iter()
        .filter(|(key, value)| {
            !patch.contains_key(key.as_str())
                && KNOWN_KEYS.contains(&key.as_str())
                && serde_json::from_value::<AppSettings>(Value::Object(Map::from_iter([(
                    (*key).clone(),
                    (*value).clone(),
                )])))
                .is_err()
        })
        .map(|(key, _)| key.clone())
        .collect();
    let mut out = Map::with_capacity(unparsed.len());
    for key in unparsed {
        if let Some(value) = stored.remove(&key) {
            out.insert(key, value);
        }
    }
    out
}

/// Applies `patch` to `target` as a JSON merge patch (RFC 7396): objects merge key by key, a
/// `null` removes its key, anything else replaces.
fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    if let Value::Object(target) = target {
        for (key, value) in patch {
            if value.is_null() {
                target.remove(key);
            } else {
                merge_patch(target.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
    }
}

/// The dotted path of the first key `patch` sets that the typed settings dropped, which is a
/// key no setting has (`appearance.theem`).
fn dropped_patch_key(prefix: &str, patch: &Map<String, Value>, typed: &Value) -> Option<String> {
    let mut dropped = Vec::new();
    dropped_patch_keys(prefix, patch, typed, &mut dropped);
    dropped.into_iter().next()
}

/// Every dotted path `patch` sets that the typed settings dropped, in the order of the patch.
fn dropped_patch_keys(
    prefix: &str,
    patch: &Map<String, Value>,
    typed: &Value,
    out: &mut Vec<String>,
) {
    for (key, value) in patch.iter().filter(|(_, v)| !v.is_null()) {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match (typed.get(key), value.as_object()) {
            (None, _) => out.push(path),
            (Some(child), Some(nested)) => dropped_patch_keys(&path, nested, child, out),
            (Some(_), None) => {}
        }
    }
}

async fn put_settings(
    State(state): State<AppState>,
    Json(raw): Json<Value>,
) -> Result<Json<AppSettings>, Spec002ApiError> {
    let _writing = state.settings_writes.lock().await;
    let stored = stored_settings(&state).await?;
    write_settings(&state, &raw, Map::new(), None, &stored).await
}

/// The settings file as stored, empty when there is none (see [`read_settings_file`]).
async fn stored_settings(state: &AppState) -> Result<Map<String, Value>, Spec002ApiError> {
    Ok(read_settings_file(&settings_file_path(&state.data_dir))
        .await?
        .unwrap_or_default())
}

/// Saves `raw` as the whole settings and applies its concurrency caps to the live pool. The
/// caller holds `settings_writes`, so no two writes interleave. `kept` holds stored values that
/// do not parse and were not changed; they are written back as they were. `changed` names the
/// top-level keys a patch sets: only they pass the preference rule, so a stored value the write
/// does not change never refuses it (D-065); `None` checks the whole body. `stored` is the
/// document the write lies over, read under the same lock: the file as stored, or for a merge
/// patch the file with the patch applied, so a `null` that deletes an unknown key sticks.
async fn write_settings(
    state: &AppState,
    raw: &Value,
    kept: Map<String, Value>,
    changed: Option<&Map<String, Value>>,
    stored: &Map<String, Value>,
) -> Result<Json<AppSettings>, Spec002ApiError> {
    let settings = validate_settings(state, raw, changed).await?;
    let path = settings_file_path(&state.data_dir);
    // The acceptance is carried over from the document the write lies over, never from `raw`.
    let on_disk = AppSettings {
        disclaimer_acceptance: acceptance_in(stored),
        ..settings.clone()
    };
    // The header is stamped on every write; the keys this version does not own (at the top
    // level, and at any depth inside the groups of `SETTINGS_NESTED_GROUPS`) are kept with the new
    // settings laid over them.
    let typed = serde_json::to_value(DaemonSettingsFile {
        schema_version: Some(SETTINGS_SCHEMA_VERSION),
        app_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        // Carried over like the acceptance: only the emergency stop's hold changes it.
        triggers_held_since_utc_ms: held_in(stored),
        daily_backup: daily_backup_in(stored),
        coordinator: coordinator_in(stored),
        settings: on_disk,
        extra: UnknownKeys::new(),
    })
    .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize settings: {err}")))?;
    let Value::Object(mut merged) =
        merge_over_stored::<DaemonSettingsFile>(&typed, stored, SETTINGS_NESTED_GROUPS).0
    else {
        return Err(Spec002ApiError::internal(
            "Settings did not serialize to a JSON object",
        ));
    };
    for (key, value) in kept {
        merged.entry(key).or_insert(value);
    }
    // The keys kept from the existing file are written again: a secret someone put there by hand
    // must not be stored a second time by the app (hard constraint 2).
    let merged = Value::Object(merged);
    ensure_no_secret(&merged)?;
    let pretty = serde_json::to_string_pretty(&merged).map_err(|err| {
        Spec002ApiError::internal(format!("Failed to format settings JSON: {err}"))
    })?;
    atomic_write_file(&path, &format!("{pretty}\n"))
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write settings file: {err}"))
        })?;
    state
        .concurrency
        .set_settings(settings.concurrency_or_default());
    update_live_process_watch_settings(&state.data_dir, settings.process_watch_or_default());
    state.platform().apply_settings(&settings);
    crate::themes_routes::sync_active_theme_icon_for_choice(
        state,
        settings
            .appearance
            .as_ref()
            .and_then(|a| a.theme_pack.clone()),
    )
    .await;
    Ok(Json(settings))
}

/// When the hold on triggers began, as `file` keeps it. A key that is there but is no whole
/// number still holds triggers back (it fails safe), with an unknown start of `0`.
fn held_in(file: &Map<String, Value>) -> Option<i64> {
    file.get(TRIGGERS_HELD_KEY)
        .filter(|value| !value.is_null())
        .map(|value| value.as_i64().unwrap_or(0))
}

/// When the emergency stop's hold on triggers began, as the settings file keeps it; `None` when
/// triggers are not held. Writes nothing.
///
/// # Errors
/// The settings file cannot be read or does not parse.
pub(crate) async fn read_triggers_hold(data_dir: &Path) -> Result<Option<i64>, Spec002ApiError> {
    let path = settings_file_path(data_dir);
    let Some(text) = read_settings_raw(&path).await? else {
        return Ok(None);
    };
    let file = serde_json::from_str::<Map<String, Value>>(&text)
        .map_err(|err| corrupt_settings_error(&path, &err))?;
    Ok(held_in(&file))
}

/// Keeps the emergency stop's hold on triggers in the settings file, `since_utc_ms` unless the
/// file already holds them (the first time stays), through the one settings writer, every other
/// stored key kept as it is. The caller holds `settings_writes`, so the read and the write are
/// one step.
///
/// # Errors
/// The settings file cannot be read or written (a newer file, say).
pub(crate) async fn hold_triggers_locked(
    state: &AppState,
    since_utc_ms: i64,
) -> Result<(), Spec002ApiError> {
    if read_triggers_hold(&state.data_dir).await?.is_some() {
        return Ok(());
    }
    write_triggers_key_locked(state, Some(since_utc_ms)).await
}

/// Removes the emergency stop's hold on triggers from the settings file, writing nothing when
/// the file does not hold them. The caller holds `settings_writes`.
///
/// # Errors
/// The settings file cannot be read or written.
pub(crate) async fn release_triggers_locked(state: &AppState) -> Result<(), Spec002ApiError> {
    if read_triggers_hold(&state.data_dir).await?.is_none() {
        return Ok(());
    }
    write_triggers_key_locked(state, None).await
}

async fn write_triggers_key_locked(
    state: &AppState,
    since_utc_ms: Option<i64>,
) -> Result<(), Spec002ApiError> {
    let nothing = Map::new();
    let (merged, kept, mut stored) = patched_file(state, &nothing, false).await?;
    match since_utc_ms {
        Some(since) => stored.insert(TRIGGERS_HELD_KEY.to_owned(), Value::from(since)),
        None => stored.remove(TRIGGERS_HELD_KEY),
    };
    write_settings(state, &merged, kept, Some(&nothing), &stored)
        .await
        .map(drop)
}

fn acceptance_in(file: &Map<String, Value>) -> Option<DisclaimerAcceptance> {
    serde_json::from_value(file.get(DISCLAIMER_ACCEPTANCE_KEY)?.clone()).ok()
}

fn daily_backup_in(file: &Map<String, Value>) -> Option<DailyBackupSchedule> {
    serde_json::from_value(file.get(DAILY_BACKUP_KEY)?.clone()).ok()
}

/// The coordinator settings of a settings file, `None` when it has none (or they do not parse).
pub(crate) fn coordinator_in(file: &Map<String, Value>) -> Option<CoordinatorSettings> {
    serde_json::from_value(file.get(COORDINATOR_KEY)?.clone()).ok()
}

/// Reads the persisted opt-in daily backup schedule without writing anything (defaults to disabled).
pub(crate) async fn read_daily_backup_schedule(
    data_dir: &Path,
) -> Result<DailyBackupSchedule, Spec002ApiError> {
    let path = settings_file_path(data_dir);
    let Some(text) = read_settings_raw(&path).await? else {
        return Ok(DailyBackupSchedule::default());
    };
    let file = serde_json::from_str::<Map<String, Value>>(&text)
        .map_err(|err| corrupt_settings_error(&path, &err))?;
    Ok(daily_backup_in(&file).unwrap_or_default())
}

/// Atomically updates `DaemonSettingsFile::daily_backup` under `state.settings_writes`, keeping
/// all other settings, headers, and unknown keys intact.
pub(crate) async fn update_daily_backup_schedule<F>(
    state: &AppState,
    update: F,
) -> Result<DailyBackupSchedule, Spec002ApiError>
where
    F: FnOnce(&mut DailyBackupSchedule),
{
    let _writing = state.settings_writes.lock().await;
    let nothing = Map::new();
    let (merged, kept, mut stored) = patched_file(state, &nothing, false).await?;
    let mut schedule = daily_backup_in(&stored).unwrap_or_default();
    update(&mut schedule);
    let value = serde_json::to_value(&schedule)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize: {err}")))?;
    stored.insert(DAILY_BACKUP_KEY.to_owned(), value);
    write_settings(state, &merged, kept, Some(&nothing), &stored)
        .await
        .map(|_| schedule)
}

/// The stored coordinator settings without writing anything (none stored: every key unset).
pub(crate) async fn read_coordinator_settings(
    data_dir: &Path,
) -> Result<CoordinatorSettings, Spec002ApiError> {
    let path = settings_file_path(data_dir);
    let Some(text) = read_settings_raw(&path).await? else {
        return Ok(CoordinatorSettings::default());
    };
    let file = serde_json::from_str::<Map<String, Value>>(&text)
        .map_err(|err| corrupt_settings_error(&path, &err))?;
    Ok(coordinator_in(&file).unwrap_or_default())
}

/// Stores `settings` whole (a key left out is unset) through the one settings writer, every
/// other stored key kept as it is.
pub(crate) async fn update_coordinator_settings(
    state: &AppState,
    settings: CoordinatorSettings,
) -> Result<CoordinatorSettings, Spec002ApiError> {
    let _writing = state.settings_writes.lock().await;
    let nothing = Map::new();
    let (merged, kept, mut stored) = patched_file(state, &nothing, false).await?;
    let value = serde_json::to_value(&settings)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize: {err}")))?;
    stored.insert(COORDINATOR_KEY.to_owned(), value);
    write_settings(state, &merged, kept, Some(&nothing), &stored)
        .await
        .map(|_| settings)
}

/// The disclaimer acceptance stored in the settings file, `None` when there is none (or it does
/// not parse). Writes nothing.
pub(crate) async fn read_disclaimer_acceptance(
    data_dir: &Path,
) -> Result<Option<DisclaimerAcceptance>, Spec002ApiError> {
    let Some(text) = read_settings_raw(&settings_file_path(data_dir)).await? else {
        return Ok(None);
    };
    Ok(serde_json::from_str::<Map<String, Value>>(&text)
        .ok()
        .and_then(|file| acceptance_in(&file)))
}

/// Stores `acceptance` in the settings file through the one settings writer, every other stored
/// key kept as it is.
pub(crate) async fn write_disclaimer_acceptance(
    state: &AppState,
    acceptance: DisclaimerAcceptance,
) -> Result<(), Spec002ApiError> {
    let _writing = state.settings_writes.lock().await;
    let nothing = Map::new();
    let (merged, kept, mut stored) = patched_file(state, &nothing, false).await?;
    let value = serde_json::to_value(acceptance)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize: {err}")))?;
    stored.insert(DISCLAIMER_ACCEPTANCE_KEY.to_owned(), value);
    write_settings(state, &merged, kept, Some(&nothing), &stored)
        .await
        .map(drop)
}

/// Keeps the Builder's ticks that are a billing name some CLI declares now (`declared`). A name
/// the file already held that no CLI declares any more is dropped and logged, so a stale tick
/// never blocks a save; any other is refused, naming its field and never its text.
fn builder_tick_errors(
    settings: &mut AppSettings,
    before: &[String],
    declared: &[String],
) -> Vec<FieldValidationError> {
    let Some(ticks) = settings.builder_billing_opt_in.take() else {
        return Vec::new();
    };
    let listed = |list: &[String], name: &str| list.iter().any(|n| n.eq_ignore_ascii_case(name));
    let (mut kept, mut errors) = (Vec::new(), Vec::new());
    for (index, name) in ticks.into_iter().enumerate() {
        let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if listed(declared, &name) {
            kept.push(name);
        } else if listed(before, &name) {
            let shown = if is_name {
                name.as_str()
            } else {
                "(not a name)"
            };
            tracing::info!(
                name = shown,
                "a Builder tick no CLI declares any more was dropped"
            );
        } else {
            let (code, message) = if is_name {
                (
                    "unknown_billing_name",
                    "Only a billing variable that a CLI declares can be ticked.",
                )
            } else {
                (
                    "not_a_name",
                    "Only a variable's name can be ticked: letters, digits and _, never a value.",
                )
            };
            errors.push(FieldValidationError {
                field: format!("builder_billing_opt_in[{index}]"),
                code: code.to_owned(),
                message: message.to_owned(),
            });
        }
    }
    settings.builder_billing_opt_in = Some(kept);
    errors
}

/// Parses `raw` as the whole settings and checks the preference rule on the keys `changed`
/// names (the whole body when `None`), and the Builder's ticks against the stored ones and the
/// billing names the CLIs declare, as every write does before touching the file.
async fn validate_settings(
    state: &AppState,
    raw: &Value,
    changed: Option<&Map<String, Value>>,
) -> Result<AppSettings, Spec002ApiError> {
    let mut settings = parse_settings_object(raw)?;
    let mut errors = match (changed, serde_json::to_value(&settings)) {
        (Some(patch), Ok(Value::Object(mut typed))) => {
            typed.retain(|key, _| patch.contains_key(key));
            let named =
                serde_json::from_value::<AppSettings>(Value::Object(typed)).unwrap_or_default();
            validate_preferences(&named, &state.harness_registry.descriptors())
        }
        (Some(_) | None, _) => {
            validate_preferences(&settings, &state.harness_registry.descriptors())
        }
    };
    let before = read_user_settings(&state.data_dir).await?;
    let before = before.builder_billing_opt_in.unwrap_or_default();
    let declared = all_billing_names(&harness_facts(state.harness_registry.as_ref()));
    errors.extend(builder_tick_errors(&mut settings, &before, &declared));
    // A plan price names a CLI this app knows.
    let unknown_cli = (settings.plan_prices.iter().flatten())
        .any(|p| state.harness_registry.get(&p.harness_id).is_none());
    if unknown_cli && changed.is_none_or(|patch| patch.contains_key("plan_prices")) {
        errors.push(FieldValidationError {
            field: "plan_prices".to_owned(),
            code: "unknown_harness".to_owned(),
            message: "A plan price names a CLI this app does not know.".to_owned(),
        });
    }
    if let Some(first) = errors.first() {
        return Err(Spec002ApiError::unprocessable(
            first.message.clone(),
            errors,
        ));
    }
    Ok(settings)
}

/// Changes only the keys the body names, as a JSON merge patch (RFC 7396): nested objects
/// merge, a `null` at any depth removes its key, and a key no setting has is refused.
async fn patch_settings(
    State(state): State<AppState>,
    Json(raw): Json<Value>,
) -> Result<Json<AppSettings>, Spec002ApiError> {
    let _writing = state.settings_writes.lock().await;
    apply_settings_patch(&state, raw, true).await
}

/// Replaces the top-level keys the body names (a key set to `null` is removed), for a caller
/// that already holds `settings_writes` and sends whole values.
pub(crate) async fn patch_settings_locked(
    state: &AppState,
    raw: Value,
) -> Result<Json<AppSettings>, Spec002ApiError> {
    apply_settings_patch(state, raw, false).await
}

async fn apply_settings_patch(
    state: &AppState,
    raw: Value,
    nested_merge: bool,
) -> Result<Json<AppSettings>, Spec002ApiError> {
    let Some(patch) = raw.as_object() else {
        let stored = stored_settings(state).await?;
        return write_settings(state, &raw, Map::new(), None, &stored).await;
    };
    let (merged, kept, stored) = patched_file(state, patch, nested_merge).await?;
    // A merge patch lies over the patched document; a caller sending whole values over the file
    // as stored, so the unknown keys inside a group it replaces are kept.
    let base = merged
        .as_object()
        .filter(|_| nested_merge)
        .unwrap_or(&stored);
    write_settings(state, &merged, kept, Some(patch), base).await
}

/// Checks, without writing, what `patch_settings_locked` would write for `patch`: the whole
/// settings the file would hold and the dotted paths of the patch no setting has (they are not
/// written), or the refusal naming each field. The caller holds `settings_writes`.
pub(crate) async fn check_settings_patch_locked(
    state: &AppState,
    patch: &Map<String, Value>,
) -> Result<(AppSettings, Vec<String>), Spec002ApiError> {
    let (merged, _, _) = patched_file(state, patch, false).await?;
    let settings = validate_settings(state, &merged, Some(patch)).await?;
    let typed = serde_json::to_value(&settings)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize settings: {err}")))?;
    let mut dropped = Vec::new();
    dropped_patch_keys("", patch, &typed, &mut dropped);
    Ok((settings, dropped))
}

/// The settings file with `patch` applied, the stored values that do not parse and that the
/// patch leaves alone (written back as they were), and the file as stored.
async fn patched_file(
    state: &AppState,
    patch: &Map<String, Value>,
    nested_merge: bool,
) -> Result<(Value, Map<String, Value>, Map<String, Value>), Spec002ApiError> {
    if let Some(key) = patch.keys().find(|k| !KNOWN_KEYS.contains(&k.as_str())) {
        return Err(invalid_field(
            key,
            "unknown_setting",
            format!("'{key}' is not a setting."),
        ));
    }
    let stored = stored_settings(state).await?;
    let mut merged = stored.clone();
    lift_kept_rounds(&mut merged);
    let kept = set_aside_unparsed(&mut merged, patch);
    for (key, value) in patch {
        if value.is_null() {
            merged.remove(key);
        } else if nested_merge {
            merge_patch(merged.entry(key.clone()).or_insert(Value::Null), value);
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    let merged = Value::Object(merged);
    if nested_merge {
        let typed = serde_json::to_value(parse_settings_object(&merged)?).map_err(|err| {
            Spec002ApiError::internal(format!("Failed to serialize settings: {err}"))
        })?;
        if let Some(path) = dropped_patch_key("", patch, &typed) {
            let message = format!("'{path}' is not a setting.");
            return Err(invalid_field(&path, "unknown_setting", message));
        }
    }
    Ok((merged, kept, stored))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn a_hold_key_that_is_no_whole_number_still_holds_triggers_back() {
        for (file, held) in [
            (serde_json::json!({}), None),
            (serde_json::json!({ TRIGGERS_HELD_KEY: null }), None),
            (serde_json::json!({ TRIGGERS_HELD_KEY: 7 }), Some(7)),
            (
                serde_json::json!({ TRIGGERS_HELD_KEY: "yesterday" }),
                Some(0),
            ),
            (serde_json::json!({ TRIGGERS_HELD_KEY: 1.5 }), Some(0)),
        ] {
            let file = file.as_object().cloned().unwrap_or_default();
            assert_eq!(held_in(&file), held, "{file:?}");
        }
    }

    #[test]
    fn known_keys_match_all_app_settings_fields() -> Result<(), Box<dyn std::error::Error>> {
        let full = AppSettings {
            default_orchestrator_harness: Some(HarnessId::new("ClaudeCode")),
            workspace_root: Some(PathBuf::from("/tmp/workspaces")),
            default_max_parallel_cards: Some(NonZeroU32::MIN),
            skill_library_path: Some(PathBuf::from("/tmp/skills")),
            legacy_code_check_command: Some("cargo test".to_owned()),
            local_model_server_url: Some("http://127.0.0.1:1234/v1".to_owned()),
            stall_warn_minutes: Some(NonZeroU32::MIN),
            stall_stop_minutes: Some(NonZeroU32::MIN),
            after_restart: Some(flow_contracts::session_runtime::AfterRestartPolicy::AutoResume),
            concurrency: Some(flow_contracts::session_runtime::ConcurrencySettings::default()),
            keep_awake_while_running: Some(true),
            profile: Some(flow_contracts::UserProfile {
                display_name: Some("Ada".to_owned()),
            }),
            locale: Some(flow_contracts::LocalePreferences::default()),
            start_page: Some(flow_contracts::StartPage::Flows),
            default_cli: Some(flow_contracts::DefaultCli {
                harness_id: HarnessId::new("ClaudeCode"),
                model: None,
                effort: None,
            }),
            default_yolo: Some(flow_contracts::YoloConfig::default()),
            appearance: Some(flow_contracts::AppearancePreferences::default()),
            notifications: Some(flow_contracts::NotificationPreferences::default()),
            confirmations: Some(flow_contracts::ConfirmationPreferences::default()),
            builder_billing_opt_in: Some(vec!["ANTHROPIC_API_KEY".to_owned()]),
            process_watch: Some(ProcessWatchSettings::default()),
            kept_rounds: NonZeroU32::new(2),
            // Not a setting: only `POST /api/disclaimer/accept` writes it.
            disclaimer_acceptance: None,
            plan_prices: Some(Vec::new()),
            cost_limits: Some(flow_contracts::CostCeilingSettings::default()),
            plan_meter: Some(flow_contracts::PlanMeterThresholds::default()),
            setup_completed: Some(true),
        };
        let value = serde_json::to_value(&full)?;
        let obj = value
            .as_object()
            .ok_or("AppSettings must serialize as a JSON object")?;
        let serialized_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        let known_keys: BTreeSet<&str> = KNOWN_KEYS.into_iter().collect();
        assert_eq!(serialized_keys, known_keys);
        // Every setting has an app default or is one of those documented to have none.
        let defaults = serde_json::to_value(flow_contracts::preference_app_defaults())?;
        let mut covered: BTreeSet<&str> = defaults
            .as_object()
            .map_or_default(|o| o.keys().map(String::as_str).collect());
        covered.extend([
            "profile",
            "default_cli",
            "workspace_root",
            "skill_library_path",
            "local_model_server_url",
            "legacy_code_check_command",
            "default_orchestrator_harness",
            "builder_billing_opt_in",
            "process_watch",
            // None: no plan price, no cost limit and the meter's own 80 and 95 until set.
            "plan_prices",
            "cost_limits",
            "plan_meter",
            "setup_completed",
        ]);
        assert_eq!(covered, known_keys);
        Ok(())
    }

    #[test]
    fn plan_meter_warns_before_it_turns_critical() {
        let with = |warn_percent, critical_percent| AppSettings {
            plan_meter: Some(flow_contracts::PlanMeterThresholds {
                warn_percent,
                critical_percent,
            }),
            ..AppSettings::default()
        };
        assert!(money_errors(&with(80, 95)).is_empty());
        for (warn, critical) in [(95, 80), (0, 95), (80, 101), (90, 90)] {
            let errors = money_errors(&with(warn, critical));
            assert!(
                errors.iter().any(|e| e.field == "plan_meter"),
                "{warn}/{critical}"
            );
        }
    }

    #[test]
    fn the_saved_language_is_any_tag_of_the_accepted_shape() {
        // The two languages the choice was once closed to still read, and so does a pack's tag.
        for tag in ["en", "es", "pt-BR", "zh-Hans-CN"] {
            let patch = serde_json::json!({"locale": {"language": tag}});
            let language = parse_settings_object(&patch)
                .ok()
                .and_then(|s| s.locale)
                .and_then(|l| l.language);
            assert_eq!(
                language.as_ref().map(flow_contracts::LanguageTag::as_str),
                Some(tag),
                "{tag}"
            );
        }
        for tag in ["", "ES", "../es", "es_ES", "nul", "english"] {
            let patch = serde_json::json!({"locale": {"language": tag}});
            let fields: Vec<String> = match parse_settings_object(&patch) {
                Ok(_) => Vec::new(),
                Err(Spec002ApiError(envelope)) => {
                    envelope.fields.into_iter().map(|f| f.field).collect()
                }
            };
            assert_eq!(fields, ["locale.language"], "{tag}");
        }
    }

    #[test]
    fn patch_merges_nested_groups_and_names_keys_no_setting_has()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut file = serde_json::json!({"appearance": {"theme": "dark", "motion": "reduced"}});
        merge_patch(
            &mut file,
            &serde_json::json!({"appearance": {"density": "compact", "motion": null}}),
        );
        assert_eq!(
            file,
            serde_json::json!({"appearance": {"theme": "dark", "density": "compact"}})
        );

        let cases = [
            (
                serde_json::json!({"appearance": {"density": "compact"}}),
                None,
            ),
            (
                serde_json::json!({"appearance": {"theem": "dark"}}),
                Some("appearance.theem"),
            ),
            (
                serde_json::json!({"notifications": {"sound": false, "volume": 3}}),
                Some("notifications.volume"),
            ),
            (serde_json::json!({"appearance": {"theme": null}}), None),
            (serde_json::json!({"locale": {"language": "es"}}), None),
        ];
        for (patch, expected) in cases {
            let parsed = parse_settings_object(&patch).map_err(|_| "the patch must parse")?;
            let typed = serde_json::to_value(parsed)?;
            let obj = patch.as_object().ok_or("patch is an object")?;
            assert_eq!(
                dropped_patch_key("", obj, &typed).as_deref(),
                expected,
                "{patch}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_patch_keeps_a_stored_value_a_newer_version_wrote() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut stored = serde_json::from_value::<Map<String, Value>>(serde_json::json!({
            "appearance": { "theme": "aurora" },
            "default_max_parallel_cards": 3
        }))?;
        let patch = serde_json::from_value::<Map<String, Value>>(
            serde_json::json!({ "default_max_parallel_cards": 4 }),
        )?;
        let kept = set_aside_unparsed(&mut stored, &patch);
        assert_eq!(
            kept.get("appearance"),
            Some(&serde_json::json!({ "theme": "aurora" }))
        );
        assert!(!stored.contains_key("appearance"));
        assert!(stored.contains_key("default_max_parallel_cards"));
        // A key the patch names is checked as usual, never set aside.
        let mut stored_again = Map::from_iter([(
            "appearance".to_owned(),
            serde_json::json!({ "theme": "aurora" }),
        )]);
        let named = Map::from_iter([(
            "appearance".to_owned(),
            serde_json::json!({ "theme": "dark" }),
        )]);
        assert!(set_aside_unparsed(&mut stored_again, &named).is_empty());
        Ok(())
    }

    #[test]
    fn kept_rounds_is_read_written_and_refused_at_zero() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = parse_settings_object(&serde_json::json!({"kept_rounds": 50}))
            .map_err(|err| err.0.detail)?;
        assert_eq!(parsed.kept_rounds, NonZeroU32::new(50));
        assert_eq!(
            serde_json::to_value(&parsed)?,
            serde_json::json!({"kept_rounds": 50})
        );
        for count in [0, 1] {
            let Err(refused) = parse_settings_object(&serde_json::json!({"kept_rounds": count}))
            else {
                return Err(format!("a count of {count} must be refused").into());
            };
            let fields: Vec<&str> = refused.0.fields.iter().map(|f| f.field.as_str()).collect();
            assert_eq!((refused.0.status, fields), (422, vec!["kept_rounds"]));
        }
        Ok(())
    }

    #[test]
    fn read_skips_a_key_that_does_not_parse() -> Result<(), Box<dyn std::error::Error>> {
        let settings = parse_settings_lenient(
            r#"{"appearance":{"theme":"sepia"},"start_page":"flows","keep_awake_while_running":true,"future_key":1}"#,
        )?;
        assert_eq!(settings.appearance, None);
        assert_eq!(settings.start_page, Some(flow_contracts::StartPage::Flows));
        assert_eq!(settings.keep_awake_while_running, Some(true));
        Ok(())
    }

    #[test]
    fn process_watch_parses_defaults_clamps_max_per_run_and_rejects_unknown_nested_keys()
    -> Result<(), Box<dyn std::error::Error>> {
        let empty = parse_settings_object(&serde_json::json!({}))
            .map_err(|_| "empty settings object must parse")?;
        assert_eq!(empty.process_watch, None);
        assert_eq!(
            empty.process_watch_or_default(),
            ProcessWatchSettings::default()
        );

        let group_empty = parse_settings_object(&serde_json::json!({"process_watch": {}}))
            .map_err(|_| "empty process_watch object must parse")?;
        assert_eq!(
            group_empty.process_watch,
            Some(ProcessWatchSettings::default())
        );

        let clamped = parse_settings_object(&serde_json::json!({
            "process_watch": { "poll_secs": 3, "min_duration_secs": 1, "max_per_run": 50_000 }
        }))
        .map_err(|_| "clamped process_watch must parse")?;
        let pw = clamped.process_watch_or_default();
        assert_eq!(
            (pw.poll_secs.get(), pw.min_duration_secs, pw.max_per_run),
            (3, 1, MAX_PROCESS_WATCH_PER_RUN)
        );

        assert!(
            parse_settings_object(&serde_json::json!({"process_watch": {"poll_secs": 0}})).is_err()
        );
        let patch = serde_json::json!({"process_watch": {"bogus": 1}});
        let parsed = parse_settings_object(&patch).map_err(|_| "patch must parse")?;
        let typed = serde_json::to_value(parsed)?;
        let obj = patch.as_object().ok_or("patch is an object")?;
        assert_eq!(
            dropped_patch_key("", obj, &typed).as_deref(),
            Some("process_watch.bogus")
        );
        Ok(())
    }
}
