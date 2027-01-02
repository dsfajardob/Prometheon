//! The preferences in force and the rule every preference write passes (D-066).
//!
//! Pure: layers are plain data, and the descriptors and installed ids come from the caller.
//! Layer order is app default, user, project; a project only sets what
//! `ProjectPreferenceOverrides` holds (`default_cli`, `default_max_parallel_cards`).

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AppSettings, DefaultCli, EffectivePreferences, FieldValidationError, HarnessDescriptor,
    HarnessId, ProjectPreferenceOverrides, SettingSource, preference_app_defaults,
};
use serde_json::{Map, Value};

use crate::default_cli::resolve_default_cli;

/// The longest display name, in characters.
pub const MAX_DISPLAY_NAME_CHARS: usize = 80;

/// Fills every preference from the most specific layer that sets it, with the layer of each
/// value by dotted path. A nested group is resolved per field; a list, a map or `default_cli`
/// is one value. The legacy `default_orchestrator_harness` stands for a user `default_cli`
/// that is not set.
#[must_use]
pub fn resolve_preferences(
    user: &AppSettings,
    project: Option<&ProjectPreferenceOverrides>,
    descriptors: &[HarnessDescriptor],
    installed: &[HarnessId],
) -> EffectivePreferences {
    let mut user = user.clone();
    if user.default_cli.is_none() {
        user.default_cli = user
            .default_orchestrator_harness
            .clone()
            .map(|harness_id| DefaultCli {
                harness_id,
                model: None,
                effort: None,
            });
    }
    let defaults = preference_app_defaults();
    let mut merged = to_object(&defaults);
    // Leaves with no app default, so they get a path and a source.
    merged.insert("default_cli".to_owned(), Value::Null);
    merged.insert(
        "profile".to_owned(),
        Value::Object(Map::from_iter([("display_name".to_owned(), Value::Null)])),
    );
    let mut sources = BTreeMap::new();
    record_leaves("", &merged, SettingSource::AppDefault, &mut sources);
    let user_layer = to_object(&user);
    let project_layer = project.map_or_default(to_object);
    merge_layer(
        "",
        &mut merged,
        &user_layer,
        SettingSource::User,
        &mut sources,
    );
    merge_layer(
        "",
        &mut merged,
        &project_layer,
        SettingSource::Project,
        &mut sources,
    );
    // Every layer is a serialized `AppSettings` (or a subset of its fields), so this cannot fail.
    let settings: AppSettings = serde_json::from_value(Value::Object(merged)).unwrap_or(defaults);
    let cli_source = sources
        .get("default_cli")
        .copied()
        .unwrap_or(SettingSource::AppDefault);
    let default_cli = resolve_default_cli(
        settings.default_cli.as_ref(),
        cli_source,
        descriptors,
        installed,
    );
    EffectivePreferences {
        settings,
        sources,
        default_cli,
    }
}

fn to_object(value: &impl serde::Serialize) -> Map<String, Value> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => map,
        Ok(_) | Err(_) => Map::new(),
    }
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

/// A non-empty object is a group of settings; anything else is one value.
fn is_group(value: &Value) -> bool {
    value.as_object().is_some_and(|map| !map.is_empty())
}

fn record_leaves(
    prefix: &str,
    map: &Map<String, Value>,
    source: SettingSource,
    sources: &mut BTreeMap<String, SettingSource>,
) {
    for (key, value) in map {
        let path = join(prefix, key);
        match value.as_object() {
            Some(group) if is_group(value) => record_leaves(&path, group, source, sources),
            Some(_) | None => {
                sources.insert(path, source);
            }
        }
    }
}

fn merge_layer(
    prefix: &str,
    base: &mut Map<String, Value>,
    layer: &Map<String, Value>,
    source: SettingSource,
    sources: &mut BTreeMap<String, SettingSource>,
) {
    for (key, value) in layer {
        if value.is_null() {
            continue;
        }
        let path = join(prefix, key);
        match (base.get_mut(key), value.as_object()) {
            // A path already recorded is one value, even when it holds an object
            // (`default_cli`); every other object in the merged tree is a group.
            (Some(Value::Object(group)), Some(fields)) if !sources.contains_key(&path) => {
                merge_layer(&path, group, fields, source, sources);
            }
            _ => {
                base.insert(key.clone(), value.clone());
                sources.insert(path, source);
            }
        }
    }
}

/// Refuses a preference write, naming each field. Only the registry is consulted: whether a
/// CLI is installed is never a reason to refuse. A project's overrides are checked by passing
/// them as the matching fields of an `AppSettings`.
#[must_use]
pub fn validate_preferences(
    settings: &AppSettings,
    descriptors: &[HarnessDescriptor],
) -> Vec<FieldValidationError> {
    let mut errors = Vec::new();
    let mut refuse = |field: &str, code: &str, message: String| {
        errors.push(FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        });
    };
    if let Some(name) = settings
        .profile
        .as_ref()
        .and_then(|p| p.display_name.as_ref())
    {
        if name.chars().count() > MAX_DISPLAY_NAME_CHARS {
            refuse(
                "profile.display_name",
                "too_long",
                format!("A display name has at most {MAX_DISPLAY_NAME_CHARS} characters"),
            );
        }
        if name.chars().any(char::is_control) {
            refuse(
                "profile.display_name",
                "control_characters",
                "A display name cannot hold control characters".to_owned(),
            );
        }
    }
    if let Some(cli) = &settings.default_cli {
        if !descriptors.iter().any(|d| d.harness_id == cli.harness_id) {
            refuse(
                "default_cli.harness_id",
                "unknown_harness",
                format!("No CLI named '{}' is known", cli.harness_id),
            );
        }
        let ids = [
            ("default_cli.model", cli.model.as_deref()),
            (
                "default_cli.effort",
                cli.effort.as_ref().map(flow_contracts::EffortId::as_str),
            ),
        ];
        for (field, id) in ids {
            if id.is_some_and(|id| id.starts_with('-') || id.chars().any(char::is_whitespace)) {
                refuse(
                    field,
                    "unsafe_cli_value",
                    "An id cannot start with '-' or contain whitespace".to_owned(),
                );
            }
        }
    }
    if let Some(kinds) = settings
        .notifications
        .as_ref()
        .and_then(|n| n.kinds.as_ref())
        && has_repeat(kinds)
    {
        refuse(
            "notifications.kinds",
            "duplicate",
            "A notification kind is listed twice".to_owned(),
        );
    }
    if let Some(skip) = settings
        .confirmations
        .as_ref()
        .and_then(|c| c.skip.as_ref())
        && has_repeat(skip)
    {
        refuse(
            "confirmations.skip",
            "duplicate",
            "A confirmation is listed twice".to_owned(),
        );
    }
    errors
}

fn has_repeat<T: Ord>(items: &[T]) -> bool {
    items.iter().collect::<BTreeSet<_>>().len() != items.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_cli::tests::descriptor;
    use flow_contracts::{
        AppearancePreferences, ConfirmableAction, ConfirmationPreferences, DefaultCliStatus,
        NotificationKind, NotificationPreferences, ThemePreference, UserProfile,
    };
    use std::num::NonZeroU32;

    fn cli(harness: &str) -> DefaultCli {
        DefaultCli {
            harness_id: harness.into(),
            model: None,
            effort: None,
        }
    }

    #[test]
    fn most_specific_layer_wins_per_path() {
        let user = AppSettings {
            appearance: Some(AppearancePreferences {
                theme: Some(ThemePreference::Dark),
                ..AppearancePreferences::default()
            }),
            default_cli: Some(cli("a")),
            default_max_parallel_cards: NonZeroU32::new(5),
            ..AppSettings::default()
        };
        let project = ProjectPreferenceOverrides {
            default_cli: Some(cli("b")),
            default_max_parallel_cards: None,
        };
        let descriptors = [descriptor("a", true), descriptor("b", true)];
        let installed = ["a".into(), "b".into()];
        let user_only = resolve_preferences(&user, None, &descriptors, &installed);
        let with_project = resolve_preferences(&user, Some(&project), &descriptors, &installed);
        let defaults = resolve_preferences(&AppSettings::default(), None, &descriptors, &installed);
        let cases = [
            (&defaults, "appearance.theme", SettingSource::AppDefault),
            (&defaults, "default_cli", SettingSource::AppDefault),
            (&defaults, "profile.display_name", SettingSource::AppDefault),
            (&user_only, "appearance.theme", SettingSource::User),
            (&user_only, "appearance.density", SettingSource::AppDefault),
            (&user_only, "default_cli", SettingSource::User),
            (&with_project, "default_cli", SettingSource::Project),
            (
                &with_project,
                "default_max_parallel_cards",
                SettingSource::User,
            ),
        ];
        for (effective, path, source) in cases {
            assert_eq!(effective.sources.get(path), Some(&source), "{path}");
        }
        let app_defaults = AppSettings {
            profile: Some(UserProfile::default()),
            ..preference_app_defaults()
        };
        assert_eq!(defaults.settings, app_defaults);
        let theme = with_project.settings.appearance.and_then(|a| a.theme);
        assert_eq!(theme, Some(ThemePreference::Dark));
        assert_eq!(
            with_project.settings.default_max_parallel_cards,
            NonZeroU32::new(5)
        );
        assert_eq!(with_project.default_cli.chosen, Some(cli("b")));
        assert_eq!(with_project.default_cli.source, SettingSource::Project);
        assert_eq!(with_project.default_cli.status, DefaultCliStatus::Ready);
    }

    #[test]
    fn a_project_cli_never_takes_the_users_model_or_effort() {
        let user = AppSettings {
            default_cli: Some(DefaultCli {
                harness_id: "a".into(),
                model: Some("a-model".to_owned()),
                effort: Some("high".into()),
            }),
            ..AppSettings::default()
        };
        let project = ProjectPreferenceOverrides {
            default_cli: Some(cli("b")),
            default_max_parallel_cards: None,
        };
        let descriptors = [descriptor("a", true), descriptor("b", true)];
        let installed = ["a".into(), "b".into()];
        let effective = resolve_preferences(&user, Some(&project), &descriptors, &installed);
        assert_eq!(effective.settings.default_cli, Some(cli("b")));
        // What runs is the project's CLI on its own default model, never the user's.
        let runs = effective.default_cli.effective;
        assert_eq!(
            runs.as_ref().map(|c| c.harness_id.clone()),
            Some("b".into())
        );
        assert_eq!(
            runs.as_ref().and_then(|c| c.model.as_deref()),
            Some("m-default")
        );
        assert_eq!(runs.and_then(|c| c.effort), None);
    }

    #[test]
    fn legacy_orchestrator_harness_is_a_user_default_cli() {
        let cases = [(None, Some(cli("a"))), (Some(cli("b")), Some(cli("b")))];
        for (stored, expected) in cases {
            let user = AppSettings {
                default_orchestrator_harness: Some("a".into()),
                default_cli: stored,
                ..AppSettings::default()
            };
            let effective = resolve_preferences(&user, None, &[descriptor("a", true)], &[]);
            assert_eq!(effective.settings.default_cli, expected);
            assert_eq!(effective.default_cli.source, SettingSource::User);
        }
    }

    #[test]
    fn validation_names_each_refused_field() {
        let descriptors = [descriptor("a", true)];
        let with_cli = |harness: &str, model: &str, effort: &str| AppSettings {
            default_cli: Some(DefaultCli {
                harness_id: harness.into(),
                model: Some(model.to_owned()),
                effort: Some(effort.into()),
            }),
            ..AppSettings::default()
        };
        let named = |name: String| AppSettings {
            profile: Some(UserProfile {
                display_name: Some(name),
            }),
            ..AppSettings::default()
        };
        let cases = [
            (named("Ada".to_owned()), vec![]),
            (named("x".repeat(81)), vec!["profile.display_name"]),
            (named("A\nB".to_owned()), vec!["profile.display_name"]),
            (with_cli("a", "gone-model", "high"), vec![]),
            (with_cli("z", "m", "high"), vec!["default_cli.harness_id"]),
            (with_cli("a", "--yolo", "high"), vec!["default_cli.model"]),
            (with_cli("a", "m", "very high"), vec!["default_cli.effort"]),
            (
                AppSettings {
                    notifications: Some(NotificationPreferences {
                        kinds: Some(vec![NotificationKind::NeedsYou, NotificationKind::NeedsYou]),
                        ..NotificationPreferences::default()
                    }),
                    confirmations: Some(ConfirmationPreferences {
                        skip: Some(vec![
                            ConfirmableAction::DeleteFlow,
                            ConfirmableAction::DeleteFlow,
                        ]),
                    }),
                    ..AppSettings::default()
                },
                vec!["notifications.kinds", "confirmations.skip"],
            ),
        ];
        for (settings, fields) in cases {
            let got: Vec<_> = validate_preferences(&settings, &descriptors)
                .into_iter()
                .map(|e| e.field)
                .collect();
            assert_eq!(got, fields, "{settings:?}");
        }
    }
}
