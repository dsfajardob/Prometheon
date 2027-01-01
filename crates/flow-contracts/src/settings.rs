//! The user's app settings: `{data_dir}/settings.json`.
//!
//! Configuration only (hard constraints 2 and 8): no credential field, and nothing an agent
//! produced. Every field is optional, so an older file and a file with keys this version does not
//! know both load.

use std::{num::NonZeroU32, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    HarnessId, ProcessWatchSettings, YoloConfig,
    preferences::{
        AppearancePreferences, ConfirmationPreferences, DefaultCli, LocalePreferences,
        NotificationPreferences, StartPage, UserProfile,
    },
    session_runtime::{AfterRestartPolicy, ConcurrencySettings},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct AppSettings {
    /// The harness that plans and coordinates when a flow does not name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_orchestrator_harness: Option<HarnessId>,
    /// The folder under which the folder picker proposes new workspaces. The user's own folder:
    /// the app writes nothing there by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    /// How many cards run at once when a flow does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_parallel_cards: Option<NonZeroU32>,
    /// A folder of skills the user keeps on this computer, read in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_library_path: Option<PathBuf>,
    /// The check command for code outputs kept from older settings files. Empty by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_code_check_command: Option<String>,
    /// The address of a model server the user runs on their own (an OpenAI-compatible
    /// `http(s)://host:port/v1`). An address only: no key is stored for it, ever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model_server_url: Option<String>,
    /// Minutes an invocation may stay silent before its node shows a stall warning.
    /// [`DEFAULT_STALL_WARN_MINUTES`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_warn_minutes: Option<NonZeroU32>,
    /// Minutes an invocation may stay silent before it is stopped as stuck.
    /// [`DEFAULT_STALL_STOP_MINUTES`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_stop_minutes: Option<NonZeroU32>,
    /// What happens to sessions a restart interrupted. [`AfterRestartPolicy::WaitPaused`] when
    /// missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_restart: Option<AfterRestartPolicy>,
    /// How many agent invocations run at once. [`ConcurrencySettings::default`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<ConcurrencySettings>,
    /// Keep the computer awake while sessions run (triggers start sessions unattended). Off
    /// when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_awake_while_running: Option<bool>,
    /// How the app names the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<UserProfile>,
    /// How times and dates are written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<LocalePreferences>,
    /// The screen the app opens on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_page: Option<StartPage>,
    /// The CLI the Builder and a flow without its own choice run on. Ids only, never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cli: Option<DefaultCli>,
    /// The YOLO switches a new session starts from, under the project's and the flow's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_yolo: Option<YoloConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<AppearancePreferences>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<NotificationPreferences>,
    /// The confirmations the user turned off (only those of actions with an undo).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmations: Option<ConfirmationPreferences>,
    /// The billing variables the person ticked for the Builder, which works in no project: by
    /// NAME only, never a value, each one a CLI declares. The Builder's CLI is passed a ticked
    /// name it is held to; nothing is ticked when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_billing_opt_in: Option<Vec<String>>,
    /// How a run's processes are watched. [`ProcessWatchSettings::default`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_watch: Option<ProcessWatchSettings>,
    /// How many of a session's latest rounds keep their details; older rounds keep one line.
    /// [`crate::DEFAULT_KEPT_ROUNDS`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_rounds: Option<NonZeroU32>,
    /// The execution disclaimer version the user accepted on this computer. Written only by
    /// `POST /api/disclaimer/accept`; no settings write, import or export changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disclaimer_acceptance: Option<crate::DisclaimerAcceptance>,
    /// What the user pays each month for each CLI's plan, from a day on (FTR-PRICING).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_prices: Option<Vec<crate::PlanPriceEntry>>,
    /// The ceilings on what sessions spend and their artifacts take (FTR-PRICING).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_limits: Option<crate::CostCeilingSettings>,
    /// The shares at which a plan window warns and turns critical (FTR-METER; 80 and 95).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_meter: Option<crate::PlanMeterThresholds>,
    /// Whether the user has completed the first-time setup wizard. Left `None` until completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_completed: Option<bool>,
}

/// How many cards a per-card turn runs at once when neither its step nor the settings say.
pub const DEFAULT_MAX_PARALLEL_CARDS: u32 = 2;
/// The most cards a person may choose to run at once for one session (`Session::max_parallel_cards`).
pub const MAX_CHOSEN_PARALLEL_CARDS: u32 = 8;
/// Silent minutes before a stall warning when the settings do not say.
pub const DEFAULT_STALL_WARN_MINUTES: NonZeroU32 = match NonZeroU32::new(5) {
    Some(n) => n,
    None => NonZeroU32::MIN,
};
/// Silent minutes before a stuck stop when the settings do not say.
pub const DEFAULT_STALL_STOP_MINUTES: NonZeroU32 = match NonZeroU32::new(15) {
    Some(n) => n,
    None => NonZeroU32::MIN,
};

impl AppSettings {
    /// The stall warning threshold in force, with the default applied.
    #[must_use]
    pub fn stall_warn_minutes_or_default(&self) -> NonZeroU32 {
        self.stall_warn_minutes
            .unwrap_or(DEFAULT_STALL_WARN_MINUTES)
    }

    /// The concurrency limits in force, with the defaults applied.
    #[must_use]
    pub fn concurrency_or_default(&self) -> ConcurrencySettings {
        self.concurrency.clone().unwrap_or_default()
    }

    /// The stuck stop threshold in force, with the default applied.
    #[must_use]
    pub fn stall_stop_minutes_or_default(&self) -> NonZeroU32 {
        self.stall_stop_minutes
            .unwrap_or(DEFAULT_STALL_STOP_MINUTES)
    }

    /// The process watch settings in force, with the defaults applied.
    #[must_use]
    pub fn process_watch_or_default(&self) -> ProcessWatchSettings {
        self.process_watch.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stall_minutes_default_to_five_and_fifteen() -> Result<(), serde_json::Error> {
        let cases = [
            ("{}", 5, 15),
            (r#"{"stall_warn_minutes":2,"stall_stop_minutes":30}"#, 2, 30),
        ];
        for (raw, warn, stop) in cases {
            let settings: AppSettings = serde_json::from_str(raw)?;
            assert_eq!(
                settings.stall_warn_minutes_or_default().get(),
                warn,
                "{raw}"
            );
            assert_eq!(
                settings.stall_stop_minutes_or_default().get(),
                stop,
                "{raw}"
            );
        }
        assert!(serde_json::from_str::<AppSettings>(r#"{"stall_stop_minutes":0}"#).is_err());
        Ok(())
    }

    #[test]
    fn process_watch_absent_or_empty_takes_defaults() -> Result<(), serde_json::Error> {
        for raw in ["{}", r#"{"process_watch":{}}"#] {
            let settings: AppSettings = serde_json::from_str(raw)?;
            let pw = settings.process_watch_or_default();
            assert_eq!(
                (pw.poll_secs.get(), pw.min_duration_secs, pw.max_per_run),
                (2, 5, 200),
                "{raw}"
            );
        }
        let custom: AppSettings =
            serde_json::from_str(r#"{"process_watch":{"poll_secs":4,"min_duration_secs":1}}"#)?;
        let pw = custom.process_watch_or_default();
        assert_eq!(
            (pw.poll_secs.get(), pw.min_duration_secs, pw.max_per_run),
            (4, 1, 200)
        );
        assert!(
            serde_json::from_str::<AppSettings>(r#"{"process_watch":{"poll_secs":0}}"#).is_err()
        );
        Ok(())
    }
}
