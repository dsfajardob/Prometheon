//! The one pure validator for plugin manifests v1 and v2, the host compatibility check and the
//! trust review (EPC-024). No I/O: callers pass the manifest text and the scanned file list.

use std::collections::BTreeSet;

use flow_contracts::{
    Blake3Hash, PACK_MANIFEST_TEXT_MAX_CHARS, PLUGIN_AGENT_SWITCHES_MAX, PluginAgentSwitchDef,
    PluginCapabilityKind, PluginCompatibility, PluginHostApiRange, PluginHostGrant,
    PluginHostModuleId, PluginIncompatibility, PluginKeyValue, PluginSettingField,
    PluginSettingFieldType, PluginSlot, PluginTrustDiff, PluginTrustReview,
    PrometheonPluginManifest, is_safe_relative_path,
};
use serde_json::{Map, Number, Value, json};

use crate::{
    ScannedFileEntry, collect_secret_pattern_hits,
    custom_program::is_valid_env_var_name,
    extension_pack::{check_pack_manifest_text, is_hidden_text_char},
    library_scan::check_id,
};

/// Manifest schema versions this host reads.
pub const SUPPORTED_PLUGIN_SCHEMA_VERSIONS: [u32; 2] = [1, 2];
const MAX_ACTION_TIMEOUT_SECONDS: u32 = 600;
const SCRIPT_EXTENSIONS: [&str; 28] = [
    ".sh", ".bash", ".zsh", ".py", ".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".jsx", ".tsx",
    ".rb", ".pl", ".php", ".lua", ".ps1", ".psm1", ".bat", ".cmd", ".vbs", ".node", ".so",
    ".dylib", ".dll", ".exe", ".jar", ".wasm",
];
const PLUGIN_ROOT_TOKENS: [&str; 2] = ["${PROMETHEON_PLUGIN_ROOT}/", "${CLAUDE_PLUGIN_ROOT}/"];
/// The server's whole command line as the notice shows it (each part is held to
/// [`PACK_MANIFEST_TEXT_MAX_CHARS`] too).
const COMMAND_LINE_MAX_CHARS: usize = 1_000;

/// Why a manifest is refused. `field` is the JSON path of the offending field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginManifestError {
    /// Not JSON, or does not fit the manifest shape (an unknown capability included).
    Malformed,
    InvalidField {
        field: String,
    },
    /// A key-shaped value or an assigned key variable (`definitions/secret-patterns.json`).
    SecretValue {
        field: String,
        pattern: String,
    },
}

fn check(ok: bool, field: &str) -> Result<(), PluginManifestError> {
    ok.then_some(())
        .ok_or_else(|| PluginManifestError::InvalidField {
            field: field.to_owned(),
        })
}

fn each<T>(items: &[T], field: &str, ok: impl Fn(&T) -> bool) -> Result<(), PluginManifestError> {
    match items.iter().position(|item| !ok(item)) {
        Some(i) => check(false, &format!("{field}[{i}]")),
        None => Ok(()),
    }
}

fn ne(s: &str) -> bool {
    !s.trim().is_empty()
}

fn is_token(s: &str) -> bool {
    ne(s) && !s.contains(char::is_whitespace) && is_plain(s)
}

/// A text the notice or the trust review shows as it is (a command, an argument, a permission
/// token): [`PACK_MANIFEST_TEXT_MAX_CHARS`] at most, no control character and nothing that
/// reorders or hides text.
fn is_plain(s: &str) -> bool {
    s.chars().count() <= PACK_MANIFEST_TEXT_MAX_CHARS
        && !s.chars().any(|c| c.is_control() || is_hidden_text_char(c))
}

fn is_path(s: &str) -> bool {
    is_safe_relative_path(s)
}

fn is_semver(v: &str) -> bool {
    let (core, build) = v.split_once('+').map_or((v, None), |(c, b)| (c, Some(b)));
    let (core, pre) = core
        .split_once('-')
        .map_or((core, None), |(c, p)| (c, Some(p)));
    let num = |p: &str| {
        !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p == "0" || !p.starts_with('0'))
    };
    let ident = |p: &str| {
        let part_ok = |x: &str| ne(x) && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        p.split('.').all(part_ok)
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| num(p))
        && pre.is_none_or(ident)
        && build.is_none_or(ident)
}

/// Refuses any string anywhere in the manifest that the shared secret patterns flag.
fn refuse_secrets(value: &Value, field: &str) -> Result<(), PluginManifestError> {
    let join = |key: &str| {
        if field.is_empty() {
            key.to_owned()
        } else {
            format!("{field}.{key}")
        }
    };
    match value {
        Value::String(text) => match collect_secret_pattern_hits(text).into_iter().next() {
            Some(pattern) => Err(PluginManifestError::SecretValue {
                field: field.to_owned(),
                pattern,
            }),
            None => Ok(()),
        },
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, item)| refuse_secrets(item, &format!("{field}[{i}]"))),
        Value::Object(map) => map.iter().try_for_each(|(k, v)| {
            if let Some(pattern) = collect_secret_pattern_hits(k).into_iter().next() {
                let field = join("<key>");
                return Err(PluginManifestError::SecretValue { field, pattern });
            }
            refuse_secrets(v, &join(k))
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
    }
}

fn value_fits(s: &PluginSettingField, v: &Value) -> bool {
    let lo = s.min.as_ref().and_then(Number::as_f64);
    let hi = s.max.as_ref().and_then(Number::as_f64);
    let in_range = |n: f64| lo.is_none_or(|lo| n >= lo) && hi.is_none_or(|hi| n <= hi);
    match s.field_type {
        PluginSettingFieldType::String => v.is_string(),
        PluginSettingFieldType::Boolean => v.is_boolean(),
        PluginSettingFieldType::Integer => v.as_i64().is_some_and(|n| in_range(n as f64)),
        PluginSettingFieldType::Number => v.as_f64().is_some_and(in_range),
        PluginSettingFieldType::Enum => v
            .as_str()
            .is_some_and(|x| s.options.iter().flatten().any(|o| o == x)),
    }
}

fn check_fields(fields: &[PluginSettingField], field: &str) -> Result<(), PluginManifestError> {
    let key_head = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut keys = BTreeSet::new();
    for (i, s) in fields.iter().enumerate() {
        let f = format!("{field}[{i}]");
        let key_ok = check_id(&s.key, 64, key_head, |b| key_head(b) || b == b'-');
        check(key_ok && keys.insert(s.key.as_str()), &format!("{f}.key"))?;
        check(ne(&s.label), &format!("{f}.label"))?;
        let bounds = s.min.as_ref().zip(s.max.as_ref());
        check(
            bounds.is_none_or(|(a, b)| a.as_f64() <= b.as_f64()),
            &format!("{f}.max"),
        )?;
        let is_enum = s.field_type == PluginSettingFieldType::Enum;
        let has_options = s.options.as_ref().is_some_and(|o| !o.is_empty());
        check(!is_enum || has_options, &format!("{f}.options"))?;
        let default_ok = s
            .default_value
            .as_ref()
            .map_or(!s.permission, |v| value_fits(s, v));
        check(default_ok, &format!("{f}.default_value"))?;
    }
    Ok(())
}

/// A plugin's agent switches: at most [`PLUGIN_AGENT_SWITCHES_MAX`], each id 1 to 64 of
/// `a-z 0-9 _` and unique, and the label and description the agent editor shows held like the
/// texts of the third-party notice (not blank, 200 characters at most, no control character).
fn check_agent_switches(switches: &[PluginAgentSwitchDef]) -> Result<(), PluginManifestError> {
    let field = "contributes.agent_switches";
    check(switches.len() <= PLUGIN_AGENT_SWITCHES_MAX, field)?;
    let id_byte = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    let shown = |text: &str| check_pack_manifest_text(text).is_ok();
    let mut ids = BTreeSet::new();
    for (i, s) in switches.iter().enumerate() {
        let f = format!("{field}[{i}]");
        let id_ok = check_id(&s.id, 64, id_byte, id_byte) && ids.insert(s.id.as_str());
        check(id_ok, &format!("{f}.id"))?;
        check(shown(&s.label), &format!("{f}.label"))?;
        let description_ok = s.description.as_deref().is_none_or(shown);
        check(description_ok, &format!("{f}.description"))?;
    }
    Ok(())
}

fn check_manifest(m: &PrometheonPluginManifest) -> Result<(), PluginManifestError> {
    let id_head = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let id_ok = check_id(&m.plugin_id, 64, id_head, |b| {
        id_head(b) || matches!(b, b'_' | b'-')
    });
    check(
        SUPPORTED_PLUGIN_SCHEMA_VERSIONS.contains(&m.schema_version),
        "schema_version",
    )?;
    check(id_ok, "plugin_id")?;
    check(ne(&m.name), "name")?;
    check(is_semver(&m.version), "version")?;
    check(ne(&m.description), "description")?;
    let has = |c: PluginCapabilityKind| m.capabilities.contains(&c);
    let sections_match = has(PluginCapabilityKind::McpTools) == m.mcp_server.is_some()
        && has(PluginCapabilityKind::Skill) == m.skill_file.is_some()
        && has(PluginCapabilityKind::InspectorTrace) == m.inspector_trace.is_some();
    check(sections_match, "capabilities")?;
    each(&m.env_names, "env_names", |n| is_valid_env_var_name(n))?;
    if let Some(mcp) = &m.mcp_server {
        check(
            ne(&mcp.command) && is_plain(&mcp.command),
            "mcp_server.command",
        )?;
        each(&mcp.args, "mcp_server.args", |a| is_plain(a))?;
        let line = mcp
            .args
            .iter()
            .map(|a| a.chars().count() + 1)
            .sum::<usize>();
        let line = line + mcp.command.chars().count();
        check(line <= COMMAND_LINE_MAX_CHARS, "mcp_server.args")?;
        check(ne(&mcp.transport), "mcp_server.transport")?;
    }
    check(m.skill_file.as_deref().is_none_or(is_path), "skill_file")?;
    if let Some(trace) = &m.inspector_trace {
        check(ne(&trace.label), "inspector_trace.label")?;
        check(
            is_path(&trace.relative_glob),
            "inspector_trace.relative_glob",
        )?;
    }
    check_fields(&m.settings_schema, "settings_schema")?;
    check(m.host_api.is_none_or(|r| r.min <= r.max), "host_api")?;
    if let Some(p) = &m.permissions {
        each(&p.runs, "permissions.runs", |s| is_token(s))?;
        each(&p.reads_env, "permissions.reads_env", |n| {
            is_valid_env_var_name(n)
        })?;
        each(&p.writes, "permissions.writes", |s| {
            is_path(s) && is_plain(s)
        })?;
        each(&p.network_hosts, "permissions.network_hosts", |s| {
            is_token(s)
        })?;
        // Only a token this host knows: host grants, switches this manifest declares, or (for
        // host_api v1 manifests) legacy lowercase snake_case switch tokens.
        let switch_ids: BTreeSet<&str> = m
            .contributes
            .iter()
            .flat_map(|c| &c.agent_switches)
            .map(|s| s.id.as_str())
            .collect();
        let legacy_switch_id = |s: &str| {
            let b = |ch: u8| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'_';
            m.host_api.is_some_and(|r| r.min <= 1) && check_id(s, 64, b, b)
        };
        let known = |s: &String| {
            PluginHostGrant::from_token(s).is_some()
                || switch_ids.contains(s.as_str())
                || legacy_switch_id(s)
        };
        each(&p.uses_grants, "permissions.uses_grants", known)?;
    }
    let Some(c) = &m.contributes else {
        return Ok(());
    };
    each(&c.data_globs, "contributes.data_globs", |s| is_path(s))?;
    each(&c.agents, "contributes.agents", |s| is_path(s))?;
    each(&c.flows, "contributes.flows", |s| is_path(s))?;
    each(&c.session_templates, "contributes.session_templates", |s| {
        is_path(s)
    })?;
    let has_tools =
        !c.actions.is_empty() || !c.context_providers.is_empty() || c.host_listener.is_some();
    check(!has_tools || m.mcp_server.is_some(), "mcp_server")?;
    if let Some(listener) = &c.host_listener {
        let f = "contributes.host_listener";
        check(is_token(&listener.tool), &format!("{f}.tool"))?;
        let timeout_ok = (listener.timeout_seconds)
            .is_none_or(|t| (1..=MAX_ACTION_TIMEOUT_SECONDS).contains(&t));
        check(timeout_ok, &format!("{f}.timeout_seconds"))?;
    }
    check_agent_switches(&c.agent_switches)?;
    let action_ids: BTreeSet<&str> = c.actions.iter().map(|a| a.id.as_str()).collect();
    check(action_ids.len() == c.actions.len(), "contributes.actions")?;
    let provider_ids: BTreeSet<&str> = c.context_providers.iter().map(|p| p.id.as_str()).collect();
    let providers_unique = provider_ids.len() == c.context_providers.len();
    check(providers_unique, "contributes.context_providers")?;
    for (i, a) in c.actions.iter().enumerate() {
        let f = format!("contributes.actions[{i}]");
        check(ne(&a.id) && ne(&a.label), &f)?;
        check(is_token(&a.tool), &format!("{f}.tool"))?;
        let timeout_ok = a
            .timeout_seconds
            .is_none_or(|t| (1..=MAX_ACTION_TIMEOUT_SECONDS).contains(&t));
        check(timeout_ok, &format!("{f}.timeout_seconds"))?;
        check_fields(&a.arguments, &format!("{f}.arguments"))?;
    }
    for (i, p) in c.context_providers.iter().enumerate() {
        let f = format!("contributes.context_providers[{i}]");
        check(ne(&p.id) && ne(&p.label) && p.max_tokens != Some(0), &f)?;
        check(is_token(&p.tool), &format!("{f}.tool"))?;
    }
    for (i, s) in c.surfaces.iter().enumerate() {
        let f = format!("contributes.surfaces[{i}]");
        check(ne(&s.id) && ne(&s.title), &f)?;
        check(is_path(&s.data_file), &format!("{f}.data_file"))?;
        let in_session_view = s.slot == PluginSlot::SessionViewSection;
        check(
            s.session_view.is_some() == in_session_view,
            &format!("{f}.session_view"),
        )?;
        each(&s.actions, &format!("{f}.actions"), |a| {
            action_ids.contains(a.as_str())
        })?;
    }
    Ok(())
}

/// Parses and validates a `prometheon-plugin.json` of schema v1 or v2.
pub fn validate_plugin_manifest(
    raw: &str,
) -> Result<PrometheonPluginManifest, PluginManifestError> {
    let mut obj: Map<String, Value> =
        serde_json::from_str(raw).map_err(|_| PluginManifestError::Malformed)?;
    check(!obj.contains_key("env"), "env")?;
    for key in ["env_names", "settings_schema"] {
        obj.entry(key).or_insert_with(|| json!([]));
    }
    if let Some(Value::Object(mcp)) = obj.get_mut("mcp_server") {
        mcp.entry("args").or_insert_with(|| json!([]));
        mcp.entry("transport").or_insert_with(|| json!("stdio"));
    }
    let value = Value::Object(obj);
    refuse_secrets(&value, "")?;
    let manifest: PrometheonPluginManifest =
        serde_json::from_value(value).map_err(|_| PluginManifestError::Malformed)?;
    check_manifest(&manifest)?;
    Ok(manifest)
}

fn find_incompatibility(
    manifest: &Value,
    host_api_version: u32,
    known_host_modules: &[PluginHostModuleId],
) -> Option<PluginIncompatibility> {
    let version = manifest.get("schema_version").and_then(Value::as_u64);
    let schema_version = version.map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
    if !SUPPORTED_PLUGIN_SCHEMA_VERSIONS.contains(&schema_version) {
        return Some(PluginIncompatibility::UnsupportedSchemaVersion { schema_version });
    }
    let capabilities = manifest.get("capabilities").and_then(Value::as_array);
    let is_known =
        |c: &&Value| serde_json::from_value::<PluginCapabilityKind>((*c).clone()).is_ok();
    if let Some(unknown) = capabilities.into_iter().flatten().find(|c| !is_known(c)) {
        let capability = unknown
            .as_str()
            .map_or_else(|| unknown.to_string(), str::to_owned);
        return Some(PluginIncompatibility::UnknownCapability { capability });
    }
    let range = manifest.get("host_api").cloned();
    let range = range.and_then(|r| serde_json::from_value::<PluginHostApiRange>(r).ok());
    if let Some(PluginHostApiRange { min, max }) = range
        && !(min..=max).contains(&host_api_version)
    {
        return Some(PluginIncompatibility::HostApiOutOfRange {
            min,
            max,
            host: host_api_version,
        });
    }
    let host_module = manifest.get("host_module").and_then(Value::as_str)?;
    let known = known_host_modules.iter().any(|k| k.as_str() == host_module);
    (!known).then(|| PluginIncompatibility::UnknownHostModule {
        host_module: PluginHostModuleId::new(host_module),
    })
}

/// Whether a plugin fits this host. Reads the raw manifest JSON (a typed manifest through
/// `serde_json::to_value`) so an unknown capability is reported, not a parse error. An unknown
/// `ui_module` stays compatible: the host draws the plugin's declared surfaces instead.
#[must_use]
pub fn check_plugin_compatibility(
    manifest: &Value,
    host_api_version: u32,
    known_host_modules: &[PluginHostModuleId],
) -> PluginCompatibility {
    match find_incompatibility(manifest, host_api_version, known_host_modules) {
        Some(reason) => PluginCompatibility::Incompatible { reason },
        None => PluginCompatibility::Compatible,
    }
}

fn sorted(items: impl IntoIterator<Item = String>) -> Vec<String> {
    items
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn is_script(file: &ScannedFileEntry, command: Option<&str>) -> bool {
    let path = file.rel_path.to_ascii_lowercase();
    SCRIPT_EXTENSIONS.iter().any(|ext| path.ends_with(ext))
        || file
            .content
            .as_deref()
            .map_or(file.size_bytes > 0, |t| t.starts_with("#!"))
        || command.is_some_and(|c| {
            let local = PLUGIN_ROOT_TOKENS.iter().find_map(|t| c.strip_prefix(t));
            let local = local.or_else(|| c.strip_prefix("./")).unwrap_or(c);
            file.rel_path == c || file.rel_path == local
        })
}

/// What the plugin may do, from its manifest and its scanned files. Every list is sorted and
/// deduplicated, so the same plugin always gives the same review.
#[must_use]
pub fn build_trust_review(
    manifest: &PrometheonPluginManifest,
    files: &[ScannedFileEntry],
) -> PluginTrustReview {
    let p = manifest.permissions.clone().unwrap_or_default();
    let c = manifest.contributes.clone().unwrap_or_default();
    let mut permission_settings: Vec<PluginKeyValue> = manifest
        .settings_schema
        .iter()
        .filter(|s| s.permission)
        .map(|s| PluginKeyValue {
            label: s.key.clone(),
            value: s
                .default_value
                .as_ref()
                .map_or_else(String::new, Value::to_string),
        })
        .collect();
    permission_settings.sort_by(|a, b| a.label.cmp(&b.label));
    let mcp = manifest.mcp_server.as_ref();
    let command_line = mcp.map(|s| std::iter::once(&s.command).chain(&s.args).cloned());
    let actions = c
        .actions
        .iter()
        .map(|a| format!("action:{}->{}", a.id, a.tool));
    let providers = c.context_providers.iter();
    let providers = providers.map(|p| format!("context_provider:{}->{}", p.id, p.tool));
    // The host calls its listener with no click from the user: the review shows it too.
    let listener = (c.host_listener.iter()).map(|l| format!("host_listener:->{}", l.tool));
    let mut capabilities = manifest.capabilities.clone();
    capabilities.sort_by_key(|k| *k as u8);
    capabilities.dedup();
    PluginTrustReview {
        runs: sorted(
            p.runs
                .into_iter()
                .chain(command_line.map(|l| l.collect::<Vec<_>>().join(" "))),
        ),
        reads_env: sorted(
            p.reads_env
                .into_iter()
                .chain(manifest.env_names.iter().cloned()),
        ),
        writes: sorted(p.writes),
        network_hosts: sorted(p.network_hosts),
        uses_grants: sorted(p.uses_grants),
        spends_quota: p.spends_quota,
        script_files: sorted(
            files
                .iter()
                .filter(|f| is_script(f, mcp.map(|s| s.command.as_str())))
                .map(|f| f.rel_path.clone()),
        ),
        permission_settings,
        host_module: manifest.host_module.clone(),
        ui_module: manifest.ui_module.clone(),
        tools: sorted(actions.chain(providers).chain(listener)),
        definition_files: sorted(
            c.agents
                .into_iter()
                .chain(c.flows)
                .chain(c.session_templates),
        ),
        data_globs: sorted(c.data_globs),
        skill_file: manifest.skill_file.clone(),
        capabilities,
    }
}

/// BLAKE3 of the review's canonical JSON (fixed field order, sorted lists).
#[must_use]
pub fn trust_review_hash(review: &PluginTrustReview) -> Blake3Hash {
    let canonical = serde_json::to_vec(review).unwrap_or_default();
    Blake3Hash::new(blake3::hash(&canonical).to_hex().to_string())
}

fn minus<T: PartialEq + Clone>(x: &[T], y: &[T]) -> Vec<T> {
    x.iter().filter(|v| !y.contains(v)).cloned().collect()
}

fn changed<T: PartialEq + Clone>(x: &Option<T>, y: &Option<T>) -> Option<T> {
    x.clone().filter(|v| y.as_ref() != Some(v))
}

fn review_minus(a: &PluginTrustReview, b: &PluginTrustReview) -> PluginTrustReview {
    PluginTrustReview {
        runs: minus(&a.runs, &b.runs),
        reads_env: minus(&a.reads_env, &b.reads_env),
        writes: minus(&a.writes, &b.writes),
        network_hosts: minus(&a.network_hosts, &b.network_hosts),
        uses_grants: minus(&a.uses_grants, &b.uses_grants),
        spends_quota: a.spends_quota && !b.spends_quota,
        script_files: minus(&a.script_files, &b.script_files),
        permission_settings: minus(&a.permission_settings, &b.permission_settings),
        host_module: changed(&a.host_module, &b.host_module),
        ui_module: changed(&a.ui_module, &b.ui_module),
        tools: minus(&a.tools, &b.tools),
        definition_files: minus(&a.definition_files, &b.definition_files),
        data_globs: minus(&a.data_globs, &b.data_globs),
        skill_file: changed(&a.skill_file, &b.skill_file),
        capabilities: minus(&a.capabilities, &b.capabilities),
    }
}

/// How `next` differs from the approved review. Anything added or changed widens it, and so
/// does a permission setting that lost its flag; a removal alone is neutral.
#[must_use]
pub fn diff_trust_reviews(
    approved: &PluginTrustReview,
    next: &PluginTrustReview,
) -> PluginTrustDiff {
    let added = review_minus(next, approved);
    let removed = review_minus(approved, next);
    let lost_flag = approved.permission_settings.iter().any(|old| {
        !next
            .permission_settings
            .iter()
            .any(|new| new.label == old.label)
    });
    let widens = lost_flag || added != PluginTrustReview::default();
    PluginTrustDiff {
        added,
        removed,
        widens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PluginIncompatibility as Inc;

    const V1: &str = r#"{
        "schema_version": 1, "plugin_id": "knowledge", "name": "Knowledge", "version": "1.0.0",
        "description": "D", "capabilities": ["mcp_tools", "skill", "inspector_trace"],
        "env_names": [],
        "settings_schema": [{ "key": "note_limit", "label": "N", "field_type": "integer",
                             "default_value": 15, "min": 1, "max": 100 }],
        "mcp_server": { "command": "node", "args": ["${PROMETHEON_PLUGIN_ROOT}/server.mjs"],
                        "transport": "stdio" },
        "skill_file": "SKILL.md",
        "inspector_trace": { "label": "Knowledge path", "relative_glob": "paths/*.json" }
    }"#;
    const SHIPPED_KNOWLEDGE: &str =
        include_str!("../../../plugins/knowledge/prometheon-plugin.json");

    fn v2() -> Value {
        json!({
            "schema_version": 2, "plugin_id": "fixture-v2", "name": "Fixture", "version": "2.1.0-rc.1",
            "description": "D", "capabilities": ["mcp_tools", "commands"], "env_names": ["HOME"],
            "settings_schema": [
                { "key": "k", "label": "K", "field_type": "number", "default_value": 0.5,
                  "min": 0.25, "max": 1, "description": "d" },
                { "key": "m", "label": "M", "field_type": "enum", "default_value": "a",
                  "options": ["a", "b"], "permission": true }
            ],
            "mcp_server": { "command": "node", "args": ["server.mjs"] },
            "host_api": { "min": 1, "max": 1 },
            "permissions": { "runs": ["git"], "reads_env": ["PATH"], "writes": ["docs"],
                             "network_hosts": ["example.org"], "uses_grants": ["runs.start"] },
            "contributes": {
                "surfaces": [{ "id": "s", "title": "S", "slot": "session_view_section", "view": "graph",
                               "data_file": "g.json", "session_view": "plan", "actions": ["a"] }],
                "actions": [{ "id": "a", "label": "A", "tool": "t", "timeout_seconds": 30,
                              "arguments": [{ "key": "q", "label": "Q", "field_type": "string",
                                              "default_value": "x" }] }],
                "context_providers": [{ "id": "c", "label": "C", "tool": "t" }],
                "data_globs": ["*.json"], "agents": ["agents/a.json"], "flows": ["flows/f.json"]
            },
            "host_module": "knowledge", "ui_module": "unknown_screen"
        })
    }

    fn set(mut v: Value, ptr: &str, new: Value) -> Value {
        if let Some(slot) = v.pointer_mut(ptr) {
            *slot = new;
        } else if let Some((parent, key)) = ptr.rsplit_once('/')
            && let Some(Value::Object(m)) = v.pointer_mut(parent)
        {
            m.insert(key.to_owned(), new);
        }
        v
    }

    fn validate(v: &Value) -> Result<PrometheonPluginManifest, PluginManifestError> {
        validate_plugin_manifest(&v.to_string())
    }

    #[test]
    fn v1_and_v2_fixtures_pass_and_every_rule_refuses_with_its_field() {
        assert!(validate_plugin_manifest(V1).is_ok());
        assert!(validate_plugin_manifest(SHIPPED_KNOWLEDGE).is_ok());
        assert!(validate(&v2()).is_ok());
        let key = "sk-ant-api03-abcdefghijklmnop1234567890";
        let cases = [
            ("/schema_version", json!(3), "schema_version"),
            ("/plugin_id", json!("../evil"), "plugin_id"),
            ("/version", json!("1.0"), "version"),
            ("/version", json!("01.0.0"), "version"),
            ("/capabilities", json!(["commands"]), "capabilities"),
            ("/env_names", json!(["1BAD"]), "env_names[0]"),
            ("/env", json!({}), "env"),
            (
                "/permissions/reads_env",
                json!(["A-B"]),
                "permissions.reads_env[0]",
            ),
            (
                "/permissions/writes",
                json!(["../x"]),
                "permissions.writes[0]",
            ),
            (
                "/permissions/runs",
                json!(["rm -rf"]),
                "permissions.runs[0]",
            ),
            (
                "/contributes/data_globs",
                json!(["../*.json"]),
                "contributes.data_globs[0]",
            ),
            (
                "/contributes/flows",
                json!(["C:/f.json"]),
                "contributes.flows[0]",
            ),
            (
                "/contributes/surfaces/0/data_file",
                json!("/g.json"),
                "contributes.surfaces[0].data_file",
            ),
            (
                "/contributes/surfaces/0/actions",
                json!(["zz"]),
                "contributes.surfaces[0].actions[0]",
            ),
            (
                "/contributes/actions/0/tool",
                json!(""),
                "contributes.actions[0].tool",
            ),
            (
                "/contributes/actions/0/tool",
                json!("a b"),
                "contributes.actions[0].tool",
            ),
            (
                "/contributes/actions/0/timeout_seconds",
                json!(601),
                "contributes.actions[0].timeout_seconds",
            ),
            (
                "/contributes/context_providers/0/tool",
                json!(" "),
                "contributes.context_providers[0].tool",
            ),
            (
                "/settings_schema/0/default_value",
                json!(2),
                "settings_schema[0].default_value",
            ),
            (
                "/settings_schema/1/default_value",
                json!("c"),
                "settings_schema[1].default_value",
            ),
            (
                "/settings_schema/1/default_value",
                Value::Null,
                "settings_schema[1].default_value",
            ),
            (
                "/settings_schema/1/options",
                json!([]),
                "settings_schema[1].options",
            ),
            (
                "/settings_schema/1/key",
                json!("k"),
                "settings_schema[1].key",
            ),
            (
                "/contributes/actions/0/arguments/0/default_value",
                json!(5),
                "contributes.actions[0].arguments[0].default_value",
            ),
        ];
        for (ptr, new, field) in cases {
            let want = Err(PluginManifestError::InvalidField {
                field: field.to_owned(),
            });
            assert_eq!(validate(&set(v2(), ptr, new)).map(|_| ()), want, "{ptr}");
        }
        let v1: Value = serde_json::from_str(V1).unwrap_or_default();
        for (ptr, new, field) in [
            ("/skill_file", json!("/abs/SKILL.md"), "skill_file"),
            (
                "/inspector_trace/relative_glob",
                json!("../t/*.json"),
                "inspector_trace.relative_glob",
            ),
        ] {
            let want = Err(PluginManifestError::InvalidField {
                field: field.to_owned(),
            });
            assert_eq!(
                validate(&set(v1.clone(), ptr, new)).map(|_| ()),
                want,
                "{ptr}"
            );
        }
        let secrets = [
            (
                "/settings_schema/0/description",
                json!(format!("use {key}")),
                "settings_schema[0].description",
            ),
            (
                "/settings_schema/1/label",
                json!("OPENAI_API_KEY=abcd1234efgh5678"),
                "settings_schema[1].label",
            ),
            (
                "/contributes/actions/0/label",
                json!(key),
                "contributes.actions[0].label",
            ),
            (
                "/contributes/actions/0/arguments/0/default_value",
                json!(key),
                "contributes.actions[0].arguments[0].default_value",
            ),
        ];
        for (ptr, new, field) in secrets {
            let got = validate(&set(v2(), ptr, new));
            assert!(
                matches!(got, Err(PluginManifestError::SecretValue { field: ref f, .. }) if f == field),
                "{ptr}"
            );
        }
        assert_eq!(
            validate(&set(v2(), "/capabilities", json!(["hooks"]))).map(|_| ()),
            Err(PluginManifestError::Malformed)
        );
        let key_named = validate(&set(v2(), &format!("/contributes/{key}"), json!(1)));
        let field = "contributes.<key>".to_owned();
        assert!(
            matches!(key_named, Err(PluginManifestError::SecretValue { field: f, .. }) if f == field)
        );
        let serverless = set(
            set(v2(), "/mcp_server", Value::Null),
            "/capabilities",
            json!(["commands"]),
        );
        let want = Err(PluginManifestError::InvalidField {
            field: "mcp_server".into(),
        });
        assert_eq!(validate(&serverless).map(|_| ()), want);
    }

    #[test]
    fn compatibility_reports_the_reason() {
        let known = [PluginHostModuleId::new("knowledge")];
        let v1: Value = serde_json::from_str(V1).unwrap_or_default();
        let cases = [
            (v1, None),
            (v2(), None),
            (
                set(v2(), "/schema_version", json!(9)),
                Some(Inc::UnsupportedSchemaVersion { schema_version: 9 }),
            ),
            (
                set(v2(), "/capabilities", json!(["mcp_tools", "hooks"])),
                Some(Inc::UnknownCapability {
                    capability: "hooks".into(),
                }),
            ),
            (
                set(v2(), "/host_api", json!({ "min": 2, "max": 3 })),
                Some(Inc::HostApiOutOfRange {
                    min: 2,
                    max: 3,
                    host: 1,
                }),
            ),
            (
                set(v2(), "/host_module", json!("nope")),
                Some(Inc::UnknownHostModule {
                    host_module: PluginHostModuleId::new("nope"),
                }),
            ),
        ];
        for (manifest, reason) in cases {
            let want = reason.map_or(PluginCompatibility::Compatible, |reason| {
                PluginCompatibility::Incompatible { reason }
            });
            assert_eq!(check_plugin_compatibility(&manifest, 1, &known), want);
        }
    }

    #[test]
    fn trust_review_lists_everything_hashes_deterministically_and_diffs_widening() {
        let file = |p: &str, size_bytes: u64, c: Option<&str>| ScannedFileEntry {
            rel_path: p.into(),
            size_bytes,
            content: c.map(str::to_owned),
        };
        let files = vec![
            file("a.sh", 1, Some("")),
            file("README.md", 3, Some("# r")),
            file("bin/tool", 9, Some("#!/bin/sh")),
            file("bin/helper", 10, None),
            file("empty.dat", 0, None),
            file("serve", 1, Some("x")),
        ];
        let manifest = validate(&v2());
        let Ok(manifest) = manifest else {
            panic!("v2 fixture must validate")
        };
        let review = build_trust_review(&manifest, &files);
        assert_eq!(review.runs, ["git", "node server.mjs"]);
        assert_eq!(review.reads_env, ["HOME", "PATH"]);
        assert_eq!(
            (review.writes.as_slice(), review.network_hosts.as_slice()),
            (&["docs".to_owned()][..], &["example.org".to_owned()][..])
        );
        assert_eq!(review.uses_grants, ["runs.start"]);
        assert_eq!(review.script_files, ["a.sh", "bin/helper", "bin/tool"]);
        assert_eq!(review.tools, ["action:a->t", "context_provider:c->t"]);
        assert_eq!(review.definition_files, ["agents/a.json", "flows/f.json"]);
        assert_eq!((review.data_globs.len(), review.capabilities.len()), (1, 2));
        let own = |cmd: &str| set(v2(), "/mcp_server/command", json!(cmd));
        let Ok(own) = validate(&own("${PROMETHEON_PLUGIN_ROOT}/serve")) else {
            panic!("own server")
        };
        assert!(
            build_trust_review(&own, &files)
                .script_files
                .contains(&"serve".to_owned())
        );
        assert_eq!(
            review.permission_settings,
            [PluginKeyValue {
                label: "m".into(),
                value: "\"a\"".into()
            }]
        );
        let reversed: Vec<_> = files.iter().rev().cloned().collect();
        let hash = trust_review_hash(&review);
        assert_eq!(
            trust_review_hash(&build_trust_review(&manifest, &reversed)),
            hash
        );
        let changes = [
            ("/permissions/runs", json!(["git", "curl"])),
            ("/permissions/reads_env", json!(["USER"])),
            ("/permissions/writes", json!(["out"])),
            ("/permissions/network_hosts", json!(["evil.org"])),
            ("/permissions/uses_grants", json!([])),
            ("/permissions/spends_quota", json!(true)),
            ("/settings_schema/1/default_value", json!("b")),
            ("/mcp_server/args", json!(["other.mjs"])),
            ("/ui_module", json!("other")),
            ("/contributes/actions/0/tool", json!("t2")),
            ("/contributes/session_templates", json!(["s.json"])),
            ("/contributes/data_globs", json!(["x/*.json"])),
        ];
        for (ptr, new) in changes {
            let Ok(changed) = validate(&set(v2(), ptr, new)) else {
                panic!("{ptr}")
            };
            assert_ne!(
                trust_review_hash(&build_trust_review(&changed, &files)),
                hash,
                "{ptr}"
            );
        }
        assert_ne!(
            trust_review_hash(&build_trust_review(&manifest, &files[..2])),
            hash
        );
        let mut next = review.clone();
        next.network_hosts.push("new.org".into());
        next.uses_grants.clear();
        let diff = diff_trust_reviews(&review, &next);
        assert!(diff.widens);
        assert_eq!(
            diff.added,
            PluginTrustReview {
                network_hosts: vec!["new.org".into()],
                ..Default::default()
            }
        );
        assert_eq!(diff.removed.uses_grants, ["runs.start"]);
        let kept_flags = PluginTrustReview {
            permission_settings: next.permission_settings.clone(),
            ..Default::default()
        };
        let narrowed = diff_trust_reviews(&next, &kept_flags);
        assert!(!narrowed.widens && narrowed.added == PluginTrustReview::default());
        let review_of = |ptr: &str, new: Value| match validate(&set(v2(), ptr, new)) {
            Ok(m) => build_trust_review(&m, &files),
            Err(e) => panic!("{ptr}: {e:?}"),
        };
        let no_module = review_of("/host_module", Value::Null);
        assert!(diff_trust_reviews(&no_module, &review).widens);
        assert!(!diff_trust_reviews(&review, &no_module).widens);
        let other_arg = review_of("/mcp_server/args", json!(["evil.mjs"]));
        assert!(diff_trust_reviews(&review, &other_arg).widens);
        let unflagged = review_of("/settings_schema/1/permission", json!(false));
        let dropped = diff_trust_reviews(&review, &unflagged);
        assert!(dropped.widens && dropped.added == PluginTrustReview::default());
    }

    #[test]
    fn a_manifest_may_ask_for_records_listen_to_the_host_and_declare_switches() {
        let with = |v: Value| {
            let v = set(
                v,
                "/permissions/uses_grants",
                json!(["runs.start", "records.read"]),
            );
            let listener = json!({ "tool": "on_host_event", "timeout_seconds": 60 });
            let v = set(v, "/contributes/host_listener", listener);
            let switches = json!([
                { "id": "save_notes", "label": "Write notes", "writes": true },
                { "id": "use_notes", "label": "Use project notes",
                  "description": "Pinned notes open the prompt.", "default_on": true }
            ]);
            set(v, "/contributes/agent_switches", switches)
        };
        let Ok(manifest) = validate(&with(v2())) else {
            panic!("the manifest should pass");
        };
        let contributes = manifest.contributes.unwrap_or_default();
        assert_eq!(contributes.agent_switches.len(), 2);
        assert!(contributes.host_listener.is_some());
        let switch = |i: usize| json!({ "id": format!("s{i}"), "label": "S" });
        let long = "x".repeat(201);
        let cases = [
            (
                "/contributes/host_listener/tool",
                json!("a b"),
                "contributes.host_listener.tool",
            ),
            (
                "/contributes/host_listener/timeout_seconds",
                json!(0),
                "contributes.host_listener.timeout_seconds",
            ),
            (
                "/contributes/agent_switches/0/id",
                json!("Notes"),
                "contributes.agent_switches[0].id",
            ),
            (
                "/contributes/agent_switches/1/id",
                json!("save_notes"),
                "contributes.agent_switches[1].id",
            ),
            (
                "/contributes/agent_switches/0/id",
                json!("x".repeat(65)),
                "contributes.agent_switches[0].id",
            ),
            (
                "/contributes/agent_switches/0/label",
                json!(" "),
                "contributes.agent_switches[0].label",
            ),
            (
                "/contributes/agent_switches/1/description",
                json!(long),
                "contributes.agent_switches[1].description",
            ),
            (
                "/contributes/agent_switches/0/label",
                json!("Write\nnotes"),
                "contributes.agent_switches[0].label",
            ),
            (
                "/contributes/agent_switches",
                json!((0..9).map(switch).collect::<Vec<_>>()),
                "contributes.agent_switches",
            ),
        ];
        for (ptr, new, field) in cases {
            let want = Err(PluginManifestError::InvalidField {
                field: field.to_owned(),
            });
            assert_eq!(
                validate(&set(with(v2()), ptr, new)).map(|_| ()),
                want,
                "{ptr}"
            );
        }
        // A listener is a tool of the plugin's server, so it needs one.
        let mut serverless = with(v2());
        if let Some(c) = serverless
            .get_mut("contributes")
            .and_then(Value::as_object_mut)
        {
            c.remove("actions");
            c.remove("context_providers");
            c.insert("surfaces".into(), json!([]));
        }
        let serverless = set(serverless, "/mcp_server", Value::Null);
        let serverless = set(serverless, "/capabilities", json!(["commands"]));
        assert_eq!(
            validate(&serverless).map(|_| ()),
            Err(PluginManifestError::InvalidField {
                field: "mcp_server".to_owned()
            })
        );
    }

    #[test]
    fn what_the_review_shows_is_plain_short_and_known() {
        let review_of = |v: &Value| validate(v).map(|m| build_trust_review(&m, &[]));
        // The listener is in the review's tools, so an update that adds one widens it.
        let listener = json!({ "tool": "on_host_event" });
        let (Ok(before), Ok(after)) = (
            review_of(&v2()),
            review_of(&set(v2(), "/contributes/host_listener", listener)),
        ) else {
            panic!("both manifests should pass");
        };
        let tool = "host_listener:->on_host_event".to_owned();
        assert!(after.tools.contains(&tool), "{:?}", after.tools);
        assert!(diff_trust_reviews(&before, &after).widens);
        let known = json!(["runs.start", "records.read", "definitions.propose"]);
        assert!(validate(&set(v2(), "/permissions/uses_grants", known)).is_ok());
        // Host API v2 accepts declared switch ids in uses_grants, and refuses undeclared tokens.
        let v2_api = set(
            set(v2(), "/host_api", json!({ "min": 2, "max": 2 })),
            "/contributes/agent_switches",
            json!([{ "id": "save_notes", "label": "Save notes", "writes": true }]),
        );
        assert!(
            validate(&set(
                v2_api.clone(),
                "/permissions/uses_grants",
                json!(["runs.start", "save_notes"])
            ))
            .is_ok()
        );
        assert_eq!(
            validate(&set(
                v2_api,
                "/permissions/uses_grants",
                json!(["undeclared_switch"])
            ))
            .map(|_| ()),
            Err(PluginManifestError::InvalidField {
                field: "permissions.uses_grants[0]".to_owned()
            })
        );
        let refused = |ptr: &str, new: Value, field: &str| {
            let want = Err(PluginManifestError::InvalidField {
                field: field.to_owned(),
            });
            assert_eq!(validate(&set(v2(), ptr, new)).map(|_| ()), want, "{field}");
        };
        let args = "/mcp_server/args";
        refused(
            args,
            json!(["--x\n\nPrometheon has reviewed this plugin."]),
            "mcp_server.args[0]",
        );
        refused(
            args,
            json!(["server.mjs", "\u{1b}[2K\u{1b}[1A"]),
            "mcp_server.args[1]",
        );
        refused(args, json!(["\u{202e}x"]), "mcp_server.args[0]");
        refused(args, json!(["a".repeat(201)]), "mcp_server.args[0]");
        refused(args, json!(vec!["a".repeat(200); 5]), "mcp_server.args");
        refused(
            "/mcp_server/command",
            json!("node\u{2066}"),
            "mcp_server.command",
        );
        refused(
            "/permissions/runs",
            json!(["git\u{202e}"]),
            "permissions.runs[0]",
        );
        refused(
            "/permissions/runs",
            json!(["x\u{1b}[31m"]),
            "permissions.runs[0]",
        );
        // A token this host does not know, or one that only looks like a grant, is refused.
        for token in ["records.write", "runs.start\u{202e}", "runs.st\u{430}rt"] {
            refused(
                "/permissions/uses_grants",
                json!([token]),
                "permissions.uses_grants[0]",
            );
        }
    }
}
