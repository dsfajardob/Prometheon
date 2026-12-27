//! A CLI's plan windows (FTR-METER): how much of a usage window the CLI says is used, read
//! only from what it prints during or after a run, never probed or guessed.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, HarnessId, LoginState, SessionId};

/// The kind of a limit hit whose CLI named no window. Such a hit holds the CLI as a whole: it is
/// stored with no window, never as a window of this name (FTR-METER, follow-up 11).
pub const UNNAMED_LIMIT_KIND: &str = "rate_limit";

/// One window as a CLI printed it (a stream line, or its output after a run). `window_key` is
/// the CLI's own name for the window (`5h`, `weekly`); `used_percent` is `None` when the CLI
/// named the window without a share.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanWindowSample {
    pub window_key: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub resets_at_utc_ms: Option<i64>,
}

/// Where a reading came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlanReadingSource {
    /// A line the CLI streamed during a run.
    Stream,
    /// The CLI's output once a run ended.
    PostRun,
    /// A limit the CLI reported hitting.
    LimitHit,
}

/// One kept reading of a window, at the time it was read (60 days are kept).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanWindowReading {
    pub harness_id: HarnessId,
    pub sample: PlanWindowSample,
    #[specta(type = specta_typescript::Number)]
    pub read_at_utc_ms: i64,
    pub source: PlanReadingSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
}

/// How full a window is against the user's thresholds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlanWindowLevel {
    /// Under the warning threshold.
    Ok,
    /// At or over the warning threshold.
    Warning,
    /// At or over the critical threshold.
    Critical,
    /// The CLI reported the window's limit hit, and it has not reset since.
    Exhausted,
    /// The CLI named the window without a share.
    Unknown,
}

/// Where one window stands: its latest reading and its level.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanWindowState {
    pub harness_id: HarnessId,
    pub sample: PlanWindowSample,
    #[specta(type = specta_typescript::Number)]
    pub read_at_utc_ms: i64,
    pub level: PlanWindowLevel,
    /// The reading is more than 15 minutes old: the screen says how old.
    #[serde(default)]
    pub stale: bool,
    /// The window's reset time has passed since it was read: its share is no longer known.
    #[serde(default)]
    pub reset_since: bool,
    /// Until when a limit hit on this window holds (exhausted before it); `None` without one.
    /// The screen weighs it against its own clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub exhausted_until_utc_ms: Option<i64>,
}

/// A limit a CLI reported hitting during a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ProviderLimitEvent {
    pub harness_id: HarnessId,
    /// The window it names, when the CLI named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub resets_at_utc_ms: Option<i64>,
    #[specta(type = specta_typescript::Number)]
    pub hit_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// The tokens this CLI's runs reported between its previous kept hit and this one (runs
    /// that started in between); `None` for its first kept hit. A fact, never a forecast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub tokens_before: Option<u64>,
}

/// What is known of one CLI on the Plans page, beside its windows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanCliFacts {
    pub harness_id: HarnessId,
    /// The sign-in state the daemon's detection found; never probed to answer.
    pub login: LoginState,
    /// The sessions and agents of the runs going on now that use this CLI.
    pub active_sessions: Vec<SessionId>,
    pub active_agents: Vec<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub last_limit_at_utc_ms: Option<i64>,
    /// The tokens its runs reported that started since its last kept hit; `None` without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub tokens_since_last_limit: Option<u64>,
    /// Until when a hit that named no window holds: the CLI itself is at its limit before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub at_limit_until_utc_ms: Option<i64>,
}

/// The shares (in percent) at which a window warns and turns critical; the user's settings
/// (`plan_meter`), 80 and 95 when unset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlanMeterThresholds {
    pub warn_percent: u8,
    pub critical_percent: u8,
}

impl Default for PlanMeterThresholds {
    fn default() -> Self {
        Self {
            warn_percent: 80,
            critical_percent: 95,
        }
    }
}

/// `GET /api/plans`: every CLI's windows and recent limit hits, over the known workspaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlansOverviewResponse {
    pub windows: Vec<PlanWindowState>,
    pub limit_events: Vec<ProviderLimitEvent>,
    pub thresholds: PlanMeterThresholds,
    #[serde(default)]
    pub clis: Vec<PlanCliFacts>,
    /// Known workspaces whose store could not be read (outdated, unavailable or failing): their
    /// readings, hits and tokens are not in these figures.
    #[serde(default)]
    pub stores_left_out: u32,
    /// How many limit hits the 60 days hold; `limit_events` lists only the newest of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_events_total: Option<u32>,
}

/// The `/ws/global` frame sent after plan readings or a limit hit were saved: the app reads
/// `GET /api/plans` again. It carries nothing else, is never stored and has no sequence number
/// (`seq` is 0); it is told from the stream's other frames by its `plans_changed` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlansChangedFrame {
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    #[specta(type = specta_typescript::Number)]
    pub ts_utc_ms: i64,
    /// Always `true`.
    pub plans_changed: bool,
}

impl PlansChangedFrame {
    /// The frame for a save seen at `ts_utc_ms`.
    #[must_use]
    pub const fn new(ts_utc_ms: i64) -> Self {
        Self {
            seq: 0,
            ts_utc_ms,
            plans_changed: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_default_to_80_and_95_and_a_sample_without_a_share_keeps_none() {
        assert_eq!(
            PlanMeterThresholds::default(),
            PlanMeterThresholds {
                warn_percent: 80,
                critical_percent: 95
            }
        );
        let sample: Result<PlanWindowSample, _> =
            serde_json::from_str(r#"{"window_key":"weekly","label":"Weekly"}"#);
        assert!(sample.is_ok_and(|s| s.used_percent.is_none() && s.resets_at_utc_ms.is_none()));
    }
}
