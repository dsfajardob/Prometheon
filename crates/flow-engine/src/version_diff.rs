//! Pure comparison of two saved definitions (FTR-VERSIONS): a structural diff with readable field
//! paths and one plain sentence that says what changed. Decisions only: no I/O.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::VersionDiffEntry;
use serde_json::Value;

const MAX_SUBTREE_CHARS: usize = 400;
const MAX_NAMED_AREAS: usize = 3;

const AGENT_AREAS: &[(&str, &str)] = &[
    ("name", "the name"),
    ("role", "the role"),
    ("system_prompt", "the system prompt"),
    ("main_prompt", "the main prompt"),
    ("model", "the model"),
    ("effort", "the effort"),
    ("fallback_models", "fallback models"),
    ("fallback_when_judging", "fallback models"),
    ("tools", "tools"),
    ("output_contract", "the output"),
    ("output_kind", "the output"),
    ("budgets", "limits"),
];

const FLOW_AREAS: &[(&str, &str)] = &[
    ("agents", "updated agents in steps"),
    ("loops", "updated loops"),
    ("rounds", "updated rounds"),
    ("connections", "updated connections"),
    ("inputs", "updated inputs"),
    ("settings", "updated flow settings"),
];

/// Computes a deterministic, symmetric structural diff between two stored JSON definitions.
///
/// Objects are matched by key (`a.b`), arrays of objects where every element has a unique
/// non-empty string `id` are matched by that `id` (`steps[<id>].name`), and all other arrays are
/// matched by index (`tags[2]`). Entries are sorted by `field`.
#[must_use]
pub fn diff_definitions(before: &Value, after: &Value) -> Vec<VersionDiffEntry> {
    let mut entries = Vec::new();
    walk_values("", before, after, &mut entries);
    entries.sort_by(|left, right| left.field.cmp(&right.field));
    entries
}

/// Summarizes agent definition diff entries as one plain sentence in workflow terms.
#[must_use]
pub fn summarize_agent_diff(entries: &[VersionDiffEntry]) -> String {
    if entries.is_empty() {
        return "No changes.".to_string();
    }
    let keys = entries.iter().map(|entry| top_level_key(&entry.field));
    let areas = collect_mapped_areas(keys, AGENT_AREAS, "other settings");
    format!("Changed {}.", join_clauses(&areas))
}

/// Summarizes flow definition diff entries as one plain sentence in workflow terms.
#[must_use]
pub fn summarize_flow_diff(entries: &[VersionDiffEntry]) -> String {
    if entries.is_empty() {
        return "No changes.".to_string();
    }

    let (mut added, mut removed, mut renamed, mut step_detail) = (0usize, 0usize, 0usize, false);
    let mut non_step_keys = Vec::new();

    for entry in entries {
        match classify_step_entry(entry) {
            Some(StepChange::Added) => added += 1,
            Some(StepChange::Removed) => removed += 1,
            Some(StepChange::Renamed) => renamed += 1,
            Some(StepChange::Detail) => step_detail = true,
            None => non_step_keys.push(top_level_key(&entry.field)),
        }
    }

    let mut owned: Vec<String> = Vec::new();
    if added > 0 {
        owned.push(step_count_phrase("added", added));
    }
    if removed > 0 {
        owned.push(step_count_phrase("removed", removed));
    }
    if renamed > 0 {
        owned.push(step_count_phrase("renamed", renamed));
    }
    if step_detail {
        owned.push("updated step details".to_string());
    }
    for area in collect_mapped_areas(
        non_step_keys.into_iter(),
        FLOW_AREAS,
        "updated flow settings",
    ) {
        owned.push(area.to_string());
    }

    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    format!("{}.", capitalize_first(&join_clauses(&refs)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepChange {
    Added,
    Removed,
    Renamed,
    Detail,
}

fn classify_step_entry(entry: &VersionDiffEntry) -> Option<StepChange> {
    let field = entry.field.as_str();
    if let Some(after_open) = field
        .strip_prefix("turns[")
        .or_else(|| field.strip_prefix("steps["))
    {
        if let Some((_, suffix)) = after_open.split_once("].") {
            return Some(if suffix == "title" || suffix == "name" {
                StepChange::Renamed
            } else {
                StepChange::Detail
            });
        }
        if after_open.ends_with(']') {
            return Some(match (&entry.before, &entry.after) {
                (None, Some(_)) => StepChange::Added,
                (Some(_), None) => StepChange::Removed,
                (Some(_), Some(_)) | (None, None) => StepChange::Detail,
            });
        }
        return Some(StepChange::Detail);
    }
    (field == "turns" || field == "steps").then_some(StepChange::Detail)
}

fn collect_mapped_areas<'a>(
    keys: impl Iterator<Item = &'a str>,
    table: &[(&str, &'static str)],
    fallback: &'static str,
) -> Vec<&'static str> {
    let mut matched = BTreeSet::new();
    let mut has_fallback = false;
    for key in keys {
        if let Some((_, label)) = table.iter().find(|(prefix, _)| *prefix == key) {
            matched.insert(*label);
        } else {
            has_fallback = true;
        }
    }

    let mut ordered = Vec::new();
    for (_, label) in table {
        if matched.contains(label) && !ordered.contains(label) {
            ordered.push(*label);
        }
    }
    if has_fallback && !ordered.contains(&fallback) {
        ordered.push(fallback);
    }
    ordered
}

fn walk_values(path: &str, before: &Value, after: &Value, out: &mut Vec<VersionDiffEntry>) {
    if before == after {
        return;
    }

    match (before, after) {
        (Value::Object(before_map), Value::Object(after_map)) => {
            let keys: BTreeSet<&str> = before_map
                .keys()
                .chain(after_map.keys())
                .map(String::as_str)
                .collect();
            for key in keys {
                let child = if path.is_empty() {
                    key.to_string()
                } else {
                    format!("{path}.{key}")
                };
                diff_pair(child, before_map.get(key), after_map.get(key), out);
            }
        }
        (Value::Array(before_arr), Value::Array(after_arr)) => {
            if let (Some(b_map), Some(a_map)) = (index_by_id(before_arr), index_by_id(after_arr)) {
                let ids: BTreeSet<&str> = b_map.keys().chain(a_map.keys()).copied().collect();
                for id in ids {
                    diff_pair(
                        format!("{path}[{id}]"),
                        b_map.get(id).copied(),
                        a_map.get(id).copied(),
                        out,
                    );
                }
            } else {
                for index in 0..before_arr.len().max(after_arr.len()) {
                    diff_pair(
                        format!("{path}[{index}]"),
                        before_arr.get(index),
                        after_arr.get(index),
                        out,
                    );
                }
            }
        }
        (
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_),
        ) => {
            out.push(VersionDiffEntry {
                field: path.to_string(),
                before: Some(render_leaf(before)),
                after: Some(render_leaf(after)),
            });
        }
    }
}

fn diff_pair(
    path: String,
    before: Option<&Value>,
    after: Option<&Value>,
    out: &mut Vec<VersionDiffEntry>,
) {
    match (before, after) {
        (Some(b_val), Some(a_val)) => walk_values(&path, b_val, a_val, out),
        (Some(b_val), None) => out.push(VersionDiffEntry {
            field: path,
            before: Some(render_subtree(b_val)),
            after: None,
        }),
        (None, Some(a_val)) => out.push(VersionDiffEntry {
            field: path,
            before: None,
            after: Some(render_subtree(a_val)),
        }),
        (None, None) => {}
    }
}

fn index_by_id(items: &[Value]) -> Option<BTreeMap<&str, &Value>> {
    let mut map = BTreeMap::new();
    for item in items {
        let Value::Object(obj) = item else {
            return None;
        };
        let Some(Value::String(id)) = obj.get("id") else {
            return None;
        };
        if id.is_empty() || map.insert(id.as_str(), item).is_some() {
            return None;
        }
    }
    Some(map)
}

fn render_leaf(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null | Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::Array(_) | Value::Object(_) => render_subtree(value),
    }
}

fn render_subtree(value: &Value) -> String {
    let raw = value.to_string();
    let mut chars = raw.chars();
    let prefix: String = chars.by_ref().take(MAX_SUBTREE_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn top_level_key(path: &str) -> &str {
    path.split(['.', '[']).next().unwrap_or(path)
}

fn step_count_phrase(verb: &str, count: usize) -> String {
    if count == 1 {
        format!("{verb} 1 step")
    } else {
        format!("{verb} {count} steps")
    }
}

fn join_clauses(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first, second] => format!("{first} and {second}"),
        [first, second, third] => format!("{first}, {second}, and {third}"),
        _ => {
            let head = &items[..MAX_NAMED_AREAS];
            let extra = items.len() - MAX_NAMED_AREAS;
            let tail = if extra == 1 {
                "1 other change".to_string()
            } else {
                format!("{extra} other changes")
            };
            format!("{}, {}, {}, and {tail}", head[0], head[1], head[2])
        }
    }
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(text.len());
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::VersionDiffEntry;
    use serde_json::{Value, json};

    use super::{MAX_SUBTREE_CHARS, diff_definitions, summarize_agent_diff, summarize_flow_diff};

    fn with_patch(base: &Value, patch: Value) -> Value {
        let mut next = base.clone();
        if let (Value::Object(dst), Value::Object(src)) = (&mut next, patch) {
            for (key, value) in src {
                dst.insert(key, value);
            }
        }
        next
    }

    #[test]
    fn diff_definitions_table_cases() {
        let long_before = "alpha ".repeat(120);
        let long_after = "beta ".repeat(120);

        let cases: &[(&str, Value, Value, Vec<VersionDiffEntry>)] = &[
            (
                "no change",
                json!({"name": "Worker", "tags": ["a", "b"]}),
                json!({"name": "Worker", "tags": ["a", "b"]}),
                vec![],
            ),
            (
                "one scalar",
                json!({"budgets": {"max_turns": 4}}),
                json!({"budgets": {"max_turns": 8}}),
                vec![VersionDiffEntry {
                    field: "budgets.max_turns".to_string(),
                    before: Some("4".to_string()),
                    after: Some("8".to_string()),
                }],
            ),
            (
                "long text kept whole",
                json!({"system_prompt": long_before}),
                json!({"system_prompt": long_after}),
                vec![VersionDiffEntry {
                    field: "system_prompt".to_string(),
                    before: Some(long_before.clone()),
                    after: Some(long_after.clone()),
                }],
            ),
            (
                "added and removed keys",
                json!({"kept": true, "removed": {"flag": 1}}),
                json!({"kept": true, "added": {"flag": 2}}),
                vec![
                    VersionDiffEntry {
                        field: "added".to_string(),
                        before: None,
                        after: Some("{\"flag\":2}".to_string()),
                    },
                    VersionDiffEntry {
                        field: "removed".to_string(),
                        before: Some("{\"flag\":1}".to_string()),
                        after: None,
                    },
                ],
            ),
            (
                "id array reorder gives no entries",
                json!({"steps": [{"id": "s1", "name": "Plan"}, {"id": "s2", "name": "Build"}]}),
                json!({"steps": [{"id": "s2", "name": "Build"}, {"id": "s1", "name": "Plan"}]}),
                vec![],
            ),
            (
                "id array rename gives one entry",
                json!({"steps": [{"id": "s1", "name": "Plan"}, {"id": "s2", "name": "Build"}]}),
                json!({"steps": [{"id": "s2", "name": "Build"}, {"id": "s1", "name": "Design"}]}),
                vec![VersionDiffEntry {
                    field: "steps[s1].name".to_string(),
                    before: Some("Plan".to_string()),
                    after: Some("Design".to_string()),
                }],
            ),
            (
                "index array diff",
                json!({"tags": ["fast", "safe"]}),
                json!({"tags": ["fast", "strict", "extra"]}),
                vec![
                    VersionDiffEntry {
                        field: "tags[1]".to_string(),
                        before: Some("safe".to_string()),
                        after: Some("strict".to_string()),
                    },
                    VersionDiffEntry {
                        field: "tags[2]".to_string(),
                        before: None,
                        after: Some("\"extra\"".to_string()),
                    },
                ],
            ),
        ];

        for (label, before, after, expected) in cases {
            let forward = diff_definitions(before, after);
            assert_eq!(&forward, expected, "case {label}");
            let flipped: Vec<VersionDiffEntry> = forward
                .iter()
                .map(|entry| VersionDiffEntry {
                    field: entry.field.clone(),
                    before: entry.after.clone(),
                    after: entry.before.clone(),
                })
                .collect();
            assert_eq!(diff_definitions(after, before), flipped, "symmetry {label}");
        }

        let big = diff_definitions(&json!({}), &json!({"blob": {"text": "x".repeat(500)}}));
        let rendered = big[0].after.as_deref().unwrap_or_default();
        assert_eq!(rendered.chars().count(), MAX_SUBTREE_CHARS + 1);
        assert!(rendered.ends_with('…'));
    }

    #[test]
    fn summarize_agent_diff_table_cases() {
        let base = json!({
            "name": "Worker", "role": "Builder", "system_prompt": "Follow spec.",
            "main_prompt": "Build it.", "model": "m-1", "effort": "medium",
            "fallback_models": ["m-2"], "tools": {"read": true, "shell": false},
            "output_contract": {"kind": "code"}, "budgets": {"max_turns": 6}, "icon_color": "blue"
        });
        let cases = [
            ("no change", json!({}), "No changes."),
            (
                "one change",
                json!({"system_prompt": "Follow strictly."}),
                "Changed the system prompt.",
            ),
            (
                "two changes",
                json!({"system_prompt": "New.", "model": "m-2"}),
                "Changed the system prompt and the model.",
            ),
            (
                "four areas (singular other)",
                json!({"name": "W2", "role": "R2", "model": "m-2", "effort": "high"}),
                "Changed the name, the role, the model, and 1 other change.",
            ),
            (
                "many areas",
                json!({"name": "W2", "role": "R2", "system_prompt": "X", "tools": {"shell": true}, "budgets": {"max_turns": 9}, "icon_color": "green"}),
                "Changed the name, the role, the system prompt, and 3 other changes.",
            ),
        ];
        for (label, patch, expected) in cases {
            let after = with_patch(&base, patch);
            assert_eq!(
                summarize_agent_diff(&diff_definitions(&base, &after)),
                expected,
                "{label}"
            );
        }
        let edited = with_patch(&base, json!({"system_prompt": "New.", "model": "m-2"}));
        assert_eq!(
            summarize_agent_diff(&diff_definitions(&edited, &base)),
            "Changed the system prompt and the model."
        );
    }

    #[test]
    fn summarize_flow_diff_table_cases() {
        let base = json!({
            "name": "Delivery Flow",
            "turns": [{"id": "s1", "title": "Design"}, {"id": "s2", "title": "Verify"}],
            "agents": [{"node_id": "a1", "label": "Worker A"}],
            "loops": [{"node_id": "l1", "policy": {"max_iterations": 3}}],
            "rounds": [{"id": "r1", "title": "Round 1"}],
            "connections": [{"id": "c1", "from_node": "a1", "to_node": "l1"}],
            "settings": {"max_rounds": 4}
        });
        let cases = [
            ("no change", json!({}), "No changes."),
            (
                "add and rename step",
                json!({"turns": [{"id": "s1", "title": "Plan"}, {"id": "s2", "title": "Verify"}, {"id": "s3", "title": "Ship"}]}),
                "Added 1 step and renamed 1 step.",
            ),
            ("remove two steps", json!({"turns": []}), "Removed 2 steps."),
            (
                "many flow areas",
                json!({"turns": [{"id": "s1", "title": "Plan", "description": "New"}, {"id": "s3", "title": "Ship"}], "agents": [{"node_id": "a1", "label": "Worker B"}], "loops": [{"node_id": "l1", "policy": {"max_iterations": 5}}], "rounds": [{"id": "r1", "title": "R2"}], "connections": [], "settings": {"max_rounds": 6}}),
                "Added 1 step, removed 1 step, renamed 1 step, and 6 other changes.",
            ),
        ];
        for (label, patch, expected) in cases {
            let after = with_patch(&base, patch);
            assert_eq!(
                summarize_flow_diff(&diff_definitions(&base, &after)),
                expected,
                "{label}"
            );
        }
        let edited = with_patch(
            &base,
            json!({"turns": [{"id": "s1", "title": "Plan"}, {"id": "s2", "title": "Verify"}, {"id": "s3", "title": "Ship"}]}),
        );
        assert_eq!(
            summarize_flow_diff(&diff_definitions(&edited, &base)),
            "Removed 1 step and renamed 1 step."
        );
    }
}
