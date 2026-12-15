#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::{Path, PathBuf};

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

/// Returns the build-time embedded agent definition entries generated from `definitions/agents/`.
#[must_use]
pub fn embedded_agent_definition_entries() -> &'static [(&'static str, &'static str)] {
    embedded_fallback::AGENTS
}

/// Returns the build-time embedded flow definition entries generated from `definitions/flows/`.
#[must_use]
pub fn embedded_flow_definition_entries() -> &'static [(&'static str, &'static str)] {
    embedded_fallback::FLOWS
}

/// Returns the build-time embedded session definition entries generated from `definitions/sessions/`.
#[must_use]
pub fn embedded_session_definition_entries() -> &'static [(&'static str, &'static str)] {
    embedded_fallback::SESSIONS
}

fn resolve_definitions_root_with(
    env_dir: Option<&str>,
    manifest_dir: &Path,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(raw_env) = env_dir {
        let trimmed = raw_env.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }

    let manifest_candidate = manifest_dir.join("../../definitions");
    if manifest_candidate.is_dir() {
        return Some(manifest_candidate);
    }

    if let Some(cwd_path) = cwd {
        let cwd_candidate = cwd_path.join("definitions");
        if cwd_candidate.is_dir() {
            return Some(cwd_candidate);
        }
    }

    None
}

/// Resolves the external `definitions/` root directory dynamically:
/// 1. `FLOW_DEFINITIONS_DIR` env var if set and an existing directory;
/// 2. `{CARGO_MANIFEST_DIR}/../../definitions` if an existing directory;
/// 3. `{cwd}/definitions` if an existing directory.
#[must_use]
pub fn resolve_definitions_root() -> Option<PathBuf> {
    let env_dir = std::env::var("FLOW_DEFINITIONS_DIR").ok();
    let cwd = std::env::current_dir().ok();
    resolve_definitions_root_with(
        env_dir.as_deref(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
        cwd.as_deref(),
    )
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

fn load_definition_entries_with_roots(
    custom_root: Option<&Path>,
    resolved_root: Option<&Path>,
    subdir: &str,
    embedded: &[(&str, &str)],
) -> Vec<(String, String)> {
    if let Some(root) = custom_root {
        let dir = root.join(subdir);
        if dir.is_dir() {
            return read_json_dir_sync(&dir);
        }
    }

    if let Some(root) = resolved_root {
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

fn load_definition_entries_from(
    custom_root: Option<&Path>,
    subdir: &str,
    embedded: &[(&str, &str)],
) -> Vec<(String, String)> {
    let resolved = resolve_definitions_root();
    load_definition_entries_with_roots(custom_root, resolved.as_deref(), subdir, embedded)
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
    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode},
    };
    use flow_contracts::{AgentProfile, FlowGraph, FlowSummary, SessionTemplateDocument};
    use tempfile::TempDir;
    use tower::ServiceExt;

    use crate::{DaemonConfig, start_daemon};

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
    fn build_generated_embedded_fallback_matches_definitions_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");

        for (subdir, embedded) in [
            ("agents", embedded_agent_definition_entries()),
            ("flows", embedded_flow_definition_entries()),
            ("sessions", embedded_session_definition_entries()),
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

            let fallback_loaded = load_definition_entries_with_roots(None, None, subdir, embedded);
            assert_eq!(fallback_loaded, embedded_owned);
        }

        let tmp = TempDir::new()?;
        let env_defs = tmp.path().join("env-defs");
        let cwd_root = tmp.path().join("cwd-root");
        let cwd_defs = cwd_root.join("definitions");
        let missing_manifest = tmp.path().join("missing-manifest");
        std::fs::create_dir_all(&env_defs)?;
        std::fs::create_dir_all(&cwd_defs)?;

        assert_eq!(
            resolve_definitions_root_with(
                env_defs.to_str(),
                &missing_manifest,
                Some(&cwd_root),
            ),
            Some(env_defs)
        );
        assert_eq!(
            resolve_definitions_root_with(None, &missing_manifest, Some(&cwd_root)),
            Some(cwd_defs)
        );
        assert_eq!(
            resolve_definitions_root_with(None, &missing_manifest, Some(tmp.path())),
            None
        );

        Ok(())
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

    #[tokio::test]
    async fn dropped_definitions_in_data_dir_appear_after_daemon_restart()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_dir = TempDir::new()?;

        // Boot 1: initial start seeds defaults into data_dir.
        let daemon_1 = start_daemon(DaemonConfig {
            data_dir: data_dir.path().to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            max_concurrency: 2,
            static_dir: None,
        })
        .await?;
        daemon_1.shutdown().await;

        // Drop new valid JSON definitions directly into {data_dir}/ while daemon is stopped.
        let agents_dir = data_dir.path().join("agents");
        let flows_dir = data_dir.path().join("flows");
        let flow_tpl_dir = data_dir.path().join("flow-templates");
        let session_tpl_dir = data_dir.path().join("session-templates");
        tokio::fs::create_dir_all(&agents_dir).await?;
        tokio::fs::create_dir_all(&flows_dir).await?;
        tokio::fs::create_dir_all(&flow_tpl_dir).await?;
        tokio::fs::create_dir_all(&session_tpl_dir).await?;

        let new_agent = serde_json::json!({
            "schema_version": 1,
            "agent_id": "agt_dropped_restart",
            "name": "Dropped Restart Agent",
            "role": "Drop Test Role",
            "category": "Dev",
            "backing_kind": "ConfigFile",
            "harness_class": "CodexHarness",
            "provider": "Codex",
            "model": "gpt-5.4",
            "effort": "High",
            "system_prompt": "Test agent loaded from data_dir after restart.",
            "main_prompt": "Run {{brief}}",
            "output_contract": { "kind": "text", "expected_files": [] },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [],
            "fallback_when_judging": false,
            "capabilities": ["slash-commands"],
            "budgets": { "timeout_secs": 120, "max_turns": 4, "max_consults": 1 },
            "icon_glyph": "DR",
            "icon_color": "#38bdf8",
            "sort_index": 0
        });
        tokio::fs::write(
            agents_dir.join("agt_dropped_restart.json"),
            serde_json::to_string_pretty(&new_agent)?,
        )
        .await?;

        let make_minimal_flow = |flow_id: &str, name: &str, is_template: bool| {
            serde_json::json!({
                "schema_version": 1,
                "flow_id": flow_id,
                "name": name,
                "description": "Dropped JSON flow for restart discovery test",
                "is_template": is_template,
                "template_badge": null,
                "engine_class": "TurnRoundFlowEngine",
                "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20.0, "y": 100.0 } },
                "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 620.0, "y": 100.0 } },
                "rounds": [],
                "turns": [
                    {
                        "id": "turn_1",
                        "order_index": 1,
                        "title": "1 Step",
                        "description": "Single test step",
                        "output_name": "notes",
                        "output_kind": "Text"
                    }
                ],
                "inputs": [],
                "agents": [
                    {
                        "node_id": "node-worker",
                        "label": "Worker",
                        "agent_id": "agt_dropped_restart",
                        "agent_name": "Dropped Restart Agent",
                        "agent_role": "Drop Test Role",
                        "cli_bin": "codex",
                        "args_template": [],
                        "prompt_template": "Test",
                        "output_kind": "Text",
                        "turn_id": "turn_1",
                        "position": { "x": 300.0, "y": 100.0 }
                    }
                ],
                "loops": [],
                "connections": [
                    {
                        "id": "e_start_worker",
                        "from_node": "node-start",
                        "from_port": "out",
                        "to_node": "node-worker",
                        "to_port": "prompt",
                        "kind": "Forward",
                        "interaction": "OutputHandoff"
                    }
                ],
                "sort_index": 0
            })
        };

        tokio::fs::write(
            flows_dir.join("flw_dropped_restart.json"),
            serde_json::to_string_pretty(&make_minimal_flow(
                "flw_dropped_restart",
                "Dropped Created Flow",
                false,
            ))?,
        )
        .await?;
        tokio::fs::write(
            flow_tpl_dir.join("tpl_z_dropped_restart.json"),
            serde_json::to_string_pretty(&make_minimal_flow(
                "tpl_z_dropped_restart",
                "Dropped Template",
                true,
            ))?,
        )
        .await?;

        let new_session_tpl = serde_json::json!({
            "schema_version": 1,
            "template_id": "tpl_z_session_dropped_restart",
            "name": "Dropped Session Template",
            "description": "Dropped session template with sort_index 0",
            "flow_id": "tpl_z_dropped_restart",
            "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName",
            "yolo_default": false,
            "sort_index": 0,
            "turns": [
                {
                    "id": "turn_1",
                    "order_index": 1,
                    "round": 1,
                    "title": "1 Step",
                    "requires": "Brief",
                    "output_spec": {
                        "requirement": "Optional",
                        "expected_kind": "Text",
                        "description": "Notes"
                    },
                    "human_gate": false,
                    "loop_label": null,
                    "agent_ids": ["agt_dropped_restart"]
                }
            ]
        });
        tokio::fs::write(
            session_tpl_dir.join("tpl_z_session_dropped_restart.json"),
            serde_json::to_string_pretty(&new_session_tpl)?,
        )
        .await?;

        // Boot 2: restart daemon on the same data_dir with no code changes.
        let daemon_2 = start_daemon(DaemonConfig {
            data_dir: data_dir.path().to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            max_concurrency: 2,
            static_dir: None,
        })
        .await?;

        async fn get_json<T: serde::de::DeserializeOwned>(
            router: axum::Router,
            uri: &str,
        ) -> Result<T, Box<dyn std::error::Error>> {
            let req = Request::builder()
                .method(Method::GET)
                .uri(uri)
                .body(Body::empty())?;
            let resp = router.oneshot(req).await?;
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024).await?;
            Ok(serde_json::from_slice(&bytes)?)
        }

        let agents: Vec<AgentProfile> = get_json(daemon_2.router(), "/api/agents").await?;
        assert!(
            agents.iter().any(|a| a.id.as_str() == "agt_dropped_restart"),
            "dropped agent must appear after restart"
        );

        let flows: Vec<FlowSummary> = get_json(daemon_2.router(), "/api/flows").await?;
        assert!(
            flows.iter().any(|f| f.id.as_str() == "flw_dropped_restart"),
            "dropped flow must appear after restart"
        );

        let flow_templates: Vec<FlowGraph> =
            get_json(daemon_2.router(), "/api/flow-graph-templates").await?;
        assert_eq!(
            flow_templates.first().map(|t| t.id.as_str()),
            Some("tpl_z_dropped_restart"),
            "dropped flow template with sort_index=0 must appear first after restart"
        );

        let session_templates: Vec<SessionTemplateDocument> =
            get_json(daemon_2.router(), "/api/session-templates").await?;
        assert_eq!(
            session_templates.first().map(|t| t.template_id.as_str()),
            Some("tpl_z_session_dropped_restart"),
            "dropped session template with sort_index=0 must appear first after restart"
        );

        daemon_2.shutdown().await;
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
