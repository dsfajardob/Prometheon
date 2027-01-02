//! Pure plugin enablement and settings across layers (PLUGON-01, D-076, HC7).
//!
//! Fail closed: a plugin is on for a run only when its record and manifest agree, it is
//! compatible, it is approved for its CURRENT review hash, and a layer turns it on. The layers
//! apply from the broadest to the narrowest (app, project, agent, flow node, session) and the
//! narrowest layer that speaks decides. Installed plugins are off until a layer turns them on.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentOverride, Blake3Hash, EffectivePlugin, InstalledPluginRecord, OverrideLayer,
    PluginAgentSwitchDef, PluginAgentSwitchValues, PluginApproval, PluginCompatibility, PluginId,
    PluginLayer, PluginOverride, PluginRunKind, PluginSettingField, PluginSettingFieldType,
    PluginSettingScope, ProjectSettingsFile, PrometheonPluginManifest, UnknownKeys,
};
use serde_json::Value;

/// One layer's changes, by plugin id.
pub type PluginOverrides = BTreeMap<PluginId, PluginOverride>;

/// An installed plugin with what the daemon read about it.
#[derive(Clone, Copy, Debug)]
pub struct InstalledPluginInput<'a> {
    pub record: &'a InstalledPluginRecord,
    pub manifest: &'a PrometheonPluginManifest,
    pub compatibility: &'a PluginCompatibility,
    /// Hash of the trust review of the plugin's files as they are now.
    pub review_hash: &'a Blake3Hash,
    /// The files are the pinned ones (the plugin list shows it Off or On): a plugin whose files
    /// changed since approval is never effective.
    pub pin_matches: bool,
}

/// Every layer that can turn a plugin on or off or change its settings. User layers (app,
/// project, `agent`, session) are the user's own choices; definition layers (`agent_file`,
/// `flow_node`) come from agent and flow files, which may be imported.
#[derive(Clone, Copy, Debug)]
pub struct PluginLayerInputs<'a> {
    /// App settings by plugin id (`LibrarySourcesConfigFile::plugin_settings`).
    pub app_settings: &'a BTreeMap<String, Value>,
    /// The project's settings file. Its legacy `plugin_settings` still apply; its legacy
    /// `enabled_plugins` never turn a plugin on (the plugin must be approved and turned on again).
    pub project: &'a ProjectSettingsFile,
    /// The agent file's `plugins` (a definition layer).
    pub agent_file: Option<&'a PluginOverrides>,
    /// The project's change to every agent and then to this agent (a user layer).
    pub agent: Option<&'a PluginOverrides>,
    /// The flow node's `plugins` (a definition layer).
    pub flow_node: Option<&'a PluginOverrides>,
    pub session: Option<&'a PluginOverrides>,
}

struct Layer<'a> {
    layer: PluginLayer,
    scope: PluginSettingScope,
    enabled: Option<bool>,
    settings: Vec<(&'a String, &'a Value)>,
    switches: Vec<(&'a String, bool)>,
}

/// Returns `true` when `overrides` changes plugin enablement, settings, or context providers
/// (anything other than agent switches alone).
#[must_use]
pub fn has_non_switch_plugin_changes(overrides: Option<&PluginOverrides>) -> bool {
    overrides.into_iter().flatten().any(|(_, ov)| {
        ov.enabled.is_some()
            || ov.settings.as_ref().is_some_and(|s| !s.is_empty())
            || ov.context_providers.as_ref().is_some_and(|p| !p.is_empty())
    })
}

fn is_eligible(p: &InstalledPluginInput<'_>) -> bool {
    let approved = matches!(
        &p.record.approval,
        PluginApproval::Approved { review_hash, .. } if review_hash == p.review_hash
    );
    approved
        && p.pin_matches
        && matches!(p.compatibility, PluginCompatibility::Compatible)
        && p.record.plugin_id.as_str() == p.manifest.plugin_id
}

/// The layers for one plugin, from the broadest to the narrowest. Unless `definitions_approved`,
/// a definition layer may turn a plugin off but never on.
fn layers_for<'a>(
    id: &PluginId,
    app_on: bool,
    l: &PluginLayerInputs<'a>,
    definitions_approved: bool,
) -> [Layer<'a>; 6] {
    let entries = |v: Option<&'a Value>| -> Vec<(&'a String, &'a Value)> {
        v.and_then(Value::as_object).into_iter().flatten().collect()
    };
    let pick = |m: Option<&'a PluginOverrides>| m.and_then(|m| m.get(id));
    let of = |o: Option<&'a PluginOverride>| -> Vec<(&'a String, &'a Value)> {
        o.and_then(|o| o.settings.as_ref())
            .into_iter()
            .flatten()
            .collect()
    };
    let switches_of = |o: Option<&'a PluginOverride>| -> Vec<(&'a String, bool)> {
        o.and_then(|o| o.switches.as_ref())
            .into_iter()
            .flat_map(|s| s.0.iter().map(|(k, v)| (k, *v)))
            .collect()
    };
    let narrow = |layer, o: Option<&'a PluginOverride>, definition: bool| Layer {
        layer,
        scope: PluginSettingScope::Agent,
        enabled: (o.and_then(|o| o.enabled))
            .filter(|on| !on || !definition || definitions_approved),
        settings: of(o),
        switches: switches_of(o),
    };
    let project = pick(l.project.plugins.as_ref());
    let mut project_settings = entries(l.project.plugin_settings.get(id.as_str()));
    project_settings.extend(of(project));
    [
        Layer {
            layer: PluginLayer::App,
            scope: PluginSettingScope::App,
            enabled: app_on.then_some(true),
            settings: entries(l.app_settings.get(id.as_str())),
            switches: Vec::new(),
        },
        Layer {
            layer: PluginLayer::Project,
            scope: PluginSettingScope::Project,
            enabled: project.and_then(|o| o.enabled),
            settings: project_settings,
            switches: switches_of(project),
        },
        narrow(PluginLayer::Agent, pick(l.agent_file), true),
        narrow(PluginLayer::Agent, pick(l.agent), false),
        narrow(PluginLayer::FlowNode, pick(l.flow_node), true),
        narrow(PluginLayer::Session, pick(l.session), false),
    ]
}

fn is_valid(f: &PluginSettingField, v: &Value) -> bool {
    let bound = |b: Option<&serde_json::Number>| b.and_then(serde_json::Number::as_f64);
    let in_range = |n: f64| {
        bound(f.min.as_ref()).is_none_or(|m| n >= m) && bound(f.max.as_ref()).is_none_or(|m| n <= m)
    };
    match f.field_type {
        PluginSettingFieldType::String => v.is_string(),
        PluginSettingFieldType::Boolean => v.is_boolean(),
        PluginSettingFieldType::Integer => {
            (v.is_i64() || v.is_u64()) && v.as_f64().is_some_and(in_range)
        }
        PluginSettingFieldType::Number => v.as_f64().is_some_and(in_range),
        PluginSettingFieldType::Enum => v
            .as_str()
            .is_some_and(|s| f.options.as_ref().is_some_and(|o| o.iter().any(|x| x == s))),
    }
}

/// The keys of `settings` a layer of `scope` may not save: unknown, out of the field's scopes, or
/// not of the field's type or range.
#[must_use]
pub fn invalid_plugin_settings(
    schema: &[PluginSettingField],
    scope: PluginSettingScope,
    settings: &BTreeMap<String, Value>,
) -> Vec<String> {
    let fits = |k: &String, v: &Value| {
        schema.iter().any(|f| {
            &f.key == k && f.scopes.as_ref().is_none_or(|s| s.contains(&scope)) && is_valid(f, v)
        })
    };
    (settings.iter().filter(|(k, v)| !fits(k, v)))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Merges settings key by key; returns the settings, the defaulted or dropped keys (unknown,
/// out of scope or invalid) and the permission keys forced to their safe value.
fn resolve_settings(
    schema: &[PluginSettingField],
    stack: &[Layer<'_>],
    force_safe: bool,
) -> (BTreeMap<String, Value>, Vec<String>, Vec<String>) {
    let mut chosen: BTreeMap<&str, &Value> = BTreeMap::new();
    let mut defaulted: BTreeSet<&str> = BTreeSet::new();
    for layer in stack {
        for &(key, value) in &layer.settings {
            match schema.iter().find(|f| &f.key == key) {
                Some(f) if f.scopes.as_ref().is_none_or(|s| s.contains(&layer.scope)) => {
                    chosen.insert(f.key.as_str(), value);
                }
                // Out of the field's scopes, or not in the schema: dropped and reported.
                Some(_) | None => {
                    defaulted.insert(key.as_str());
                }
            }
        }
    }
    let (mut settings, mut forced) = (BTreeMap::new(), Vec::new());
    for f in schema {
        let value = if f.permission && force_safe {
            forced.push(f.key.clone());
            None
        } else {
            let set = chosen.get(f.key.as_str()).filter(|v| is_valid(f, v));
            if set.is_none() {
                defaulted.insert(f.key.as_str());
            }
            set.map(|v| (*v).clone())
        };
        if let Some(v) = value.or_else(|| f.default_value.clone()) {
            settings.insert(f.key.clone(), v);
        }
    }
    (
        settings,
        defaulted.into_iter().map(str::to_owned).collect(),
        forced,
    )
}

fn resolve_layer_switches(
    declared: &[PluginAgentSwitchDef],
    stack: &[Layer<'_>],
    force_safe: bool,
) -> (BTreeMap<String, bool>, Vec<String>) {
    let mut switches = BTreeMap::new();
    let mut forced = Vec::new();
    for def in declared {
        let mut val = def.default_on;
        for layer in stack {
            for &(key, value) in &layer.switches {
                if key == &def.id {
                    val = value;
                }
            }
        }
        if def.writes && force_safe {
            val = false;
            forced.push(def.id.clone());
        }
        switches.insert(def.id.clone(), val);
    }
    (switches, forced)
}

/// One [`EffectivePlugin`] per installed plugin. Settings resolve for every plugin (screens show
/// them), but only an `enabled` entry may add anything to a run. Permission settings take their
/// safe default on consult and trial runs and when `definitions_approved` is false (an imported
/// agent or flow the user has not approved yet); then an agent file or flow node may also turn
/// a plugin off or change its other settings, but never turn on one no user layer turned on. A
/// permission setting with no safe value
/// (`default_value`) cannot be forced safe, so whenever forcing applies the plugin is off with no
/// deciding layer, and that key is listed in `forced_safe_keys` but absent from `settings`.
#[must_use]
pub fn resolve_effective_plugins(
    installed: &[InstalledPluginInput<'_>],
    layers: &PluginLayerInputs<'_>,
    kind: PluginRunKind,
    definitions_approved: bool,
) -> Vec<EffectivePlugin> {
    let force_safe = kind != PluginRunKind::Work || !definitions_approved;
    installed
        .iter()
        .map(|p| {
            let id = &p.record.plugin_id;
            let stack = layers_for(id, p.record.app_enabled, layers, definitions_approved);
            let decided = stack
                .iter()
                .rev()
                .find_map(|l| l.enabled.map(|on| (l.layer, on)));
            let schema = &p.manifest.settings_schema;
            let unsafe_permission =
                force_safe && (schema.iter()).any(|f| f.permission && f.default_value.is_none());
            let decided = decided.filter(|_| is_eligible(p) && !unsafe_permission);
            let (settings, defaulted_keys, forced_safe_keys) =
                resolve_settings(schema, &stack, force_safe);
            let declared = p
                .manifest
                .contributes
                .as_ref()
                .map_or(&[][..], |c| c.agent_switches.as_slice());
            let (switches, forced_safe_switches) =
                resolve_layer_switches(declared, &stack, force_safe);
            EffectivePlugin {
                plugin_id: id.clone(),
                enabled: decided.is_some_and(|(_, on)| on),
                deciding_layer: decided.map(|(layer, _)| layer),
                settings,
                defaulted_keys,
                forced_safe_keys,
                switches,
                forced_safe_switches,
            }
        })
        .collect()
}

/// One plugin's resolved agent switches (`contributes.agent_switches`), with the narrowest
/// [`OverrideLayer`] that set each (`None` when defaulted or forced off).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedPluginSwitches {
    pub values: BTreeMap<String, bool>,
    pub layers: BTreeMap<String, Option<OverrideLayer>>,
    pub forced_off: Vec<String>,
}

/// Folds [`AgentOverride`] layers in canonical [`OverrideLayer`] specificity order (`Agent` ->
/// `FlowNode` -> `ProjectAllAgents` -> `Project` -> `Session`) for one plugin's declared
/// `agent_switches`.
///
/// Each layer reads `ov.plugins[plugin_id].switches[switch.id]` first, falling back to a legacy
/// top-level boolean in `ov.legacy_fields[switch.id]` so older agent, override and flow files
/// keep working without naming any plugin's switch in core. Every switch with `writes: true` is
/// forced to `false` on `Consult` and `Trial` runs (including plugin-started batch runs) and on
/// unapproved imported steps (`unapproved_writes`), whatever the layers say.
#[must_use]
pub fn resolve_plugin_switches(
    plugin_id: &PluginId,
    declared: &[PluginAgentSwitchDef],
    layers: &[(OverrideLayer, &AgentOverride)],
    kind: PluginRunKind,
    unapproved_writes: bool,
) -> ResolvedPluginSwitches {
    if declared.is_empty() {
        return ResolvedPluginSwitches::default();
    }
    let mut sorted: Vec<(OverrideLayer, &AgentOverride)> = layers.to_vec();
    sorted.sort_by_key(|(layer, _)| *layer);
    let force_writes_off = kind != PluginRunKind::Work || unapproved_writes;
    let mut out = ResolvedPluginSwitches::default();
    for def in declared {
        let mut val = def.default_on;
        let mut decided: Option<OverrideLayer> = None;
        for &(layer, ov) in &sorted {
            let direct = ov
                .plugins
                .as_ref()
                .and_then(|m| m.get(plugin_id))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get(&def.id))
                .copied();
            let legacy = ov.legacy_fields.get(&def.id).and_then(Value::as_bool);
            if let Some(v) = direct.or(legacy) {
                val = v;
                decided = Some(layer);
            }
        }
        if def.writes && force_writes_off {
            val = false;
            decided = None;
            out.forced_off.push(def.id.clone());
        }
        out.values.insert(def.id.clone(), val);
        out.layers.insert(def.id.clone(), decided);
    }
    out
}

/// True when `(plugin_id, switch_id)` may write or its declaring plugin/switch is not installed
/// (fail closed). Known switches declared with `writes: false` return `false`.
#[must_use]
pub fn switch_may_write(
    plugin_id: &PluginId,
    switch_id: &str,
    declared: &[(&PluginId, &[PluginAgentSwitchDef])],
) -> bool {
    declared
        .iter()
        .find(|(pid, _)| *pid == plugin_id)
        .and_then(|(_, defs)| defs.iter().find(|d| d.id == switch_id))
        .is_none_or(|d| d.writes)
}

/// True when a legacy top-level switch key `key` may write or no installed plugin declares a
/// read-only switch with that id (fail closed).
#[must_use]
pub fn legacy_switch_may_write(
    key: &str,
    declared: &[(&PluginId, &[PluginAgentSwitchDef])],
) -> bool {
    let mut found_any = false;
    for (_, defs) in declared {
        for d in *defs {
            if d.id == key {
                found_any = true;
                if d.writes {
                    return true;
                }
            }
        }
    }
    !found_any
}

/// Moves any top-level boolean in `legacy` matching a declared agent switch id of `plugins`
/// into `overrides[plugin_id].switches[id]` (without overwriting an explicit switch value already
/// set there), removing migrated keys from `legacy`. Returns `true` if any key moved.
pub fn migrate_legacy_switches(
    legacy: &mut UnknownKeys,
    overrides: &mut Option<PluginOverrides>,
    plugins: &[(&PluginId, &[PluginAgentSwitchDef])],
) -> bool {
    if legacy.is_empty() || plugins.is_empty() {
        return false;
    }
    let mut moved_keys: Vec<&str> = Vec::new();
    for &(plugin_id, declared) in plugins {
        for def in declared {
            if let Some(val) = legacy.get(&def.id).and_then(Value::as_bool) {
                let map = overrides.get_or_insert_with(BTreeMap::new);
                let entry = map.entry(plugin_id.clone()).or_default();
                let switches = entry
                    .switches
                    .get_or_insert_with(PluginAgentSwitchValues::default);
                switches.0.entry(def.id.clone()).or_insert(val);
                moved_keys.push(def.id.as_str());
            }
        }
    }
    for key in &moved_keys {
        legacy.remove(*key);
    }
    !moved_keys.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{LibrarySourceId, PluginPin, PluginTrustReview};
    use serde_json::json;

    fn manifest(schema: Value) -> PrometheonPluginManifest {
        serde_json::from_value(json!({ "schema_version": 2, "plugin_id": "p", "name": "P",
            "version": "1", "description": "", "capabilities": [], "env_names": [],
            "settings_schema": schema }))
        .unwrap_or_else(|e| panic!("manifest: {e}"))
    }

    fn record(app_enabled: bool, approved_hash: Option<&str>) -> InstalledPluginRecord {
        let approval =
            approved_hash.map_or(PluginApproval::Pending, |h| PluginApproval::Approved {
                review: PluginTrustReview::default(),
                review_hash: Blake3Hash::new(h),
                approved_at_utc_ms: 1,
            });
        InstalledPluginRecord {
            plugin_id: PluginId::new("p"),
            source_id: LibrarySourceId::new("s"),
            version: "1".into(),
            pin: PluginPin::Commit { commit: "c".into() },
            approval,
            app_enabled,
            previous_pin: None,
            content_hash: None,
            manifest: None,
            confirmed_notice_hash: None,
            previous_confirmed_notice_hash: None,
            grants: None,
            project_grants: BTreeMap::new(),
        }
    }

    fn overrides(v: Value) -> Option<PluginOverrides> {
        (!v.is_null()).then(|| {
            serde_json::from_value(json!({ "p": v })).unwrap_or_else(|e| panic!("fixture: {e}"))
        })
    }

    struct Case {
        record_id: &'static str,
        app: bool,
        hash: Option<&'static str>,
        compatible: bool,
        project: Value,
        legacy: bool,
        file: Value,
        agent: Value,
        node: Value,
        session: Value,
        pin: bool,
    }

    fn run(c: &Case, schema: Value, kind: PluginRunKind, approved: bool) -> EffectivePlugin {
        let (m, mut r) = (manifest(schema), record(c.app, c.hash));
        r.plugin_id = PluginId::new(c.record_id);
        let compat = if c.compatible {
            PluginCompatibility::Compatible
        } else {
            serde_json::from_value(json!({ "status": "incompatible",
                "reason": { "reason": "unknown_capability", "capability": "x" } }))
            .unwrap_or(PluginCompatibility::Compatible)
        };
        let hash = Blake3Hash::new("now");
        let input = InstalledPluginInput {
            record: &r,
            manifest: &m,
            compatibility: &compat,
            review_hash: &hash,
            pin_matches: c.pin,
        };
        let project = ProjectSettingsFile {
            plugins: overrides(c.project.clone()),
            enabled_plugins: if c.legacy { vec!["p".into()] } else { vec![] },
            plugin_settings: BTreeMap::from([("p".into(), json!({ "n": 0.1, "zz": 1 }))]),
            ..ProjectSettingsFile::default()
        };
        let app = BTreeMap::from([("p".to_owned(), json!({ "n": 0.2, "e": "b", "w": true }))]);
        let (f, a, n, s) = (
            overrides(c.file.clone()),
            overrides(c.agent.clone()),
            overrides(c.node.clone()),
            overrides(c.session.clone()),
        );
        let layers = PluginLayerInputs {
            app_settings: &app,
            project: &project,
            agent_file: f.as_ref(),
            agent: a.as_ref(),
            flow_node: n.as_ref(),
            session: s.as_ref(),
        };
        let out = resolve_effective_plugins(&[input], &layers, kind, approved);
        assert_eq!(out.len(), 1);
        out.into_iter()
            .next()
            .unwrap_or_else(|| panic!("one plugin"))
    }

    const OFF: Case = Case {
        record_id: "p",
        app: false,
        hash: Some("now"),
        compatible: true,
        project: Value::Null,
        legacy: false,
        file: Value::Null,
        agent: Value::Null,
        node: Value::Null,
        session: Value::Null,
        pin: true,
    };

    #[test]
    fn enablement_is_decided_by_the_narrowest_layer_and_fails_closed() {
        use PluginLayer::{Agent, App, FlowNode, Project, Session};
        let (on, off) = (json!({ "enabled": true }), json!({ "enabled": false }));
        let table: Vec<(Case, bool, Option<PluginLayer>)> = vec![
            (Case { ..OFF }, false, None),
            (Case { app: true, ..OFF }, true, Some(App)),
            (
                Case {
                    app: true,
                    project: off.clone(),
                    ..OFF
                },
                false,
                Some(Project),
            ),
            (
                Case {
                    legacy: true,
                    ..OFF
                },
                false,
                None,
            ),
            (
                Case {
                    legacy: true,
                    project: off.clone(),
                    ..OFF
                },
                false,
                Some(Project),
            ),
            (
                Case {
                    app: true,
                    agent: off.clone(),
                    ..OFF
                },
                false,
                Some(Agent),
            ),
            (
                Case {
                    agent: off.clone(),
                    node: on.clone(),
                    ..OFF
                },
                true,
                Some(FlowNode),
            ),
            (
                Case {
                    node: on.clone(),
                    session: off,
                    ..OFF
                },
                false,
                Some(Session),
            ),
            (
                Case {
                    session: on.clone(),
                    agent: json!({ "settings": {} }),
                    ..OFF
                },
                true,
                Some(Session),
            ),
            (
                Case {
                    app: true,
                    hash: None,
                    session: on.clone(),
                    ..OFF
                },
                false,
                None,
            ),
            (
                Case {
                    app: true,
                    record_id: "q",
                    ..OFF
                },
                false,
                None,
            ),
            (
                Case {
                    app: true,
                    hash: Some("old"),
                    session: on.clone(),
                    ..OFF
                },
                false,
                None,
            ),
            (
                Case {
                    app: true,
                    pin: false,
                    ..OFF
                },
                false,
                None,
            ),
            (
                Case {
                    app: true,
                    compatible: false,
                    session: on,
                    ..OFF
                },
                false,
                None,
            ),
        ];
        for (i, (case, enabled, layer)) in table.iter().enumerate() {
            let got = run(case, json!([]), PluginRunKind::Work, true);
            assert_eq!(
                (got.enabled, got.deciding_layer),
                (*enabled, *layer),
                "row {i}"
            );
        }
    }

    #[test]
    fn an_unapproved_definition_layer_turns_plugins_off_but_never_on() {
        use PluginLayer::{Agent, App, FlowNode};
        let (on, off) = (json!({ "enabled": true }), json!({ "enabled": false }));
        let perm = json!([{ "key": "w", "label": "W", "field_type": "boolean",
            "default_value": false, "permission": true }]);
        // (case, definitions approved, enabled, deciding layer)
        let table = [
            (
                Case {
                    file: json!({ "enabled": true, "settings": { "w": true } }),
                    ..OFF
                },
                false,
                false,
                None,
            ),
            (
                Case {
                    node: on.clone(),
                    ..OFF
                },
                false,
                false,
                None,
            ),
            (
                Case {
                    file: on.clone(),
                    ..OFF
                },
                true,
                true,
                Some(Agent),
            ),
            (
                Case {
                    app: true,
                    file: on.clone(),
                    ..OFF
                },
                false,
                true,
                Some(App),
            ),
            (
                Case {
                    app: true,
                    node: off.clone(),
                    ..OFF
                },
                false,
                false,
                Some(FlowNode),
            ),
            (
                Case {
                    app: true,
                    file: off,
                    agent: on,
                    ..OFF
                },
                false,
                true,
                Some(Agent),
            ),
        ];
        for (i, (case, approved, enabled, layer)) in table.iter().enumerate() {
            let got = run(case, perm.clone(), PluginRunKind::Work, *approved);
            assert_eq!(
                (got.enabled, got.deciding_layer),
                (*enabled, *layer),
                "row {i}"
            );
            // A permission setting keeps its safe value unless the definitions are approved.
            assert_eq!(got.settings.get("w"), Some(&json!(*approved)), "row {i}");
        }
    }

    #[test]
    fn settings_merge_per_key_honoring_scopes_types_and_permissions() {
        let schema = json!([
            { "key": "n", "label": "N", "field_type": "number", "default_value": 0.5, "min": 0, "max": 1 },
            { "key": "e", "label": "E", "field_type": "enum", "default_value": "a", "options": ["a", "b"], "scopes": ["project"] },
            { "key": "i", "label": "I", "field_type": "integer", "default_value": 3 },
            { "key": "w", "label": "W", "field_type": "boolean", "default_value": false, "permission": true }
        ]);
        let agent = |s: Value| Case {
            agent: json!({ "settings": s }),
            ..OFF
        };
        let wk = PluginRunKind::Work;
        // (case, kind, definitions approved, expected settings, defaulted, forced)
        let table = vec![
            (
                Case { ..OFF },
                wk,
                true,
                json!({ "n": 0.1, "e": "a", "i": 3, "w": true }),
                vec!["e", "i", "zz"],
                vec![],
            ),
            (
                Case {
                    project: json!({ "settings": { "n": 0.7, "e": "b" } }),
                    ..OFF
                },
                wk,
                true,
                json!({ "n": 0.7, "e": "b", "i": 3, "w": true }),
                vec!["e", "i", "zz"],
                vec![],
            ),
            (
                agent(json!({ "n": 0.9, "e": "b", "i": 7 })),
                wk,
                true,
                json!({ "n": 0.9, "e": "a", "i": 7, "w": true }),
                vec!["e", "zz"],
                vec![],
            ),
            (
                agent(json!({ "n": 5, "i": 2.5, "w": "yes" })),
                wk,
                true,
                json!({ "n": 0.5, "e": "a", "i": 3, "w": false }),
                vec!["e", "i", "n", "w", "zz"],
                vec![],
            ),
            (
                Case { ..OFF },
                PluginRunKind::Consult,
                true,
                json!({ "n": 0.1, "e": "a", "i": 3, "w": false }),
                vec!["e", "i", "zz"],
                vec!["w"],
            ),
            (
                Case { ..OFF },
                PluginRunKind::Trial,
                true,
                json!({ "n": 0.1, "e": "a", "i": 3, "w": false }),
                vec!["e", "i", "zz"],
                vec!["w"],
            ),
            (
                Case { ..OFF },
                wk,
                false,
                json!({ "n": 0.1, "e": "a", "i": 3, "w": false }),
                vec!["e", "i", "zz"],
                vec!["w"],
            ),
        ];
        for (i, (case, kind, approved, settings, defaulted, forced)) in
            table.into_iter().enumerate()
        {
            let got = run(&case, schema.clone(), kind, approved);
            assert_eq!(
                serde_json::to_value(&got.settings).ok(),
                Some(settings),
                "row {i}"
            );
            assert_eq!(
                (got.defaulted_keys, got.forced_safe_keys),
                (
                    defaulted.iter().map(|s| (*s).to_owned()).collect(),
                    forced.iter().map(|s| (*s).to_owned()).collect()
                ),
                "row {i}"
            );
        }
        // A permission setting with no safe value turns the plugin off wherever it is forced.
        let no_safe =
            json!([{ "key": "x", "label": "X", "field_type": "boolean", "permission": true }]);
        let app_on = Case { app: true, ..OFF };
        assert!(run(&app_on, no_safe.clone(), wk, true).enabled);
        for (kind, approved) in [(PluginRunKind::Consult, true), (wk, false)] {
            let got = run(&app_on, no_safe.clone(), kind, approved);
            assert_eq!((got.enabled, got.deciding_layer), (false, None));
            assert!(got.forced_safe_keys == ["x"] && !got.settings.contains_key("x"));
        }
    }

    #[test]
    fn plugin_switches_fold_layers_read_legacy_fields_force_writes_off_and_migrate() {
        use OverrideLayer::{Agent, FlowNode, Project, ProjectAllAgents, Session};
        use PluginRunKind::{Consult, Trial, Work};
        let pid = PluginId::new("notes");
        let other = PluginId::new("other");
        let declared = vec![
            PluginAgentSwitchDef {
                id: "use_notes".to_owned(),
                label: "Use notes".to_owned(),
                description: None,
                default_on: true,
                writes: false,
            },
            PluginAgentSwitchDef {
                id: "save_notes".to_owned(),
                label: "Save notes".to_owned(),
                description: None,
                default_on: false,
                writes: true,
            },
        ];
        let ov = |entries: &[(&str, bool)]| -> AgentOverride {
            let switches = PluginAgentSwitchValues(
                entries.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
            );
            AgentOverride {
                plugins: Some(BTreeMap::from([(
                    pid.clone(),
                    PluginOverride {
                        switches: Some(switches),
                        ..PluginOverride::default()
                    },
                )])),
                ..AgentOverride::default()
            }
        };
        let a_save = ov(&[("save_notes", true)]);
        let n_off = ov(&[("save_notes", false)]);
        let all_use_off = ov(&[("use_notes", false), ("save_notes", true)]);
        let p_save = ov(&[("use_notes", true), ("save_notes", false)]);
        let s_all = ov(&[("use_notes", false), ("save_notes", true)]);
        let other_plugin_ov = AgentOverride {
            plugins: Some(BTreeMap::from([(
                other,
                PluginOverride {
                    switches: Some(PluginAgentSwitchValues(BTreeMap::from([(
                        "save_notes".to_owned(),
                        true,
                    )]))),
                    ..PluginOverride::default()
                },
            )])),
            ..AgentOverride::default()
        };

        // Defaults when no layer speaks.
        let empty = resolve_plugin_switches(&pid, &declared, &[], Work, false);
        assert_eq!(empty.values.get("use_notes"), Some(&true));
        assert_eq!(empty.values.get("save_notes"), Some(&false));
        assert_eq!(empty.layers.get("use_notes"), Some(&None));
        assert!(empty.forced_off.is_empty());

        // Another plugin's switches never bleed into `notes`.
        let isolated =
            resolve_plugin_switches(&pid, &declared, &[(Session, &other_plugin_ov)], Work, false);
        assert_eq!(isolated.values.get("save_notes"), Some(&false));

        // Canonical layer ordering: Agent < FlowNode < ProjectAllAgents < Project < Session.
        let got = resolve_plugin_switches(
            &pid,
            &declared,
            &[
                (ProjectAllAgents, &all_use_off),
                (FlowNode, &n_off),
                (Agent, &a_save),
            ],
            Work,
            false,
        );
        assert_eq!(got.values.get("use_notes"), Some(&false));
        assert_eq!(got.layers.get("use_notes"), Some(&Some(ProjectAllAgents)));
        assert_eq!(got.values.get("save_notes"), Some(&true));
        assert_eq!(got.layers.get("save_notes"), Some(&Some(ProjectAllAgents)));

        let proj_wins = resolve_plugin_switches(
            &pid,
            &declared,
            &[
                (Agent, &a_save),
                (ProjectAllAgents, &all_use_off),
                (Project, &p_save),
            ],
            Work,
            false,
        );
        assert_eq!(proj_wins.values.get("use_notes"), Some(&true));
        assert_eq!(proj_wins.values.get("save_notes"), Some(&false));
        assert_eq!(proj_wins.layers.get("save_notes"), Some(&Some(Project)));

        // Write switches forced off on Consult, Trial, and unapproved imports; non-write stays.
        for (kind, unapproved) in [(Consult, false), (Trial, false), (Work, true)] {
            let forced = resolve_plugin_switches(
                &pid,
                &declared,
                &[(Session, &s_all), (Project, &p_save)],
                kind,
                unapproved,
            );
            assert_eq!(forced.values.get("use_notes"), Some(&false));
            assert_eq!(forced.layers.get("use_notes"), Some(&Some(Session)));
            assert_eq!(forced.values.get("save_notes"), Some(&false));
            assert_eq!(forced.layers.get("save_notes"), Some(&None));
            assert_eq!(forced.forced_off, vec!["save_notes".to_owned()]);
        }

        // Legacy top-level booleans deserialize into legacy_fields, resolve as plugin switches,
        // and migrate into plugins[pid].switches without serializing the old keys back.
        let mut legacy_ov: AgentOverride =
            serde_json::from_value(json!({ "save_notes": true, "use_notes": false }))
                .unwrap_or_default();
        let resolved_legacy =
            resolve_plugin_switches(&pid, &declared, &[(Agent, &legacy_ov)], Work, false);
        assert_eq!(resolved_legacy.values.get("save_notes"), Some(&true));
        assert_eq!(resolved_legacy.values.get("use_notes"), Some(&false));
        assert!(migrate_legacy_switches(
            &mut legacy_ov.legacy_fields,
            &mut legacy_ov.plugins,
            &[(&pid, &declared)],
        ));
        assert!(legacy_ov.legacy_fields.is_empty());
        let serialized = serde_json::to_value(&legacy_ov).unwrap_or(Value::Null);
        assert!(serialized.get("save_notes").is_none());
        assert!(serialized.get("use_notes").is_none());
        assert_eq!(
            serialized["plugins"]["notes"]["switches"],
            json!({ "save_notes": true, "use_notes": false })
        );
    }
}
