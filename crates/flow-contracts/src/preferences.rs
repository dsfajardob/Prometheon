//! The user's preferences inside `{data_dir}/settings.json`, a project's overrides of them and
//! the read models of the Settings screen.
//!
//! Configuration only (hard constraints 2 and 8): no field holds a key, a token or a secret. A
//! missing field takes the app default written next to it, so `{}` is a valid value of every
//! preference group. Precedence (app default, user, project, session) is resolved by one pure
//! function in `flow-engine`, never here.

use std::{collections::BTreeMap, num::NonZeroU32, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AppSettings, EffortId, FieldValidationError, HarnessId};

/// How the app names the user. No picture: the avatar is deferred.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UserProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HourCycle {
    #[default]
    H24,
    H12,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DateStyle {
    #[default]
    DayMonthYear,
    MonthDayYear,
    Iso,
}

/// How times and dates are written. 24-hour clock and day-month-year by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LocalePreferences {
    #[serde(default)]
    pub hour_cycle: HourCycle,
    #[serde(default)]
    pub date_style: DateStyle,
}

/// The screen the app opens on. Home by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StartPage {
    #[default]
    Home,
    Flows,
    Builder,
    Agents,
    Library,
    Watch,
    Dashboard,
}

/// The CLI the Builder and a flow without its own choice run on. Ids only: the CLI signs in on
/// its own, the app keeps no credential for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DefaultCli {
    pub harness_id: HarnessId,
    /// A model id of the harness descriptor; the CLI's own default when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DensityPreference {
    #[default]
    Comfortable,
    Compact,
}

/// `system` follows the operating system's reduced-motion request, which is honoured whatever
/// this says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MotionPreference {
    #[default]
    System,
    Reduced,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AppearancePreferences {
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub density: DensityPreference,
    #[serde(default)]
    pub motion: MotionPreference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    NeedsYou,
    SessionEnded,
    QuotaExhausted,
}

/// Desktop notifications. On, for every kind and with sound, by default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NotificationPreferences {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "all_notification_kinds")]
    pub kinds: Vec<NotificationKind>,
    #[serde(default = "default_true")]
    pub sound: bool,
}

fn default_true() -> bool {
    true
}

fn all_notification_kinds() -> Vec<NotificationKind> {
    vec![
        NotificationKind::NeedsYou,
        NotificationKind::SessionEnded,
        NotificationKind::QuotaExhausted,
    ]
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            kinds: all_notification_kinds(),
            sound: true,
        }
    }
}

/// An action whose confirmation the user may turn off: only actions that can be undone
/// (D-069).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmableAction {
    DuplicateFlow,
    DeleteFlow,
    DeleteNodes,
}

/// Every action asks by default; `skip` lists the ones that no longer ask.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConfirmationPreferences {
    #[serde(default)]
    pub skip: Vec<ConfirmableAction>,
}

/// What a project changes of the user's preferences (`ProjectSettings::preferences`), kept in
/// the workspace store.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectPreferenceOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cli: Option<DefaultCli>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_parallel_cards: Option<NonZeroU32>,
}

/// The layer a value in force comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SettingSource {
    AppDefault,
    User,
    Project,
}

/// The preferences in force for the user, or for one project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EffectivePreferences {
    /// Every preference filled, the app default where no layer sets it.
    pub settings: AppSettings,
    /// The layer of each value, keyed by dotted setting path (`appearance.theme`).
    pub sources: BTreeMap<String, SettingSource>,
    pub default_cli: DefaultCliResolution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DefaultCliStatus {
    /// The chosen CLI is installed and offers the chosen model.
    Ready,
    /// No CLI is chosen; an installed one is used.
    NotSet,
    /// The chosen CLI is not installed.
    NotInstalled,
    /// The chosen CLI no longer offers the chosen model.
    ModelUnavailable,
    /// No CLI is installed at all.
    NoneInstalled,
}

/// Which CLI the Builder and a flow without its own choice run on, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DefaultCliResolution {
    /// What the user or the project chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<DefaultCli>,
    /// What runs; `None` when nothing can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective: Option<DefaultCli>,
    pub status: DefaultCliStatus,
    pub source: SettingSource,
    pub can_run_builder: bool,
}

/// The file `Export settings` writes and `Import settings` reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingsExportFile {
    pub schema_version: u32,
    pub kind: String,
    #[specta(type = specta_typescript::Number)]
    pub exported_at_utc_ms: i64,
    pub settings: AppSettings,
}

/// What an import would do, by dotted setting path, before anything is written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingsImportPreview {
    pub changed: Vec<String>,
    pub unchanged: Vec<String>,
    pub refused: Vec<FieldValidationError>,
}

/// Where the app keeps its settings, for the Data and storage section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingsStorageInfo {
    pub data_dir: PathBuf,
    pub settings_file: PathBuf,
    pub daemon_version: String,
    pub known_workspace_count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_groups_load_from_empty_objects_with_app_defaults() -> Result<(), serde_json::Error>
    {
        let notifications: NotificationPreferences = serde_json::from_str("{}")?;
        assert_eq!(notifications, NotificationPreferences::default());
        assert!(notifications.sound && notifications.enabled);
        assert_eq!(notifications.kinds.len(), 3);
        let appearance: AppearancePreferences = serde_json::from_str("{}")?;
        assert_eq!(appearance.theme, ThemePreference::System);
        let locale: LocalePreferences = serde_json::from_str("{}")?;
        assert_eq!(locale, LocalePreferences::default());
        let confirmations: ConfirmationPreferences = serde_json::from_str("{}")?;
        assert!(confirmations.skip.is_empty());
        Ok(())
    }

    #[test]
    fn preference_values_are_snake_case_on_the_wire() -> Result<(), serde_json::Error> {
        let cases = [
            (serde_json::to_value(HourCycle::H12)?, "h12"),
            (
                serde_json::to_value(DateStyle::DayMonthYear)?,
                "day_month_year",
            ),
            (serde_json::to_value(StartPage::Dashboard)?, "dashboard"),
            (
                serde_json::to_value(NotificationKind::QuotaExhausted)?,
                "quota_exhausted",
            ),
            (
                serde_json::to_value(ConfirmableAction::DeleteNodes)?,
                "delete_nodes",
            ),
            (
                serde_json::to_value(SettingSource::AppDefault)?,
                "app_default",
            ),
            (
                serde_json::to_value(DefaultCliStatus::ModelUnavailable)?,
                "model_unavailable",
            ),
        ];
        for (value, expected) in cases {
            assert_eq!(value, serde_json::Value::from(expected));
        }
        Ok(())
    }
}
