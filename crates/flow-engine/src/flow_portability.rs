//! Pure flow portability helpers: export secret scanning / sanitization and
//! import quarantine enforcement. No filesystem, database, or network I/O.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use flow_contracts::{
    AgentOverride, ExportSecretWarning, FlowConfigFile, FlowGraph, FlowValue,
    ImportQuarantineReport, NodeId, NodeKind, PluginAgentSwitchDef, PluginId,
};
use serde::Deserialize;

use crate::custom_program::is_valid_env_var_name;

const EMBEDDED_SECRET_PATTERNS_JSON: &str =
    include_str!("../../../definitions/secret-patterns.json");
pub(crate) const MIN_VARIABLE_VALUE_LEN: usize = 16;
pub(crate) const MIN_BEARER_TOKEN_LEN: usize = 12;
const PATTERNS_UNAVAILABLE_ID: &str = "secret-patterns-unavailable";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SecretCharset {
    Key,
    UpperAlnum,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct KeyShape {
    id: String,
    pub(crate) prefix: String,
    pub(crate) charset: SecretCharset,
    pub(crate) min_length: usize,
    #[serde(default)]
    pub(crate) requires_digit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct LineMarker {
    id: String,
    pub(crate) starts: String,
    pub(crate) ends: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct SecretPatterns {
    schema_version: u32,
    pub(crate) key_shapes: Vec<KeyShape>,
    pub(crate) line_markers: Vec<LineMarker>,
    pub(crate) key_variables: Vec<String>,
}

static SECRET_PATTERNS: OnceLock<Result<SecretPatterns, String>> = OnceLock::new();

pub(crate) fn patterns() -> Result<&'static SecretPatterns, &'static str> {
    SECRET_PATTERNS
        .get_or_init(|| {
            let parsed: SecretPatterns = serde_json::from_str(EMBEDDED_SECRET_PATTERNS_JSON)
                .map_err(|err| format!("invalid secret-patterns.json: {err}"))?;
            if parsed.schema_version != 1 {
                return Err(format!(
                    "unsupported secret-patterns schema_version {}",
                    parsed.schema_version
                ));
            }
            Ok(parsed)
        })
        .as_ref()
        .map_err(String::as_str)
}

pub(crate) const fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

pub(crate) const fn is_value_byte(byte: u8) -> bool {
    is_key_byte(byte) || matches!(byte, b'/' | b'+' | b'=')
}

pub(crate) const fn is_bearer_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'+' | b'-' | b'/')
}

pub(crate) const fn matches_charset(byte: u8, charset: SecretCharset) -> bool {
    match charset {
        SecretCharset::Key => is_key_byte(byte),
        SecretCharset::UpperAlnum => byte.is_ascii_uppercase() || byte.is_ascii_digit(),
    }
}

fn has_odd_backslashes_before(bytes: &[u8], idx: usize) -> bool {
    let mut cursor = idx;
    while cursor > 0 && bytes[cursor - 1] == b'\\' {
        cursor -= 1;
    }
    (idx - cursor) % 2 == 1
}

fn is_word_start(bytes: &[u8], idx: usize) -> bool {
    idx == 0
        || !is_key_byte(bytes[idx - 1])
        || (matches!(bytes[idx - 1], b'n' | b'r' | b't')
            && has_odd_backslashes_before(bytes, idx - 1))
}

fn skip_hspace(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

fn consume_optional_quote(bytes: &[u8], pos: usize) -> usize {
    if bytes.get(pos..pos + 2) == Some(b"\\\"") {
        pos + 2
    } else if bytes.get(pos).is_some_and(|b| matches!(b, b'"' | b'\'')) {
        pos + 1
    } else {
        pos
    }
}

fn consume_line_break(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos..pos + 2) == Some(b"\r\n") {
        Some(pos + 2)
    } else if bytes.get(pos).is_some_and(|b| matches!(b, b'\n' | b'\r')) {
        Some(pos + 1)
    } else if bytes.get(pos..pos + 4) == Some(b"\\r\\n") {
        Some(pos + 4)
    } else if matches!(bytes.get(pos..pos + 2), Some(b"\\n" | b"\\r")) {
        Some(pos + 2)
    } else {
        None
    }
}

fn is_secret_value_run(bytes: &[u8], start: usize) -> bool {
    let (mut len, mut has_digit) = (0usize, false);
    for &b in &bytes[start..] {
        if !is_value_byte(b) {
            break;
        }
        len += 1;
        has_digit |= b.is_ascii_digit();
    }
    len >= MIN_VARIABLE_VALUE_LEN && has_digit
}

fn has_secret_value_at(bytes: &[u8], start: usize) -> bool {
    let pos = skip_hspace(
        bytes,
        consume_optional_quote(bytes, skip_hspace(bytes, start)),
    );
    if is_secret_value_run(bytes, pos) {
        return true;
    }
    let Some(next_line) = consume_line_break(bytes, pos) else {
        return false;
    };
    let next = skip_hspace(
        bytes,
        consume_optional_quote(bytes, skip_hspace(bytes, next_line)),
    );
    is_secret_value_run(bytes, next)
}

fn consume_matching_key_close_quote(bytes: &[u8], start: usize, end: usize) -> usize {
    if start >= 2
        && bytes[start - 1] == b'"'
        && has_odd_backslashes_before(bytes, start - 1)
        && bytes.get(end..end + 2) == Some(b"\\\"")
    {
        return end + 2;
    }
    if start >= 1
        && bytes.get(end) == Some(&bytes[start - 1])
        && matches!(bytes[start - 1], b'"' | b'\'')
    {
        return end + 1;
    }
    end
}

fn matches_key_shape(text: &str, shape: &KeyShape) -> bool {
    let bytes = text.as_bytes();
    let step = shape.prefix.chars().next().map_or(1, char::len_utf8);
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find(&shape.prefix) {
        let start = offset + rel;
        offset = start + step;
        if !is_word_start(bytes, start) {
            continue;
        }
        let (mut len, mut has_digit) = (0usize, false);
        for &b in &bytes[start + shape.prefix.len()..] {
            if !matches_charset(b, shape.charset) {
                break;
            }
            len += 1;
            has_digit |= b.is_ascii_digit();
        }
        if len >= shape.min_length && (!shape.requires_digit || has_digit) {
            return true;
        }
    }
    false
}

fn matches_line_marker(text: &str, marker: &LineMarker) -> bool {
    text.split(['\n', '\r'])
        .flat_map(|line| line.split("\\n"))
        .flat_map(|line| line.split("\\r"))
        .any(|line| {
            line.find(&marker.starts)
                .is_some_and(|i| line[i + marker.starts.len()..].contains(&marker.ends))
        })
}

fn has_assigned_variable(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find(name) {
        let (start, end) = (offset + rel, offset + rel + name.len());
        offset = end;
        if !is_word_start(bytes, start) {
            continue;
        }
        let sep_pos = skip_hspace(bytes, consume_matching_key_close_quote(bytes, start, end));
        if bytes.get(sep_pos).is_some_and(|b| matches!(b, b'=' | b':'))
            && has_secret_value_at(bytes, sep_pos + 1)
        {
            return true;
        }
    }
    false
}

fn has_bearer_token(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find("Bearer") {
        let start = offset + rel;
        let after = start + "Bearer".len();
        offset = after;
        if !is_word_start(bytes, start) {
            continue;
        }
        let token_start = skip_hspace(bytes, after);
        if token_start == after {
            continue;
        }
        let token_len = bytes[token_start..]
            .iter()
            .take_while(|&&b| is_bearer_byte(b))
            .count();
        let token = &bytes[token_start..token_start + token_len];
        if token_len >= MIN_BEARER_TOKEN_LEN
            && (bytes.get(token_start + token_len) == Some(&b'=') || has_token_sign(token))
        {
            return true;
        }
    }
    false
}

/// Whether the word after `Bearer` looks like a token, not English ("Bearer authentication"):
/// a digit, or one of `-._~+/` with a letter or digit after it (a sentence's last `.` is no
/// sign). An `=` right after the word is one too (`has_bearer_token`). The mask reads the same.
fn has_token_sign(token: &[u8]) -> bool {
    token.iter().any(u8::is_ascii_digit)
        || token
            .windows(2)
            .any(|w| !w[0].is_ascii_alphanumeric() && w[1].is_ascii_alphanumeric())
}

pub(crate) fn is_secret_var_suffix(name: &str) -> bool {
    matches!(name, "API_KEY" | "SECRET" | "TOKEN" | "PASSWORD")
        || [
            "_KEY",
            "_SECRET",
            "_TOKEN",
            "_PASSWORD",
            "_PASS",
            "_AUTH",
            "_CREDENTIAL",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn has_generic_secret_assignment(text: &str, known_vars: &[String]) -> bool {
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if !(bytes[idx].is_ascii_uppercase() || bytes[idx] == b'_') || !is_word_start(bytes, idx) {
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < bytes.len()
            && (bytes[idx].is_ascii_uppercase()
                || bytes[idx].is_ascii_digit()
                || bytes[idx] == b'_')
        {
            idx += 1;
        }
        let ident = &text[start..idx];
        if !is_secret_var_suffix(ident) || known_vars.iter().any(|v| v == ident) {
            continue;
        }
        let sep_pos = skip_hspace(bytes, consume_matching_key_close_quote(bytes, start, idx));
        if bytes.get(sep_pos).is_some_and(|b| matches!(b, b'=' | b':'))
            && has_secret_value_at(bytes, sep_pos + 1)
        {
            return true;
        }
    }
    false
}

/// Whether a line of `text` opens a block whose following lines are the secret (the header of a
/// PEM private key): those lines match no shape of their own. `true` when the patterns cannot
/// be read.
#[must_use]
pub fn has_secret_line_marker(text: &str) -> bool {
    patterns().map_or(true, |defs| {
        (defs.line_markers.iter()).any(|marker| matches_line_marker(text, marker))
    })
}

/// Returns all distinct credential/secret pattern IDs detected inside `text`.
#[must_use]
pub fn collect_secret_pattern_hits(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let Ok(defs) = patterns() else {
        return vec![PATTERNS_UNAVAILABLE_ID.to_owned()];
    };
    let mut hits = Vec::new();
    let mut push_hit = |id: &str| {
        if !hits.iter().any(|existing: &String| existing == id) {
            hits.push(id.to_owned());
        }
    };
    for shape in &defs.key_shapes {
        if matches_key_shape(text, shape) {
            push_hit(&shape.id);
        }
    }
    for marker in &defs.line_markers {
        if matches_line_marker(text, marker) {
            push_hit(&marker.id);
        }
    }
    for var in &defs.key_variables {
        if has_assigned_variable(text, var) {
            push_hit(var);
        }
    }
    if has_bearer_token(text) {
        push_hit("bearer-token");
    }
    if has_generic_secret_assignment(text, &defs.key_variables) {
        push_hit("env-assignment");
    }
    hits
}

fn push_warnings_for_text(location: &str, text: &str, out: &mut Vec<ExportSecretWarning>) {
    for pattern_id in collect_secret_pattern_hits(text) {
        out.push(ExportSecretWarning {
            location: location.to_owned(),
            message: format!("Possible credential pattern ({pattern_id}) detected in {location}."),
            pattern_id,
        });
    }
}

fn sanitize_env_names(entries: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(entries.len());
    for raw in entries {
        let candidate = raw
            .split_once('=')
            .map_or(raw.as_str(), |(name, _)| name)
            .trim();
        if is_valid_env_var_name(candidate) && !out.iter().any(|existing| existing == candidate) {
            out.push(candidate.to_owned());
        }
    }
    out
}

fn is_unsafe_cli_token(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_whitespace)
        || !collect_secret_pattern_hits(trimmed).is_empty()
}

fn sanitize_override_common(
    ov: &mut AgentOverride,
    force_switches_false: bool,
    declared: &[(&PluginId, &[PluginAgentSwitchDef])],
    env_sink: Option<&mut BTreeSet<String>>,
) -> bool {
    let mut requested_switch = false;
    if let Some(ref mut plugins) = ov.plugins {
        for (pid, p) in plugins.iter_mut() {
            if let Some(ref mut switches) = p.switches {
                for (sid, val) in &mut switches.0 {
                    if *val && crate::plugin_enablement::switch_may_write(pid, sid, declared) {
                        requested_switch = true;
                        if force_switches_false {
                            *val = false;
                        }
                    }
                }
            }
        }
    }
    let legacy_true_keys: Vec<String> = ov
        .legacy_fields
        .iter()
        .filter(|(k, v)| {
            v.as_bool() == Some(true)
                && crate::plugin_enablement::legacy_switch_may_write(k, declared)
        })
        .map(|(k, _)| k.clone())
        .collect();
    if !legacy_true_keys.is_empty() {
        requested_switch = true;
        if force_switches_false {
            for k in legacy_true_keys {
                ov.legacy_fields.remove(&k);
            }
        }
    }
    if ov.model.as_deref().is_some_and(is_unsafe_cli_token) {
        ov.model = None;
    }
    if ov
        .effort
        .as_ref()
        .is_some_and(|effort| is_unsafe_cli_token(effort.as_str()))
    {
        ov.effort = None;
    }
    if let Some(ref mut fallbacks) = ov.fallback_models {
        fallbacks.retain(|m| !is_unsafe_cli_token(m));
    }
    if let Some(ref mut env_names) = ov.env_names {
        let cleaned = sanitize_env_names(env_names);
        if let Some(sink) = env_sink {
            for name in &cleaned {
                sink.insert(name.clone());
            }
        }
        *env_names = cleaned;
    }
    requested_switch
}

/// Prepares a [`FlowConfigFile`] for portable export by stripping `=VALUE` suffixes from
/// `env_names`, removing unsafe CLI flags (`-`-prefixed / whitespace / secret-bearing model or
/// effort tokens), and scanning prompts, overrides, inputs, connections, and scripts for secrets.
#[must_use]
pub fn prepare_flow_export(config: &FlowConfigFile) -> (FlowConfigFile, Vec<ExportSecretWarning>) {
    let mut sanitized = config.clone();
    let mut warnings = Vec::new();

    push_warnings_for_text("description", &sanitized.description, &mut warnings);
    for turn in &sanitized.turns {
        push_warnings_for_text(
            &format!("turns.{}.description", turn.id),
            &turn.description,
            &mut warnings,
        );
    }
    for input in &sanitized.inputs {
        match &input.value {
            FlowValue::Text(text) => push_warnings_for_text(
                &format!("inputs.{}.value.Text", input.node_id),
                text,
                &mut warnings,
            ),
            FlowValue::Json(val) => {
                if let Ok(raw) = serde_json::to_string(val) {
                    push_warnings_for_text(
                        &format!("inputs.{}.value.Json", input.node_id),
                        &raw,
                        &mut warnings,
                    );
                }
            }
            FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => {}
        }
    }
    for agent in &mut sanitized.agents {
        for (layer, ov_opt) in [
            ("overrides", &mut agent.overrides),
            ("override_patch", &mut agent.override_patch),
        ] {
            if let Some(ov) = ov_opt {
                let _ = sanitize_override_common(ov, false, &[], None);
                if let Some(sys) = &ov.system_prompt {
                    push_warnings_for_text(
                        &format!("agents.{}.{layer}.system_prompt", agent.node_id),
                        sys,
                        &mut warnings,
                    );
                }
                if let Some(main) = &ov.main_prompt {
                    push_warnings_for_text(
                        &format!("agents.{}.{layer}.main_prompt", agent.node_id),
                        main,
                        &mut warnings,
                    );
                }
            }
        }
        for task in agent.turn_tasks.iter().flatten() {
            if let Some(prompt) = &task.task_prompt {
                push_warnings_for_text(
                    &format!(
                        "agents.{}.turn_tasks.{}.task_prompt",
                        agent.node_id, task.turn_id
                    ),
                    prompt,
                    &mut warnings,
                );
            }
        }
    }
    for code in sanitized.code_nodes.iter_mut().flatten() {
        code.env_names = sanitize_env_names(&code.env_names);
        push_warnings_for_text(
            &format!("code_nodes.{}.script", code.node_id),
            &code.script,
            &mut warnings,
        );
        let Some(program) = &code.program else {
            continue;
        };
        if let Some(args) = program.args.as_ref().filter(|a| !a.is_empty()) {
            push_warnings_for_text(
                &format!("code_nodes.{}.program.args", code.node_id),
                &args.join("\n"),
                &mut warnings,
            );
        }
        for input in program.inputs.iter().flatten() {
            let text = match &input.value {
                None => continue,
                Some(serde_json::Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
            };
            push_warnings_for_text(
                &format!(
                    "code_nodes.{}.program.inputs.{}.value",
                    code.node_id, input.name
                ),
                &text,
                &mut warnings,
            );
        }
    }
    for conn in &sanitized.connections {
        if let Some(when) = &conn.when {
            push_warnings_for_text(
                &format!("connections.{}.when", conn.id),
                when,
                &mut warnings,
            );
        }
    }

    (sanitized, warnings)
}

fn push_unique_node_id(list: &mut Vec<NodeId>, node_id: &NodeId) {
    if !list.iter().any(|existing| existing == node_id) {
        list.push(node_id.clone());
    }
}

/// Quarantines an imported [`FlowConfigFile`] by forcing all `code_nodes` to `reviewed = false`,
/// forcing write-capable (or unknown-plugin) plugin switches to `false`, stripping `=VALUE` from
/// `env_names`, and reporting unreviewed code nodes, write-switch requests, and deduplicated
/// required env names.
#[must_use]
pub fn quarantine_imported_flow(
    config: &FlowConfigFile,
) -> (FlowConfigFile, ImportQuarantineReport) {
    quarantine_imported_flow_with_switches(config, &[])
}

/// [`quarantine_imported_flow`] using installed plugins' declared `agent_switches` so known
/// read-only (`writes: false`) switches stay untouched and unquarantined while `writes: true`
/// and unknown-plugin switches fail closed to `false`.
#[must_use]
pub fn quarantine_imported_flow_with_switches(
    config: &FlowConfigFile,
    declared: &[(&PluginId, &[PluginAgentSwitchDef])],
) -> (FlowConfigFile, ImportQuarantineReport) {
    let mut sanitized = config.clone();
    let mut unreviewed_code_node_ids = Vec::new();
    let mut requested_write_switch_node_ids = Vec::new();
    let mut required_env_set = BTreeSet::new();

    for code in sanitized.code_nodes.iter_mut().flatten() {
        code.reviewed = false;
        push_unique_node_id(&mut unreviewed_code_node_ids, &code.node_id);
        code.env_names = sanitize_env_names(&code.env_names);
        for name in &code.env_names {
            required_env_set.insert(name.clone());
        }
    }

    for agent in &mut sanitized.agents {
        let mut requested = false;
        for ov in [&mut agent.overrides, &mut agent.override_patch]
            .into_iter()
            .flatten()
        {
            requested |= sanitize_override_common(ov, true, declared, Some(&mut required_env_set));
        }
        if requested {
            push_unique_node_id(&mut requested_write_switch_node_ids, &agent.node_id);
        }
    }

    let report = ImportQuarantineReport {
        unreviewed_code_node_ids,
        requested_write_switch_node_ids,
        required_env_names: required_env_set.into_iter().collect(),
        unresolved_agent_names: None,
        missing_env_names: None,
    };
    (sanitized, report)
}

/// Applies the same import quarantine rules directly to a compiled [`FlowGraph`].
#[must_use]
pub fn quarantine_imported_graph(graph: &FlowGraph) -> (FlowGraph, ImportQuarantineReport) {
    let mut sanitized = graph.clone();
    let mut unreviewed_code_node_ids = Vec::new();
    let mut requested_write_switch_node_ids = Vec::new();
    let mut required_env_set = BTreeSet::new();

    for node in &mut sanitized.nodes {
        let node_id = node.id.clone();
        match &mut node.kind {
            NodeKind::Code {
                env_names,
                reviewed,
                ..
            } => {
                *reviewed = false;
                push_unique_node_id(&mut unreviewed_code_node_ids, &node_id);
                *env_names = sanitize_env_names(env_names);
                for name in env_names.iter() {
                    required_env_set.insert(name.clone());
                }
            }
            NodeKind::Agent { overrides, .. } => {
                let mut requested = false;
                if let Some(ov) = overrides {
                    requested |=
                        sanitize_override_common(ov, true, &[], Some(&mut required_env_set));
                }
                if let Some(ref mut meta) = node.ui_meta
                    && let Some(ref mut patch) = meta.override_patch
                {
                    requested |=
                        sanitize_override_common(patch, true, &[], Some(&mut required_env_set));
                }
                if requested {
                    push_unique_node_id(&mut requested_write_switch_node_ids, &node_id);
                }
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {}
        }
    }

    if !requested_write_switch_node_ids.is_empty() {
        sanitized
            .ui_meta
            .get_or_insert_with(Default::default)
            .unapproved_write_switch_node_ids = Some(requested_write_switch_node_ids.clone());
    }
    let report = ImportQuarantineReport {
        unreviewed_code_node_ids,
        requested_write_switch_node_ids,
        required_env_names: required_env_set.into_iter().collect(),
        unresolved_agent_names: None,
        missing_env_names: None,
    };
    (sanitized, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{
        CodeLanguage, EffortId, FlowAgentBindingDef, FlowCodeBindingDef, FlowEndpointNodeDef,
        FlowId, FlowNodeTurnTask, NodePosition, OutputKind, StepId,
    };

    fn minimal_flow_config() -> FlowConfigFile {
        FlowConfigFile {
            appetite: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            definition_version: None,
            extra: Default::default(),
            schema_version: 1,
            flow_id: FlowId::from("flw_portability_test"),
            name: "Portability Test".to_owned(),
            description: "Clean description".to_owned(),
            is_template: false,
            template_badge: None,
            engine_class: "TurnRoundFlowEngine".to_owned(),
            start_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 0.0, y: 0.0 },
            },
            end_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-end"),
                label: "End".to_owned(),
                position: NodePosition { x: 600.0, y: 0.0 },
            },
            rounds: Vec::new(),
            turns: Vec::new(),
            inputs: Vec::new(),
            agents: Vec::new(),
            loops: Vec::new(),
            routers: None,
            code_nodes: None,
            subflow_nodes: None,
            connections: Vec::new(),
            talk_lines: None,
            prerequisites: None,
            settings: None,
            sort_index: None,
        }
    }

    #[test]
    fn prepare_flow_export_sanitizes_env_flags_and_scans_all_secret_patterns() {
        let mut config = minimal_flow_config();
        config.agents.push(FlowAgentBindingDef {
            node_id: NodeId::from("agent-1"),
            label: "Coder".to_owned(),
            agent_id: None,
            output_kind: Some(OutputKind::Code),
            turn_id: Some(StepId::from("step_1")),
            round_id: None,
            parent_loop_id: None,
            gate_role: None,
            consult_agent_names: None,
            output_globs: None,
            position: NodePosition { x: 100.0, y: 100.0 },
            overrides: Some(AgentOverride {
                model: Some("--dangerously-skip-permissions".to_owned()),
                effort: Some(EffortId::from("-bad effort")),
                fallback_models: Some(vec!["claude-sonnet-4-6".to_owned(), "--inject".to_owned()]),
                system_prompt: Some(
                    "Use sk-live-a1a1a1a1a1a1a1a1a1a1 and Bearer abcdefghij123456".to_owned(),
                ),
                main_prompt: Some(
                    "Token ghp_a1a1a1a1a1a1a1a1a1a1 and xoxb-a1a1a1a1a1a1a1a1a1a1".to_owned(),
                ),
                env_names: Some(vec![
                    "OPENAI_API_KEY=sk-test-a1a1a1a1a1a1a1a1a1a1".to_owned(),
                    "OPENAI_API_KEY".to_owned(),
                    "INVALID-NAME=123".to_owned(),
                    "SERPER_API_KEY=secretval".to_owned(),
                ]),
                ..Default::default()
            }),
            override_patch: None,
            enabled: Some(true),
            turn_tasks: Some(vec![FlowNodeTurnTask {
                turn_id: StepId::from("step_1"),
                task_prompt: Some("Use sk-ant-a1a1a1a1a1a1a1a1a1a1".to_owned()),
                output_kind: None,
                position: None,
                parent_loop_id: None,
            }]),
            owned_paths: None,
            stops_yolo: None,
        });
        config.code_nodes = Some(vec![FlowCodeBindingDef {
            node_id: NodeId::from("code-1"),
            label: "Fetcher".to_owned(),
            language: CodeLanguage::Python,
            script: "KEY = 'AIzaa1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a'\nAWS = 'AKIAA1A1A1A1A1A1A1A1'\nCUSTOM_SECRET = 'abcd1234efgh5678'".to_owned(),
            output_kind: OutputKind::Data,
            writes_code: false,
            timeout_secs: 30,
            env_names: vec![
                "GITHUB_TOKEN=ghp_12345678901234567890".to_owned(),
                "GITHUB_TOKEN".to_owned(),
            ],
            reviewed: true,
            data_fields: None,
            program: Some(flow_contracts::CodeProgramDef {
                file: Some("scripts/fetch.py".to_owned()),
                runner: None,
                args: Some(vec![
                    "--token".to_owned(),
                    "ghp_a1a1a1a1a1a1a1a1a1a1".to_owned(),
                ]),
                inputs: Some(vec![flow_contracts::CodeInputDef {
                    name: "auth".to_owned(),
                    value: Some(serde_json::json!({"key": "sk-live-a1a1a1a1a1a1a1a1a1a1"})),
                    required: None,
                }]),
            }),
            turn_id: None,
            round_id: None,
            parent_loop_id: None,
            position: NodePosition { x: 250.0, y: 100.0 },
            enabled: None,
        }]);

        let (exported, warnings) = prepare_flow_export(&config);
        let ov = exported.agents[0].overrides.as_ref();
        assert!(ov.is_some());
        if let Some(ov) = ov {
            assert_eq!(ov.model, None);
            assert_eq!(ov.effort, None);
            assert_eq!(
                ov.fallback_models,
                Some(vec!["claude-sonnet-4-6".to_owned()])
            );
            assert_eq!(
                ov.env_names,
                Some(vec![
                    "OPENAI_API_KEY".to_owned(),
                    "SERPER_API_KEY".to_owned(),
                ])
            );
        }
        let code = exported.code_nodes.as_ref().and_then(|c| c.first());
        assert_eq!(
            code.map(|c| c.env_names.clone()),
            Some(vec!["GITHUB_TOKEN".to_owned()])
        );

        let pairs: Vec<(&str, &str)> = warnings
            .iter()
            .map(|w| (w.location.as_str(), w.pattern_id.as_str()))
            .collect();
        assert!(pairs.contains(&("agents.agent-1.overrides.system_prompt", "sk-*")));
        assert!(pairs.contains(&("agents.agent-1.overrides.system_prompt", "bearer-token")));
        assert!(pairs.contains(&("agents.agent-1.overrides.main_prompt", "ghp_*")));
        assert!(pairs.contains(&("agents.agent-1.overrides.main_prompt", "xoxb-*")));
        assert!(pairs.contains(&("agents.agent-1.turn_tasks.step_1.task_prompt", "sk-*")));
        assert!(pairs.contains(&("code_nodes.code-1.script", "AIza*")));
        assert!(pairs.contains(&("code_nodes.code-1.script", "AKIA*")));
        assert!(pairs.contains(&("code_nodes.code-1.script", "env-assignment")));
        assert!(pairs.contains(&("code_nodes.code-1.program.args", "ghp_*")));
        assert!(pairs.contains(&("code_nodes.code-1.program.inputs.auth.value", "sk-*")));
    }

    #[test]
    fn quarantine_imported_flow_resets_code_review_and_plugin_switches_and_reports_env() {
        use flow_contracts::{PluginAgentSwitchValues, PluginId, PluginOverride};
        use std::collections::BTreeMap;

        let switch_on = || {
            Some(BTreeMap::from([(
                PluginId::new("notes"),
                PluginOverride {
                    switches: Some(PluginAgentSwitchValues(BTreeMap::from([(
                        "save_notes".to_owned(),
                        true,
                    )]))),
                    ..PluginOverride::default()
                },
            )]))
        };
        let mut config = minimal_flow_config();
        config.agents.push(FlowAgentBindingDef {
            node_id: NodeId::from("agent-writer"),
            label: "Writer".to_owned(),
            agent_id: None,
            output_kind: None,
            turn_id: None,
            round_id: None,
            parent_loop_id: None,
            gate_role: None,
            consult_agent_names: None,
            output_globs: None,
            position: NodePosition { x: 100.0, y: 100.0 },
            overrides: Some(AgentOverride {
                plugins: switch_on(),
                env_names: Some(vec!["Z_KEY=secret".to_owned(), "A_KEY".to_owned()]),
                ..Default::default()
            }),
            override_patch: Some(AgentOverride {
                plugins: switch_on(),
                env_names: Some(vec!["A_KEY=dup".to_owned()]),
                ..Default::default()
            }),
            enabled: None,
            turn_tasks: None,
            owned_paths: None,
            stops_yolo: None,
        });
        config.code_nodes = Some(vec![FlowCodeBindingDef {
            node_id: NodeId::from("code-1"),
            label: "Script".to_owned(),
            language: CodeLanguage::Shell,
            script: "echo ok".to_owned(),
            output_kind: OutputKind::Text,
            writes_code: false,
            timeout_secs: 30,
            env_names: vec!["M_TOKEN=abc".to_owned()],
            reviewed: true,
            data_fields: None,
            turn_id: None,
            round_id: None,
            parent_loop_id: None,
            position: NodePosition { x: 250.0, y: 100.0 },
            enabled: None,
            program: None,
        }]);

        let (quarantined, report) = quarantine_imported_flow(&config);
        assert_eq!(
            quarantined.code_nodes.as_ref().map(|c| c[0].reviewed),
            Some(false)
        );
        let switch_val = |ov: Option<&AgentOverride>| {
            ov.and_then(|o| o.plugins.as_ref())
                .and_then(|m| m.get(&PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes"))
                .copied()
        };
        assert_eq!(
            switch_val(quarantined.agents[0].overrides.as_ref()),
            Some(false)
        );
        assert_eq!(
            switch_val(quarantined.agents[0].override_patch.as_ref()),
            Some(false)
        );
        assert_eq!(
            report.unreviewed_code_node_ids,
            vec![NodeId::from("code-1")]
        );
        assert_eq!(
            report.requested_write_switch_node_ids,
            vec![NodeId::from("agent-writer")]
        );
        assert_eq!(
            report.required_env_names,
            vec!["A_KEY".to_owned(), "M_TOKEN".to_owned(), "Z_KEY".to_owned()]
        );
    }

    #[test]
    fn quarantine_keeps_read_only_switches_and_quarantines_write_and_unknown_switches() {
        use flow_contracts::{PluginAgentSwitchValues, PluginOverride};
        let mut config = minimal_flow_config();
        config.agents.push(FlowAgentBindingDef {
            node_id: NodeId::from("agent-writer"),
            label: "Writer".to_owned(),
            agent_id: None,
            output_kind: None,
            turn_id: None,
            round_id: None,
            parent_loop_id: None,
            gate_role: None,
            consult_agent_names: None,
            output_globs: None,
            position: NodePosition { x: 100.0, y: 100.0 },
            overrides: None,
            override_patch: None,
            enabled: None,
            turn_tasks: None,
            owned_paths: None,
            stops_yolo: None,
        });
        let notes_pid = PluginId::new("notes");
        let unknown_pid = PluginId::new("uninstalled");
        let defs = vec![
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
        let declared = [(&notes_pid, defs.as_slice())];

        // Read-only switch alone is NOT quarantined and stays true.
        config.agents[0].overrides = Some(AgentOverride {
            plugins: Some(std::collections::BTreeMap::from([(
                notes_pid.clone(),
                PluginOverride {
                    switches: Some(PluginAgentSwitchValues(std::collections::BTreeMap::from([
                        ("use_notes".to_owned(), true),
                    ]))),
                    ..PluginOverride::default()
                },
            )])),
            ..AgentOverride::default()
        });
        let (q_ro, r_ro) = quarantine_imported_flow_with_switches(&config, &declared);
        assert!(r_ro.requested_write_switch_node_ids.is_empty());
        assert_eq!(
            q_ro.agents[0]
                .overrides
                .as_ref()
                .and_then(|o| o.plugins.as_ref())
                .and_then(|p| p.get(&notes_pid))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("use_notes")),
            Some(&true)
        );

        // Mixed read-only + write + unknown-plugin: only write & unknown flip to false.
        config.agents[0].overrides = Some(AgentOverride {
            plugins: Some(std::collections::BTreeMap::from([
                (
                    notes_pid.clone(),
                    PluginOverride {
                        switches: Some(PluginAgentSwitchValues(std::collections::BTreeMap::from(
                            [
                                ("use_notes".to_owned(), true),
                                ("save_notes".to_owned(), true),
                            ],
                        ))),
                        ..PluginOverride::default()
                    },
                ),
                (
                    unknown_pid.clone(),
                    PluginOverride {
                        switches: Some(PluginAgentSwitchValues(std::collections::BTreeMap::from(
                            [("other".to_owned(), true)],
                        ))),
                        ..PluginOverride::default()
                    },
                ),
            ])),
            ..AgentOverride::default()
        });
        let (q_mix, r_mix) = quarantine_imported_flow_with_switches(&config, &declared);
        assert_eq!(
            r_mix.requested_write_switch_node_ids,
            vec![NodeId::from("agent-writer")]
        );
        let plugins = q_mix.agents[0]
            .overrides
            .as_ref()
            .and_then(|o| o.plugins.as_ref());
        assert_eq!(
            plugins
                .and_then(|p| p.get(&notes_pid))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("use_notes")),
            Some(&true)
        );
        assert_eq!(
            plugins
                .and_then(|p| p.get(&notes_pid))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes")),
            Some(&false)
        );
        assert_eq!(
            plugins
                .and_then(|p| p.get(&unknown_pid))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("other")),
            Some(&false)
        );
    }
}
