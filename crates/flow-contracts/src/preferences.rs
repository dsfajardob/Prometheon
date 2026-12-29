//! The user's preferences inside `{data_dir}/settings.json`, a project's overrides of them and
//! the read models of the Settings screen.
//!
//! Configuration only (hard constraints 2 and 8): no field holds a key, a token or a secret.
//! Every stored field is optional, so `{}` is a valid value of every preference group, and the
//! app defaults live in one place, [`preference_app_defaults`]. Precedence (app default, user,
//! project, session) is resolved by one pure function in `flow-engine`, never here.

use std::{collections::BTreeMap, num::NonZeroU32, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AppSettings, DEFAULT_KEPT_ROUNDS, EffortId, FieldValidationError, HarnessId, LanguageTag,
    ThemePackId, YoloConfig,
    session_runtime::{AfterRestartPolicy, ConcurrencySettings},
    settings::{
        DEFAULT_MAX_PARALLEL_CARDS, DEFAULT_STALL_STOP_MINUTES, DEFAULT_STALL_WARN_MINUTES,
    },
};

/// How the app names the user. No picture: the avatar is deferred.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UserProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// `system` follows the operating system's or the browser's locale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HourCycle {
    System,
    H24,
    H12,
}

/// `system` follows the operating system's or the browser's locale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DateStyle {
    System,
    DayMonthYear,
    MonthDayYear,
    Iso,
}

/// How times and dates are written, and the language the app speaks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LocalePreferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hour_cycle: Option<HourCycle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_style: Option<DateStyle>,
    /// The language of the app's own words, as a tag (D-092): `en` for the built-in English,
    /// else the tag of an installed language pack (`es`, `pt-BR`). Wire messages stay coded
    /// English. Missing follows the browser's language (D-068).
    ///
    /// Any tag of the accepted shape is saved (`flow_engine::is_safe_language_tag`); another
    /// value is refused naming `locale.language`. A tag whose pack is not installed, or cannot
    /// be used by this core, shows English and the setting is kept, so installing the pack
    /// later brings the language back. Files written while the choice was the closed pair
    /// `"en"` and `"es"` read unchanged: both are tags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<LanguageTag>,
}

/// The screen the app opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StartPage {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    Light,
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DensityPreference {
    Comfortable,
    Compact,
}

/// `system` follows the operating system's reduced-motion request, which is honoured whatever
/// this says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MotionPreference {
    System,
    Reduced,
}

/// How much of a theme's effects the app draws: blur, glow, a drifting backdrop, sprites and
/// animation. `auto` draws them all unless the system asks for less motion or transparency, or
/// the app measured that this computer draws them too slowly. The safe theme is always
/// `reduced`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EffectsPreference {
    Auto,
    Full,
    Reduced,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AppearancePreferences {
    /// The mode: light, dark or the system's. A theme pack with one mode decides the mode while
    /// it is active and leaves this alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<ThemePreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<DensityPreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<MotionPreference>,
    /// The theme pack the app wears (D-102), or `base` for the built-in look. While it was
    /// never set, the app wears the configured default pack if that one is installed and
    /// usable, else the built-in look (D-108).
    ///
    /// An id whose pack is not installed, or cannot be used by this core, shows the built-in
    /// look and the setting is kept, so installing the pack later brings the theme back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_pack: Option<ThemePackId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<EffectsPreference>,
    /// The developer switch for raw theme CSS (D-104). Off when missing. On, a pack's raw CSS
    /// is still unused until the user confirms that pack version's raw CSS notice; turning it
    /// off drops raw CSS from every pack at once.
    ///
    /// It is turned on in Settings, behind its warning, and never by a file: where it is off,
    /// an imported settings file that holds `true` is applied without it, and the import says
    /// so. A file may turn it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_theme_css: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    NeedsYou,
    SessionEnded,
    QuotaExhausted,
}

/// Desktop notifications.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NotificationPreferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<NotificationKind>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<bool>,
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

/// Every action asks unless `skip` names it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConfirmationPreferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<Vec<ConfirmableAction>>,
}

/// The app default of every setting, each leaf filled: the bottom layer the resolver starts
/// from. A stored group keeps unset fields absent, so a value's source is told per dotted path.
///
/// Left unset because no app default exists: `profile.display_name`, `locale.language` (the
/// browser's language is used), `appearance.theme_pack` (the configured default pack is used
/// when it is installed), `default_cli` (no CLI is chosen until the user or a project chooses
/// one), `setup_completed` (unset until the first-time setup wizard finishes), and the user's own
/// folders, address, command and orchestrator (`workspace_root`, `skill_library_path`,
/// `local_model_server_url`, `legacy_code_check_command`, `default_orchestrator_harness`).
#[must_use]
pub fn preference_app_defaults() -> AppSettings {
    AppSettings {
        default_max_parallel_cards: NonZeroU32::new(DEFAULT_MAX_PARALLEL_CARDS),
        stall_warn_minutes: Some(DEFAULT_STALL_WARN_MINUTES),
        stall_stop_minutes: Some(DEFAULT_STALL_STOP_MINUTES),
        after_restart: Some(AfterRestartPolicy::default()),
        concurrency: Some(ConcurrencySettings::default()),
        keep_awake_while_running: Some(false),
        locale: Some(LocalePreferences {
            hour_cycle: Some(HourCycle::System),
            date_style: Some(DateStyle::System),
            language: None,
        }),
        start_page: Some(StartPage::Home),
        default_yolo: Some(YoloConfig {
            auto_resolve_gates: Some(Vec::new()),
            auto_answer_questions: Some(false),
        }),
        appearance: Some(AppearancePreferences {
            theme: Some(ThemePreference::Light),
            density: Some(DensityPreference::Comfortable),
            motion: Some(MotionPreference::System),
            theme_pack: None,
            effects: Some(EffectsPreference::Auto),
            raw_theme_css: Some(false),
        }),
        // Desktop notifications start off: turning them on asks the browser's permission once.
        // The sound plays by default once they are on (D-090).
        notifications: Some(NotificationPreferences {
            enabled: Some(false),
            kinds: Some(vec![
                NotificationKind::NeedsYou,
                NotificationKind::SessionEnded,
                NotificationKind::QuotaExhausted,
            ]),
            sound: Some(true),
        }),
        confirmations: Some(ConfirmationPreferences {
            skip: Some(Vec::new()),
        }),
        kept_rounds: NonZeroU32::new(DEFAULT_KEPT_ROUNDS),
        ..AppSettings::default()
    }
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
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
    fn stored_groups_keep_unset_fields_absent_and_app_defaults_fill_them()
    -> Result<(), serde_json::Error> {
        let stored: AppSettings = serde_json::from_str(
            r#"{"appearance":{"theme":"dark"},"notifications":{},"locale":{},"confirmations":{}}"#,
        )?;
        assert_eq!(
            serde_json::to_value(&stored)?,
            serde_json::json!({"appearance":{"theme":"dark"},"notifications":{},"locale":{},"confirmations":{}})
        );
        let defaults = preference_app_defaults();
        let theme = defaults.appearance.and_then(|a| a.theme);
        assert_eq!(theme, Some(ThemePreference::Light));
        let notifications = defaults.notifications.unwrap_or_default();
        assert_eq!(notifications.sound, Some(true));
        assert_eq!(notifications.enabled, Some(false));
        assert_eq!(notifications.kinds.map(|k| k.len()), Some(3));
        let locale = defaults.locale.unwrap_or_default();
        assert_eq!(locale.hour_cycle, Some(HourCycle::System));
        assert_eq!(locale.date_style, Some(DateStyle::System));
        assert_eq!(defaults.default_cli, None);
        Ok(())
    }

    fn leaf_paths(prefix: &str, value: &serde_json::Value, out: &mut Vec<String>) {
        match value.as_object() {
            Some(obj) if !obj.is_empty() => {
                for (key, child) in obj {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    leaf_paths(&path, child, out);
                }
            }
            _ => out.push(prefix.to_owned()),
        }
    }

    #[test]
    fn app_defaults_set_every_leaf_but_those_without_a_default() -> Result<(), serde_json::Error> {
        let mut leaves = Vec::new();
        leaf_paths(
            "",
            &serde_json::to_value(preference_app_defaults())?,
            &mut leaves,
        );
        leaves.sort();
        let mut expected = vec![
            "after_restart",
            "appearance.density",
            "appearance.effects",
            "appearance.motion",
            "appearance.raw_theme_css",
            "appearance.theme",
            "concurrency.global_max_workers",
            "concurrency.local_model_max_workers",
            "concurrency.per_harness_caps",
            "confirmations.skip",
            "default_max_parallel_cards",
            "default_yolo.auto_answer_questions",
            "default_yolo.auto_resolve_gates",
            "keep_awake_while_running",
            "kept_rounds",
            "locale.date_style",
            "locale.hour_cycle",
            "notifications.enabled",
            "notifications.kinds",
            "notifications.sound",
            "stall_stop_minutes",
            "stall_warn_minutes",
            "start_page",
        ];
        expected.sort_unstable();
        assert_eq!(leaves, expected);
        Ok(())
    }

    #[test]
    fn preference_values_are_snake_case_on_the_wire() -> Result<(), serde_json::Error> {
        let cases = [
            (serde_json::to_value(HourCycle::H12)?, "h12"),
            (serde_json::to_value(HourCycle::System)?, "system"),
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
