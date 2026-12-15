#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

mod embedded_fallback {
    include!(concat!(env!("OUT_DIR"), "/embedded_definitions.rs"));
}

/// Returns the canonical sort key for a declarative definition: entries with an explicit
/// `sort_index` come first in ascending order, followed by entries without one, with ties
/// broken deterministically by ascending `id`.
#[must_use]
pub fn definition_sort_key(sort_index: Option<u32>, id: &str) -> (bool, u32, &str) {
    match sort_index {
        Some(idx) => (false, idx, id),
        None => (true, 0, id),
    }
}

/// Resolves the external `definitions/` root directory dynamically:
/// 1. `FLOW_DEFINITIONS_DIR` env var if set and an existing directory;
/// 2. `{CARGO_MANIFEST_DIR}/../../definitions` if an existing directory;
/// 3. `{cwd}/definitions` if an existing directory.
#[must_use]
pub fn resolve_definitions_root() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("FLOW_DEFINITIONS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }

    let manifest_candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");
    if manifest_candidate.is_dir() {
        return Some(manifest_candidate);
    }

    if let Ok(cwd) = std::env::current_dir() {
        let cwd_candidate = cwd.join("definitions");
        if cwd_candidate.is_dir() {
            return Some(cwd_candidate);
        }
    }

    None
}

fn read_json_dir_sync(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut files: Vec<(String, String)> = Vec::new();
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(contents) => files.push((name_str.into_owned(), contents)),
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "failed to read definition json file");
            }
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn load_definition_entries_from(
    custom_root: Option<&Path>,
    subdir: &str,
    embedded: &[(&str, &str)],
) -> Vec<(String, String)> {
    if let Some(root) = custom_root {
        let dir = root.join(subdir);
        if dir.is_dir() {
            return read_json_dir_sync(&dir);
        }
    }

    if let Some(root) = resolve_definitions_root() {
        let dir = root.join(subdir);
        if dir.is_dir() {
            return read_json_dir_sync(&dir);
        }
    }

    embedded
        .iter()
        .map(|(name, body)| ((*name).to_owned(), (*body).to_owned()))
        .collect()
}

/// Loads raw `(filename, json)` entries for agent definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_agent_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "agents", embedded_fallback::AGENTS)
}

/// Loads raw `(filename, json)` entries for flow template definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_flow_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "flows", embedded_fallback::FLOWS)
}

/// Loads raw `(filename, json)` entries for session template definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_session_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "sessions", embedded_fallback::SESSIONS)
}

/// Loads raw `(filename, json)` entries for agent definitions from disk or embedded fallback.
#[must_use]
pub fn load_agent_definition_entries() -> Vec<(String, String)> {
    load_agent_definition_entries_from(None)
}

/// Loads raw `(filename, json)` entries for flow template definitions from disk or embedded fallback.
#[must_use]
pub fn load_flow_definition_entries() -> Vec<(String, String)> {
    load_flow_definition_entries_from(None)
}

/// Loads raw `(filename, json)` entries for session template definitions from disk or embedded fallback.
#[must_use]
pub fn load_session_definition_entries() -> Vec<(String, String)> {
    load_session_definition_entries_from(None)
}

/// Parses and validates `(file_name, raw_json)` definition entries, skipping any entry with
/// forbidden secrets, malformed JSON, or validation errors (logging a warning for each).
#[must_use]
pub fn parse_json_defs<T: DeserializeOwned, U>(
    entries: Vec<(String, String)>,
    validate: impl Fn(&str, T) -> Result<U, String>,
) -> Vec<(String, U, String)> {
    let mut out = Vec::with_capacity(entries.len());
    for (file_name, raw_json) in entries {
        if let Some(pattern) = detect_secret_pattern(&raw_json) {
            tracing::warn!(
                file = %file_name,
                pattern,
                "skipping definition json containing forbidden secret pattern"
            );
            continue;
        }
        let parsed: T = match serde_json::from_str(&raw_json) {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!(file = %file_name, error = %err, "skipping malformed definition json");
                continue;
            }
        };
        match validate(&file_name, parsed) {
            Ok(validated) => out.push((file_name, validated, raw_json)),
            Err(err) => {
                tracing::warn!(file = %file_name, error = %err, "skipping invalid definition json");
            }
        }
    }
    out
}

/// Scans `dir` for non-hidden `.json` files in sorted filename order, skipping any file whose stem
/// differs from `id_of(&item)` or that fails secret scanning, JSON parsing, or `validate`.
#[must_use]
pub fn scan_json_defs<T: DeserializeOwned, U>(
    dir: &Path,
    id_of: impl Fn(&T) -> &str,
    validate: impl Fn(T) -> Result<U, String>,
) -> Vec<(PathBuf, U, String)> {
    if !dir.is_dir() {
        return Vec::new();
    }
    parse_json_defs(read_json_dir_sync(dir), |file_name, parsed: T| {
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let id = id_of(&parsed);
        if stem != id {
            return Err(format!(
                "file stem '{stem}' does not match definition id '{id}'"
            ));
        }
        validate(parsed)
    })
    .into_iter()
    .map(|(file_name, item, raw_json)| (dir.join(file_name), item, raw_json))
    .collect()
}

/// Detects embedded API keys / credential patterns disallowed by the zero-credential policy.
#[must_use]
pub fn detect_secret_pattern(text: &str) -> Option<&'static str> {
    const LITERAL_PATTERNS: [(&str, &str); 7] = [
        ("sk-ant-", "sk-ant-*"),
        ("sk-proj-", "sk-proj-*"),
        ("sk-live-", "sk-live-*"),
        ("sk-test-", "sk-test-*"),
        ("OPENAI_API_KEY", "OPENAI_API_KEY"),
        ("ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"),
        ("GEMINI_API_KEY", "GEMINI_API_KEY"),
    ];

    for (needle, label) in LITERAL_PATTERNS {
        if text.contains(needle) {
            return Some(label);
        }
    }

    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"sk-" {
            let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if boundary_ok {
                let tail = &bytes[i + 3..];
                let token_len = tail
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'-')
                    .count();
                if token_len >= 8 {
                    return Some("sk-*");
                }
            }
        }
        i += 1;
    }

    None
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn custom_root_loaders_read_from_explicit_directory_without_env_mutation()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let agents_dir = tmp.path().join("agents");
        let flows_dir = tmp.path().join("flows");
        let sessions_dir = tmp.path().join("sessions");
        std::fs::create_dir_all(&agents_dir)?;
        std::fs::create_dir_all(&flows_dir)?;
        std::fs::create_dir_all(&sessions_dir)?;

        std::fs::write(agents_dir.join("agt_custom.json"), "{\"agent_id\":\"agt_custom\"}")?;
        std::fs::write(flows_dir.join("tpl_custom.json"), "{\"flow_id\":\"tpl_custom\"}")?;
        std::fs::write(
            sessions_dir.join("tpl_session_custom.json"),
            "{\"template_id\":\"tpl_session_custom\"}",
        )?;

        let agents = load_agent_definition_entries_from(Some(tmp.path()));
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].0, "agt_custom.json");

        let flows = load_flow_definition_entries_from(Some(tmp.path()));
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].0, "tpl_custom.json");

        let sessions = load_session_definition_entries_from(Some(tmp.path()));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].0, "tpl_session_custom.json");

        Ok(())
    }

    #[test]
    fn build_generated_embedded_fallback_matches_definitions_directory() {
        let defs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");

        for (subdir, embedded) in [
            ("agents", embedded_fallback::AGENTS),
            ("flows", embedded_fallback::FLOWS),
            ("sessions", embedded_fallback::SESSIONS),
        ] {
            let disk_entries = read_json_dir_sync(&defs_root.join(subdir));
            assert!(!disk_entries.is_empty(), "expected definitions/{subdir} entries");

            let embedded_owned: Vec<(String, String)> = embedded
                .iter()
                .map(|(name, body)| ((*name).to_owned(), (*body).to_owned()))
                .collect();
            assert_eq!(
                embedded_owned, disk_entries,
                "build-time embedded fallback for '{subdir}' must match definitions/{subdir}"
            );
        }
    }

    #[test]
    fn definition_sort_key_orders_by_sort_index_then_id() {
        let mut items: Vec<(Option<u32>, &str)> = vec![
            (None, "b_no_index"),
            (Some(u32::MAX), "z_max_index"),
            (Some(2), "b_tie"),
            (None, "a_no_index"),
            (Some(0), "z_first"),
            (Some(2), "a_tie"),
        ];
        items.sort_by(|a, b| definition_sort_key(a.0, a.1).cmp(&definition_sort_key(b.0, b.1)));

        let ordered_ids: Vec<&str> = items.into_iter().map(|(_, id)| id).collect();
        assert_eq!(
            ordered_ids,
            vec![
                "z_first",
                "a_tie",
                "b_tie",
                "z_max_index",
                "a_no_index",
                "b_no_index",
            ]
        );
    }

    #[test]
    fn secret_pattern_detector_flags_api_keys_and_ignores_benign_text() {
        assert_eq!(detect_secret_pattern("sk-ant-secret123"), Some("sk-ant-*"));
        assert_eq!(detect_secret_pattern("sk-live-abc"), Some("sk-live-*"));
        assert_eq!(detect_secret_pattern("OPENAI_API_KEY=foo"), Some("OPENAI_API_KEY"));
        assert_eq!(detect_secret_pattern("sk-abcdefgh"), Some("sk-*"));
        assert_eq!(detect_secret_pattern("task-manager-ui"), None);
    }
}
