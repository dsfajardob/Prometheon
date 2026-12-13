#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::{Path, PathBuf};

const EMBEDDED_AGENTS: &[(&str, &str)] = &[
    (
        "agt_cli_antigravity.json",
        include_str!("../../../definitions/agents/agt_cli_antigravity.json"),
    ),
    (
        "agt_cli_claude.json",
        include_str!("../../../definitions/agents/agt_cli_claude.json"),
    ),
    (
        "agt_cli_codex.json",
        include_str!("../../../definitions/agents/agt_cli_codex.json"),
    ),
    (
        "agt_cli_opencode.json",
        include_str!("../../../definitions/agents/agt_cli_opencode.json"),
    ),
    (
        "agt_cli_pi.json",
        include_str!("../../../definitions/agents/agt_cli_pi.json"),
    ),
    (
        "agt_starter_architect.json",
        include_str!("../../../definitions/agents/agt_starter_architect.json"),
    ),
    (
        "agt_starter_artist.json",
        include_str!("../../../definitions/agents/agt_starter_artist.json"),
    ),
    (
        "agt_starter_backend.json",
        include_str!("../../../definitions/agents/agt_starter_backend.json"),
    ),
    (
        "agt_starter_frontend.json",
        include_str!("../../../definitions/agents/agt_starter_frontend.json"),
    ),
    (
        "agt_starter_pm.json",
        include_str!("../../../definitions/agents/agt_starter_pm.json"),
    ),
    (
        "agt_starter_qa.json",
        include_str!("../../../definitions/agents/agt_starter_qa.json"),
    ),
    (
        "agt_starter_researcher.json",
        include_str!("../../../definitions/agents/agt_starter_researcher.json"),
    ),
    (
        "agt_starter_systems.json",
        include_str!("../../../definitions/agents/agt_starter_systems.json"),
    ),
    (
        "agt_starter_writer.json",
        include_str!("../../../definitions/agents/agt_starter_writer.json"),
    ),
];

const EMBEDDED_FLOWS: &[(&str, &str)] = &[
    (
        "tpl_software_factory.json",
        include_str!("../../../definitions/flows/tpl_software_factory.json"),
    ),
    (
        "tpl_nano_banana_studio.json",
        include_str!("../../../definitions/flows/tpl_nano_banana_studio.json"),
    ),
    (
        "tpl_code_qa_loop.json",
        include_str!("../../../definitions/flows/tpl_code_qa_loop.json"),
    ),
    (
        "tpl_direct_cli_harness.json",
        include_str!("../../../definitions/flows/tpl_direct_cli_harness.json"),
    ),
];

const EMBEDDED_SESSIONS: &[(&str, &str)] = &[
    (
        "tpl_session_software_factory.json",
        include_str!("../../../definitions/sessions/tpl_session_software_factory.json"),
    ),
    (
        "tpl_session_code_verification.json",
        include_str!("../../../definitions/sessions/tpl_session_code_verification.json"),
    ),
    (
        "tpl_session_direct_harness.json",
        include_str!("../../../definitions/sessions/tpl_session_direct_harness.json"),
    ),
];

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
    load_definition_entries_from(custom_root, "agents", EMBEDDED_AGENTS)
}

/// Loads raw `(filename, json)` entries for flow template definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_flow_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "flows", EMBEDDED_FLOWS)
}

/// Loads raw `(filename, json)` entries for session template definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_session_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "sessions", EMBEDDED_SESSIONS)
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
    fn secret_pattern_detector_flags_api_keys_and_ignores_benign_text() {
        assert_eq!(detect_secret_pattern("sk-ant-secret123"), Some("sk-ant-*"));
        assert_eq!(detect_secret_pattern("sk-live-abc"), Some("sk-live-*"));
        assert_eq!(detect_secret_pattern("OPENAI_API_KEY=foo"), Some("OPENAI_API_KEY"));
        assert_eq!(detect_secret_pattern("sk-abcdefgh"), Some("sk-*"));
        assert_eq!(detect_secret_pattern("task-manager-ui"), None);
    }
}
