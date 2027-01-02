#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentBackingKind, AgentCategory, AgentConfigFile, AgentConfigFileDocument, AgentProfile,
    AgentRuntimeConfig, AgentUiMetadata, ApiErrorEnvelope, CliProviderDetector, ContextMode,
    CreateAgentProfileRequest, EffortId, FlowGraph, HarnessCommandReport, HarnessDetection,
    HarnessId, HarnessOverview, HarnessRegistry, HarnessReportSection, InvocationBudgets,
    InvocationPreview, InvocationPreviewRequest, LoginState, OutputContract, OutputKind,
    RunHarnessCommandRequest, ToolPermissions, UpdateAgentProfileRequest,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::agent_config_path, start_daemon,
    start_daemon_with_detector,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 16 * 1024 * 1024;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct ConfigurableProviderDetector {
    bin_dir: Option<PathBuf>,
}

#[async_trait]
impl CliProviderDetector for ConfigurableProviderDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        DefaultHarnessRegistry::default()
            .descriptors()
            .into_iter()
            .map(|desc| {
                let (installed, resolved_path) = match &self.bin_dir {
                    Some(dir) => {
                        let candidate = dir.join(&desc.binary_name);
                        let exists = candidate.is_file();
                        (exists, exists.then_some(candidate))
                    }
                    None => (
                        true,
                        Some(PathBuf::from(format!(
                            "/usr/local/bin/{}",
                            desc.binary_name
                        ))),
                    ),
                };
                HarnessDetection {
                    harness_id: desc.harness_id,
                    installed,
                    version: installed.then(|| "1.0.0-stub".to_owned()),
                    resolved_path,
                    login: LoginState::Unknown,
                    checked_versions: None,
                    checked_version_notice: None,
                }
            })
            .collect()
    }
}

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}

async fn start_spec004_daemon(
    data_dir: &Path,
    bin_dir: Option<PathBuf>,
) -> TestResult<RunningDaemon> {
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        Arc::new(ConfigurableProviderDetector { bin_dir }),
    )
    .await?;
    Ok(daemon)
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let request = match body {
        Some(payload) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(serde_json::to_vec(&payload)?))?
        }
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    Ok((status, bytes.to_vec()))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode JSON response ({status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

#[tokio::test]
async fn get_harnesses_returns_registry_order_overviews_with_detection_and_install_hint()
-> TestResult {
    let data_dir = TempDir::new()?;
    let bin_dir = TempDir::new()?;
    std::fs::write(bin_dir.path().join("claude"), "#!/bin/sh\n")?;
    std::fs::write(bin_dir.path().join("agy"), "#!/bin/sh\n")?;

    let harnesses_override_dir = data_dir.path().join("harnesses");
    std::fs::create_dir_all(&harnesses_override_dir)?;
    std::fs::write(
        harnesses_override_dir.join("Hermes.json"),
        r#"{ "install_hint": "brew install hermes" }"#,
    )?;

    let daemon = start_spec004_daemon(data_dir.path(), Some(bin_dir.path().to_path_buf())).await?;

    let (status, harnesses): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(status, StatusCode::OK);

    let ordered_ids: Vec<&str> = harnesses
        .iter()
        .map(|h| h.descriptor.harness_id.as_str())
        .collect();
    assert_eq!(
        ordered_ids,
        vec![
            "ClaudeCode",
            "Codex",
            "Antigravity",
            "Pi",
            "Hermes",
            "OpenCode",
        ]
    );

    let agy = harnesses
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Antigravity")
        .ok_or("Antigravity missing")?;
    assert_eq!(agy.descriptor.harness_class, "AntigravityHarness");
    assert_eq!(agy.descriptor.binary_name, "agy");
    // The shipped file names no model: the models and the default come live from the CLI
    // (`live_cli_discovery_integration`), and this stub CLI reports none.
    assert_eq!(agy.descriptor.default_model, None);
    assert!(
        agy.descriptor
            .commands
            .iter()
            .any(|c| c.command == "/compact")
    );
    assert!(
        agy.descriptor
            .commands
            .iter()
            .any(|c| c.command == "/usage")
    );
    assert!(
        agy.descriptor
            .commands
            .iter()
            .any(|c| c.command == "/nano-banana")
    );
    assert_eq!(agy.detection.harness_id, HarnessId::new("Antigravity"));
    assert!(agy.detection.installed);
    assert_eq!(agy.detection.version.as_deref(), Some("1.0.0-stub"));
    assert_eq!(
        agy.detection.resolved_path.as_deref(),
        Some(bin_dir.path().join("agy").as_path())
    );
    assert_eq!(agy.detection.login, LoginState::Unknown);

    let hermes = harnesses
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Hermes")
        .ok_or("Hermes missing")?;
    assert_eq!(hermes.descriptor.harness_class, "HermesHarness");
    assert_eq!(
        hermes.descriptor.install_hint.as_deref(),
        Some("brew install hermes")
    );
    assert_eq!(hermes.detection.harness_id, HarnessId::new("Hermes"));
    assert!(!hermes.detection.installed);
    assert_eq!(hermes.detection.version, None);
    assert_eq!(hermes.detection.resolved_path, None);
    assert_eq!(hermes.detection.login, LoginState::Unknown);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn post_harnesses_refresh_picks_up_cli_installed_after_start() -> TestResult {
    let data_dir = TempDir::new()?;
    let bin_dir = TempDir::new()?;
    std::fs::write(bin_dir.path().join("claude"), "#!/bin/sh\n")?;

    let daemon = start_spec004_daemon(data_dir.path(), Some(bin_dir.path().to_path_buf())).await?;

    let (before_st, before): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(before_st, StatusCode::OK);
    let codex_before = before
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Codex")
        .ok_or("Codex missing before refresh")?;
    assert!(!codex_before.detection.installed);
    assert_eq!(codex_before.detection.resolved_path, None);

    // Install codex after daemon start: GET still serves cached detection until POST /api/harnesses/refresh.
    let codex_path = bin_dir.path().join("codex");
    std::fs::write(&codex_path, "#!/bin/sh\n")?;

    let (_, still_cached): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert!(
        still_cached
            .iter()
            .any(|h| h.descriptor.harness_id.as_str() == "Codex" && !h.detection.installed)
    );

    let (refresh_st, refreshed): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::POST, "/api/harnesses/refresh", None).await?;
    assert_eq!(refresh_st, StatusCode::OK);
    let ordered_ids: Vec<&str> = refreshed
        .iter()
        .map(|h| h.descriptor.harness_id.as_str())
        .collect();
    assert_eq!(
        ordered_ids,
        vec![
            "ClaudeCode",
            "Codex",
            "Antigravity",
            "Pi",
            "Hermes",
            "OpenCode",
        ]
    );
    let codex_after = refreshed
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Codex")
        .ok_or("Codex missing after refresh")?;
    assert!(codex_after.detection.installed);
    assert_eq!(codex_after.detection.version.as_deref(), Some("1.0.0-stub"));
    assert_eq!(
        codex_after.detection.resolved_path.as_deref(),
        Some(codex_path.as_path())
    );

    // Subsequent GET reads the refreshed cache.
    let (after_st, after): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(after_st, StatusCode::OK);
    assert_eq!(after, refreshed);

    daemon.shutdown().await;
    Ok(())
}

struct AgentDefinitionCounts {
    total: usize,
    raw_cli: usize,
    config_file: usize,
}

fn count_agent_definitions_on_disk() -> TestResult<AgentDefinitionCounts> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/agents");
    let mut total = 0usize;
    let mut raw_cli = 0usize;
    for entry_res in std::fs::read_dir(&dir)? {
        let entry = entry_res?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
            total += 1;
            let raw = std::fs::read_to_string(&path)?;
            let cfg: AgentConfigFile = serde_json::from_str(&raw)?;
            if cfg.backing_kind == Some(AgentBackingKind::CliHarnessClass) {
                raw_cli += 1;
            }
        }
    }
    Ok(AgentDefinitionCounts {
        total,
        raw_cli,
        config_file: total.saturating_sub(raw_cli),
    })
}

fn source_files_naming(root: &Path, needle: &str, hits: &mut Vec<PathBuf>) -> TestResult {
    for entry_res in std::fs::read_dir(root)? {
        let path = entry_res?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if path.is_dir() {
            if name != "node_modules" && name != "tests" {
                source_files_naming(&path, needle, hits)?;
            }
        } else if (name.ends_with(".rs") || name.ends_with(".ts") || name.ends_with(".tsx"))
            && !name.contains(".test.")
            && name != "generatedDefinitions.ts"
            && std::fs::read_to_string(&path)?.contains(needle)
        {
            hits.push(path);
        }
    }
    Ok(())
}

// The adversarial tester is config only: its file loads as a fresh, blind, test-only Code agent
// and no production source names it (HC1).
#[test]
fn breaker_definition_is_a_fresh_test_only_code_agent_named_by_no_source() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let raw = std::fs::read_to_string(root.join("definitions/agents/agt_starter_breaker.json"))?;
    let cfg: AgentConfigFile = serde_json::from_str(&raw)?;
    assert_eq!(cfg.agent_id.as_str(), "agt_starter_breaker");
    assert_eq!(cfg.backing_kind, Some(AgentBackingKind::ConfigFile));
    assert_eq!(
        cfg.output_contract,
        OutputContract::Code {
            check_command: None
        }
    );
    assert_eq!(cfg.context_mode, Some(ContextMode::Fresh));
    assert!(cfg.fallback_models.is_empty());
    assert_eq!(cfg.budgets.max_consults, Some(0));
    assert!(cfg.budgets.max_turns.is_some());
    let glyph = cfg.icon_glyph.as_deref().unwrap_or_default();
    assert!(glyph.len() == 3 && glyph.chars().all(|c| c.is_ascii_uppercase()));
    for prompt in [&cfg.system_prompt, &cfg.main_prompt] {
        for phrase in [
            "at most 8",
            "independent",
            "acceptance criteria",
            "public interfaces",
            "card brief",
        ] {
            assert!(prompt.contains(phrase), "prompt lacks {phrase:?}: {prompt}");
        }
    }
    assert!(cfg.system_prompt.contains("You write tests only"));
    assert!(cfg.system_prompt.contains("Never edit"));
    assert!(cfg.main_prompt.contains("never edit implementation code"));
    // Its limit is per card, over every round, and its answer is the report QA is handed.
    for prompt in [&cfg.system_prompt, &cfg.main_prompt] {
        assert!(prompt.contains("earlier round"), "{prompt}");
        assert!(prompt.contains("in all"), "{prompt}");
    }
    assert!(
        cfg.system_prompt
            .contains("Begin your answer with the line: The adversarial tester's report.")
    );
    // The developers may not weaken an adversarial test to pass; a wrong one goes to QA.
    for dev in ["agt_starter_backend", "agt_starter_frontend"] {
        let raw = std::fs::read_to_string(root.join(format!("definitions/agents/{dev}.json")))?;
        let dev: AgentConfigFile = serde_json::from_str(&raw)?;
        assert!(
            dev.system_prompt
                .contains("never weaken, skip or delete one to make it pass")
        );
        assert!(dev.system_prompt.contains("for QA to judge"));
    }

    let mut hits = Vec::new();
    for dir in ["crates", "packages"] {
        for member in std::fs::read_dir(root.join(dir))? {
            let src = member?.path().join("src");
            if src.is_dir() {
                source_files_naming(&src, "agt_starter_breaker", &mut hits)?;
            }
        }
    }
    assert!(hits.is_empty(), "production code names the agent: {hits:?}");
    Ok(())
}

#[tokio::test]
async fn seed_defaults_creates_all_defined_agents_is_idempotent_and_writes_config_files_only_for_config_agents()
-> TestResult {
    let expected = count_agent_definitions_on_disk()?;
    assert!(expected.total > 0);
    let data_dir = TempDir::new()?;
    let daemon = start_spec004_daemon(data_dir.path(), None).await?;

    let (seed_status, seeded): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::POST, "/api/agents/seed-defaults", None).await?;
    assert_eq!(seed_status, StatusCode::OK);
    assert_eq!(seeded.len(), expected.total);

    // Repeat call is idempotent.
    let (repeat_status, seeded_again): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::POST, "/api/agents/seed-defaults", None).await?;
    assert_eq!(repeat_status, StatusCode::OK);
    assert_eq!(seeded_again.len(), expected.total);

    // Verify raw CliHarnessClass agents (OutputKind::Any, no config file on disk).
    let raw_agents: Vec<&AgentProfile> = seeded
        .iter()
        .filter(|a| {
            a.ui_meta.as_ref().and_then(|m| m.backing_kind)
                == Some(AgentBackingKind::CliHarnessClass)
        })
        .collect();
    assert_eq!(raw_agents.len(), expected.raw_cli);
    for raw in &raw_agents {
        assert_eq!(raw.output_contract.kind(), OutputKind::Any);
        assert!(
            !agent_config_path(data_dir.path(), &raw.id).exists(),
            "raw CliHarnessClass agent '{}' must NOT have a config file on disk",
            raw.id
        );

        let (doc_status, doc): (_, AgentConfigFileDocument) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/agents/{}/config-file", raw.id),
            None,
        )
        .await?;
        assert_eq!(doc_status, StatusCode::OK);
        assert_eq!(doc.backing_kind, AgentBackingKind::CliHarnessClass);
        assert_eq!(doc.file_path, None);
        assert_eq!(doc.config, None);
    }

    // Verify ConfigFile role presets and their disk JSON files.
    let config_agents: Vec<&AgentProfile> = seeded
        .iter()
        .filter(|a| {
            a.ui_meta.as_ref().and_then(|m| m.backing_kind) == Some(AgentBackingKind::ConfigFile)
        })
        .collect();
    assert_eq!(config_agents.len(), expected.config_file);

    let dev_code_count = config_agents
        .iter()
        .filter(|a| {
            a.ui_meta.as_ref().map(|m| m.category) == Some(AgentCategory::Dev)
                && a.output_contract.kind() == OutputKind::Code
        })
        .count();
    assert_eq!(dev_code_count, 3);

    let artist = config_agents
        .iter()
        .find(|a| a.id.as_str() == "agt_starter_artist")
        .ok_or("Nano Banana Artist missing")?;
    assert_eq!(artist.output_contract.kind(), OutputKind::Asset);
    assert!(matches!(
        &artist.runtime,
        AgentRuntimeConfig::CliHarness { provider, .. } if provider.as_str() == "Antigravity"
    ));

    let pm = config_agents
        .iter()
        .find(|a| a.id.as_str() == "agt_starter_pm")
        .ok_or("PM missing")?;
    assert_eq!(pm.output_contract.kind(), OutputKind::Cards);

    let qa = config_agents
        .iter()
        .find(|a| a.id.as_str() == "agt_starter_qa")
        .ok_or("QA missing")?;
    assert_eq!(qa.output_contract.kind(), OutputKind::Verdict);

    for bonus_id in [
        "agt_starter_architect",
        "agt_starter_researcher",
        "agt_starter_writer",
        "agt_starter_breaker",
    ] {
        assert!(config_agents.iter().any(|a| a.id.as_str() == bonus_id));
    }

    // Seeding shipped defaults populates the SQLite index directly from `definitions/agents/`
    // without copying shipped definitions into `{data_dir}/agents/`.
    assert!(!data_dir.path().join("agents").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn start_daemon_seeds_all_defined_agents_automatically() -> TestResult {
    let expected = count_agent_definitions_on_disk()?;
    assert!(expected.total > 0);
    let data_dir = TempDir::new()?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data_dir.path().to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    }))
    .await?;

    let (status, agents): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(agents.len(), expected.total);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn user_created_agent_writes_and_updates_and_deletes_config_file_without_mutating_ui_meta()
-> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec004_daemon(data_dir.path(), None).await?;

    let initial_meta = AgentUiMetadata {
        category: AgentCategory::Dev,
        archived: false,
        icon_glyph: Some("cpu".to_owned()),
        icon_color: Some("#10b981".to_owned()),
        stop_on_repeat: true,
        fallback_models: vec!["claude-opus-4-6".to_owned()],
        fallback_when_judging: false,
        fallbacks: None,
        quota_windows: vec![],
        backing_kind: None,
        harness_class: None,
        config_file_path: None,
        capabilities: None,
        context_mode: None,
        env_names: None,
        sort_index: None,
        avatar_file: None,
        plugins: None,
        source_plugin_id: None,
        coordinator_commands: None,
        legacy_fields: Default::default(),
    };

    let create_req = CreateAgentProfileRequest {
        project_id: None,
        name: "Custom Config Agent".to_owned(),
        role: "Backend Specialist".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: Some(EffortId::new("high")),
            system_prompt: "Write clean Rust.".to_owned(),
            main_prompt: "Implement {{brief}}".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: vec![],
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Code {
            check_command: Some("cargo test".to_owned()),
        },
        budgets: InvocationBudgets {
            timeout_secs: nz(300),
            max_turns: Some(nz(8)),
            max_consults: Some(2),
        },
        ui_meta: Some(initial_meta.clone()),
        loop_guard: None,
    };

    let (create_status, created): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(create_req)?),
    )
    .await?;
    assert_eq!(create_status, StatusCode::CREATED);
    // Backward compatibility: stored ui_meta is preserved verbatim.
    assert_eq!(created.ui_meta, Some(initial_meta));

    let disk_path = agent_config_path(data_dir.path(), &created.id);
    assert!(disk_path.exists());

    let (doc_status, doc): (_, AgentConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/config-file", created.id),
        None,
    )
    .await?;
    assert_eq!(doc_status, StatusCode::OK);
    assert_eq!(doc.backing_kind, AgentBackingKind::ConfigFile);
    assert_eq!(doc.harness_class, "ClaudeCodeHarness");
    let cfg = doc.config.ok_or("expected AgentConfigFile")?;
    assert_eq!(cfg.harness_class, "ClaudeCodeHarness");
    assert_eq!(cfg.model, "claude-sonnet-4-6");

    // Update switches provider -> config file updates harness_class.
    let update_req = UpdateAgentProfileRequest {
        name: created.name.clone(),
        role: "Updated Specialist".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("Codex"),
            model: "gpt-5.4".to_owned(),
            effort: Some(EffortId::new("high")),
            system_prompt: "Updated prompt.".to_owned(),
            main_prompt: "Run {{brief}}".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: vec![],
            },
            asset_worker: None,
        },
        output_contract: created.output_contract.clone(),
        budgets: created.budgets.clone(),
        ui_meta: None,
        loop_guard: None,
        origin: None,
    };

    let (upd_status, _): (_, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", created.id),
        Some(serde_json::to_value(update_req)?),
    )
    .await?;
    assert_eq!(upd_status, StatusCode::OK);

    let (doc2_status, doc2): (_, AgentConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/config-file", created.id),
        None,
    )
    .await?;
    assert_eq!(doc2_status, StatusCode::OK);
    assert_eq!(doc2.harness_class, "CodexHarness");

    // Delete removes config file on disk.
    let (del_status, _): (_, Vec<u8>) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", created.id),
        None,
    )
    .await?;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    assert!(!disk_path.exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
#[cfg(unix)]
async fn harness_commands_route_runs_fake_cli_and_refuses_unlisted_or_interactive_commands()
-> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let data_dir = TempDir::new()?;
    let bin_dir = TempDir::new()?;
    let fake_script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let expected_agy_raw = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/command-output/agy-usage.txt"),
    )?;

    let shim = bin_dir.path().join("agy");
    std::fs::write(
        &shim,
        format!(
            "#!/usr/bin/env sh\nexec node '{}' --provider 'agy' \"$@\"\n",
            fake_script.display()
        ),
    )?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;

    let daemon = start_spec004_daemon(data_dir.path(), Some(bin_dir.path().to_path_buf())).await?;

    // 1. Listed runnable command -> structured meters + raw fixture output.
    let (usage_status, usage_report): (_, HarnessCommandReport) = send_json(
        &daemon,
        Method::POST,
        "/api/harnesses/Antigravity/commands",
        Some(serde_json::to_value(RunHarnessCommandRequest {
            command: "/usage".to_owned(),
        })?),
    )
    .await?;
    assert_eq!(usage_status, StatusCode::OK);
    assert_eq!(usage_report.harness_id, HarnessId::new("Antigravity"));
    assert_eq!(usage_report.command, "/usage");
    assert_eq!(usage_report.invoked, "agy usage --json");
    assert_eq!(usage_report.exit_code, Some(0));
    assert!(!usage_report.timed_out);
    assert_eq!(usage_report.raw, expected_agy_raw);
    assert!(matches!(
        usage_report.sections.as_slice(),
        [
            HarnessReportSection::Meters { title: t1, meters: m1 },
            HarnessReportSection::Meters { title: t2, meters: m2 },
        ] if t1 == "Gemini Models" && m1.len() == 2
            && t2 == "Claude and GPT models" && m2.len() == 2
    ));

    // 2. Refused cases: unlisted command, commands without args (interactive only), unknown harness.
    let refused_cases = [
        (
            "/api/harnesses/Antigravity/commands",
            "/nonexistent",
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("unlisted_command"),
        ),
        (
            "/api/harnesses/Antigravity/commands",
            "/compact",
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("interactive_only"),
        ),
        (
            "/api/harnesses/ClaudeCode/commands",
            "/mcp",
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("interactive_only"),
        ),
        (
            "/api/harnesses/Pi/commands",
            "/login",
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("needs_arguments"),
        ),
        (
            "/api/harnesses/MysteryCli/commands",
            "/usage",
            StatusCode::NOT_FOUND,
            None,
        ),
    ];
    for (uri, command, expected_status, expected_code) in refused_cases {
        let (status, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            uri,
            Some(serde_json::to_value(RunHarnessCommandRequest {
                command: command.to_owned(),
            })?),
        )
        .await?;
        assert_eq!(
            status, expected_status,
            "unexpected status for {uri} {command}"
        );
        if let Some(code) = expected_code {
            assert!(
                err.fields.iter().any(|f| f.code == code
                    && (code != "needs_arguments" || f.message.contains("--provider"))),
                "expected code '{code}' in {:?}",
                err.fields
            );
        }
    }

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn flow_graph_templates_returns_4_templates_that_all_pass_put_flows_validation() -> TestResult
{
    let data_dir = TempDir::new()?;
    let daemon = start_spec004_daemon(data_dir.path(), None).await?;

    let (status, templates): (_, Vec<FlowGraph>) =
        send_json(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(templates.len(), 25);

    for expected_id in [
        "tpl_software_factory",
        "tpl_research_then_build",
        "tpl_build_then_release_notes",
        "tpl_small_fix",
        "tpl_nano_banana_studio",
        "tpl_review_my_code",
        "tpl_code_qa_loop",
        "tpl_research_report",
        "tpl_direct_cli_harness",
        "flw_single_agent",
        "tpl_parallel_fanout",
        "tpl_bounded_loop",
        "tpl_image_assets",
        "tpl_tool_assets",
        "tpl_marketing",
        "tpl_game_studio",
        "tpl_game_studio_loop",
        "tpl_game_dev",
        "tpl_pokemon_team",
        "tpl_calculator_tdd",
        "tpl_release_notes_git",
        "tpl_plain_words",
        "tpl_picture_page",
        "tpl_converter_board",
        "tpl_blender_scene",
    ] {
        assert!(
            templates.iter().any(|t| t.id.as_str() == expected_id),
            "missing template {expected_id}"
        );
    }

    for template in templates {
        let meta = template
            .ui_meta
            .as_ref()
            .ok_or("template ui_meta must be set")?;
        assert!(meta.is_template);
        assert!(!meta.turns.is_empty());

        let (put_status, saved): (_, FlowGraph) = send_json(
            &daemon,
            Method::PUT,
            &format!("/api/flows/{}", template.id),
            Some(serde_json::to_value(&template)?),
        )
        .await?;
        assert_eq!(put_status, StatusCode::OK);
        assert_eq!(saved.id, template.id);
    }

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn invocation_preview_builds_command_line_and_rejects_unknown_harness() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec004_daemon(data_dir.path(), None).await?;

    let (status, preview): (_, InvocationPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/harnesses/ClaudeCode/invocation-preview",
        Some(serde_json::to_value(InvocationPreviewRequest {
            model: Some("claude-opus-4-6".to_owned()),
            effort: Some(EffortId::new("high")),
            system_prompt: "Keep types strict.".to_owned(),
            prompt: "Run checks".to_owned(),
        })?),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview.program, "claude");
    // Claude Code reads the prompt on stdin, so the preview shows the flags only.
    assert!(
        preview.args.iter().any(|arg| arg == "claude-opus-4-6")
            && !preview.args.iter().any(|arg| arg.contains("Run checks")),
        "expected model flag and no prompt in preview args: {:?}",
        preview.args
    );

    let (missing_status, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/harnesses/MysteryCli/invocation-preview",
        Some(serde_json::to_value(InvocationPreviewRequest {
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Hi".to_owned(),
        })?),
    )
    .await?;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
    assert!(err.detail.contains("MysteryCli"));

    daemon.shutdown().await;
    Ok(())
}

#[derive(Clone, Default)]
struct WarnCapture(Arc<std::sync::Mutex<Vec<u8>>>);

struct SharedVecWriter(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for SharedVecWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut g) = self.0.lock() {
            g.extend_from_slice(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for WarnCapture {
    type Writer = SharedVecWriter;
    fn make_writer(&'a self) -> Self::Writer {
        SharedVecWriter(Arc::clone(&self.0))
    }
}

fn agent_main_prompt(profile: &AgentProfile) -> Option<&str> {
    match &profile.runtime {
        AgentRuntimeConfig::CliHarness { main_prompt, .. } => Some(main_prompt.as_str()),
        AgentRuntimeConfig::CustomProgram { .. } => None,
    }
}

fn spawn_isolated_defs_child(exact_test: &str) -> TestResult<bool> {
    if std::env::var_os("PROMETHEON_FND93_CHILD").is_some() {
        return Ok(false);
    }
    let child_tmp = TempDir::new()?;
    let (defs_dir, fake_bin) = (child_tmp.path().join("defs"), child_tmp.path().join("bin"));
    let src_defs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");
    for sub in ["agents", "flows", "harnesses", "sessions"] {
        std::fs::create_dir_all(defs_dir.join(sub))?;
        for entry in std::fs::read_dir(src_defs.join(sub))? {
            let entry = entry?;
            if entry.path().is_file() {
                std::fs::copy(entry.path(), defs_dir.join(sub).join(entry.file_name()))?;
            }
        }
    }
    std::fs::create_dir_all(&fake_bin)?;
    for name in ["git", "claude", "codex", "agy", "pi", "hermes", "opencode"] {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = fake_bin.join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho '{name} 1.0.0-fake'\n"))?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(windows)]
        std::fs::write(
            fake_bin.join(format!("{name}.cmd")),
            format!("@echo {name} 1.0.0-fake\r\n"),
        )?;
    }
    let new_path = std::env::join_paths(std::iter::once(fake_bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))?;
    let out = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", exact_test, "--nocapture"])
        .env("PATH", new_path)
        .env("FLOW_DEFINITIONS_DIR", &defs_dir)
        .env("PROMETHEON_FND93_CHILD", "1")
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "child failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(true)
}

#[tokio::test]
async fn definition_files_are_truth_across_restarts_edits_deletes_shipped_updates_and_invalid_edits()
-> TestResult {
    if spawn_isolated_defs_child(
        "definition_files_are_truth_across_restarts_edits_deletes_shipped_updates_and_invalid_edits",
    )? {
        return Ok(());
    }

    let capture = WarnCapture::default();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .without_time()
        .with_ansi(false)
        .with_writer(capture.clone())
        .try_init();

    let defs_dir = PathBuf::from(std::env::var_os("FLOW_DEFINITIONS_DIR").ok_or("no defs dir")?);
    let data_tmp = TempDir::new()?;
    let data_dir = data_tmp.path().to_path_buf();
    let cfg = DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };

    let d1 = start_daemon(support::accepted(cfg.clone())).await?;
    assert_eq!(d1.state().detection_cache.get().await.len(), 6);
    let make_req =
        |name: &str, prompt: &str, bk: Option<AgentBackingKind>| CreateAgentProfileRequest {
            project_id: None,
            name: name.to_owned(),
            role: "Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortId::new("high")),
                system_prompt: "Strict.".to_owned(),
                main_prompt: prompt.to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: false,
                    web: false,
                    library_item_ids: vec![],
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: nz(120),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: bk.map(|backing_kind| AgentUiMetadata {
                backing_kind: Some(backing_kind),
                ..AgentUiMetadata::default()
            }),
            loop_guard: None,
        };

    let (_, user_agent): (_, AgentProfile) = send_json(
        &d1,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(make_req(
            "User Agent",
            "USER_V1",
            None,
        ))?),
    )
    .await?;
    let (_, raw_agent): (_, AgentProfile) = send_json(
        &d1,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(make_req(
            "Raw CLI User",
            "RAW_V1",
            Some(AgentBackingKind::CliHarnessClass),
        ))?),
    )
    .await?;
    let (user_agent_file, raw_agent_file) = (
        agent_config_path(&data_dir, &user_agent.id),
        agent_config_path(&data_dir, &raw_agent.id),
    );
    assert!(user_agent_file.is_file() && raw_agent_file.is_file());

    let (_, shipped_fe): (_, AgentProfile) =
        send_json(&d1, Method::GET, "/api/agents/agt_starter_frontend", None).await?;
    let mut fe_rt = shipped_fe.runtime.clone();
    if let AgentRuntimeConfig::CliHarness {
        ref mut main_prompt,
        ..
    } = fe_rt
    {
        *main_prompt = "USER_FE_OVERRIDE".to_owned();
    }
    let (fe_st, _): (_, AgentProfile) = send_json(
        &d1,
        Method::PUT,
        "/api/agents/agt_starter_frontend",
        Some(serde_json::to_value(UpdateAgentProfileRequest {
            name: shipped_fe.name,
            role: shipped_fe.role,
            avatar_cas_hash: None,
            runtime: fe_rt,
            output_contract: shipped_fe.output_contract,
            budgets: shipped_fe.budgets,
            ui_meta: shipped_fe.ui_meta,
            loop_guard: None,
            origin: None,
        })?),
    )
    .await?;
    assert_eq!(fe_st, StatusCode::OK);

    let (_, tpls): (_, Vec<FlowGraph>) =
        send_json(&d1, Method::GET, "/api/flow-graph-templates", None).await?;
    let base_tpl = tpls.first().ok_or("no template")?.clone();
    for (fid, name) in [
        ("flw_user_edit", "Flow V1"),
        ("flw_user_delete", "Delete Me"),
    ] {
        let mut flow = base_tpl.clone();
        flow.id = flow_contracts::FlowId::from(fid);
        flow.name = name.to_owned();
        if let Some(ref mut meta) = flow.ui_meta {
            meta.is_template = false;
        }
        assert_eq!(
            send_json::<FlowGraph>(
                &d1,
                Method::PUT,
                &format!("/api/flows/{fid}"),
                Some(serde_json::to_value(&flow)?)
            )
            .await?
            .0,
            StatusCode::OK
        );
    }
    let edit_flow_file = flow_daemon::flow_configs::flow_config_path(
        &data_dir,
        &flow_contracts::FlowId::from("flw_user_edit"),
    );
    let del_flow_file = flow_daemon::flow_configs::flow_config_path(
        &data_dir,
        &flow_contracts::FlowId::from("flw_user_delete"),
    );
    d1.shutdown().await;

    // Edit user agent + flow files, delete one user flow file, and edit shipped definitions between starts.
    let mut u_cfg: AgentConfigFile =
        serde_json::from_str(&std::fs::read_to_string(&user_agent_file)?)?;
    u_cfg.main_prompt = "USER_EDITED_V2".to_owned();
    std::fs::write(&user_agent_file, serde_json::to_string_pretty(&u_cfg)?)?;

    let mut f_cfg: flow_contracts::FlowConfigFile =
        serde_json::from_str(&std::fs::read_to_string(&edit_flow_file)?)?;
    f_cfg.name = "Flow Edited V2".to_owned();
    std::fs::write(&edit_flow_file, serde_json::to_string_pretty(&f_cfg)?)?;
    std::fs::remove_file(&del_flow_file)?;

    for (id, prompt) in [
        ("agt_starter_backend", "SHIPPED_BE_V2"),
        ("agt_starter_frontend", "SHIPPED_FE_IGNORED"),
    ] {
        let p = defs_dir.join("agents").join(format!("{id}.json"));
        let mut c: AgentConfigFile = serde_json::from_str(&std::fs::read_to_string(&p)?)?;
        c.main_prompt = prompt.to_owned();
        std::fs::write(&p, serde_json::to_string_pretty(&c)?)?;
    }
    let tpl_p = defs_dir.join("flows/tpl_direct_cli_harness.json");
    let mut tpl_c: flow_contracts::FlowConfigFile =
        serde_json::from_str(&std::fs::read_to_string(&tpl_p)?)?;
    tpl_c.name = "Shipped Template V2".to_owned();
    std::fs::write(&tpl_p, serde_json::to_string_pretty(&tpl_c)?)?;

    let d2 = start_daemon(support::accepted(cfg.clone())).await?;
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(
                &d2,
                Method::GET,
                &format!("/api/agents/{}", user_agent.id),
                None
            )
            .await?
            .1
        ),
        Some("USER_EDITED_V2")
    );
    assert_eq!(
        send_json::<FlowGraph>(&d2, Method::GET, "/api/flows/flw_user_edit", None)
            .await?
            .1
            .name,
        "Flow Edited V2"
    );
    assert_eq!(
        send_raw(&d2, Method::GET, "/api/flows/flw_user_delete", None)
            .await?
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&d2, Method::GET, "/api/agents/agt_starter_backend", None)
                .await?
                .1
        ),
        Some("SHIPPED_BE_V2")
    );
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&d2, Method::GET, "/api/agents/agt_starter_frontend", None)
                .await?
                .1
        ),
        Some("USER_FE_OVERRIDE")
    );
    assert_eq!(
        send_json::<Vec<FlowGraph>>(&d2, Method::GET, "/api/flow-graph-templates", None)
            .await?
            .1
            .iter()
            .find(|g| g.id.as_str() == "tpl_direct_cli_harness")
            .map(|g| g.name.as_str()),
        Some("Shipped Template V2")
    );
    let got_raw: AgentProfile = send_json(
        &d2,
        Method::GET,
        &format!("/api/agents/{}", raw_agent.id),
        None,
    )
    .await?
    .1;
    assert_eq!(
        got_raw.ui_meta.as_ref().and_then(|m| m.backing_kind),
        Some(AgentBackingKind::CliHarnessClass)
    );
    assert_eq!(agent_main_prompt(&got_raw), Some("RAW_V1"));
    d2.shutdown().await;

    // Delete user agent file and corrupt raw agent + flow files; next start drops deleted row, keeps old valid rows, and logs one warning each.
    std::fs::remove_file(&user_agent_file)?;
    std::fs::write(
        &raw_agent_file,
        r#"{"secret":"sk-ant-forbidden-key-123456"}"#,
    )?;
    std::fs::write(&edit_flow_file, "{ malformed flow json")?;
    if let Ok(mut g) = capture.0.lock() {
        g.clear();
    }

    let d3 = start_daemon(support::accepted(cfg)).await?;
    assert_eq!(
        send_raw(
            &d3,
            Method::GET,
            &format!("/api/agents/{}", user_agent.id),
            None
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(
                &d3,
                Method::GET,
                &format!("/api/agents/{}", raw_agent.id),
                None
            )
            .await?
            .1
        ),
        Some("RAW_V1")
    );
    assert_eq!(
        send_json::<FlowGraph>(&d3, Method::GET, "/api/flows/flw_user_edit", None)
            .await?
            .1
            .name,
        "Flow Edited V2"
    );

    let warn_text =
        String::from_utf8_lossy(&capture.0.lock().map_or_default(|g| g.clone())).into_owned();
    let raw_fname = format!("{}.json", raw_agent.id);
    assert_eq!(
        warn_text.lines().filter(|l| l.contains(&raw_fname)).count(),
        1,
        "warnings:\n{warn_text}"
    );
    assert_eq!(
        warn_text
            .lines()
            .filter(|l| l.contains("flw_user_edit.json"))
            .count(),
        1,
        "warnings:\n{warn_text}"
    );
    d3.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn legacy_null_hash_upgrade_exports_rows_cleans_untouched_presets_and_preserves_app_state()
-> TestResult {
    use flow_contracts::{AgentId, FlowEngineBackend, FlowId, FlowSummary, PlanQuotaWindow};
    use flow_daemon::{
        DaemonDb,
        agent_configs::{export_agent_config_file, preconfigured_agent_profiles},
        definitions::build_harness_registry,
        flow_configs::flow_config_path,
    };
    use flow_engine::TurnRoundFlowEngine;

    if spawn_isolated_defs_child(
        "legacy_null_hash_upgrade_exports_rows_cleans_untouched_presets_and_preserves_app_state",
    )? {
        return Ok(());
    }

    let defs_dir = PathBuf::from(std::env::var_os("FLOW_DEFINITIONS_DIR").ok_or("no defs dir")?);
    let data_tmp = TempDir::new()?;
    let data_dir = data_tmp.path().to_path_buf();
    std::fs::create_dir_all(data_dir.join("agents"))?;
    std::fs::create_dir_all(data_dir.join("flows"))?;

    // Build pre-upgrade SQL state (content_hash IS NULL) before first daemon start.
    let registry = build_harness_registry(None);
    let presets = preconfigured_agent_profiles();
    let untouched_be = presets
        .iter()
        .find(|p| p.id.as_str() == "agt_starter_backend")
        .ok_or("missing be")?
        .clone();
    let mut edited_qa = presets
        .iter()
        .find(|p| p.id.as_str() == "agt_starter_qa")
        .ok_or("missing qa")?
        .clone();
    if let AgentRuntimeConfig::CliHarness {
        ref mut main_prompt,
        ..
    } = edited_qa.runtime
    {
        *main_prompt = "USER_PRE_UPGRADE_QA".to_owned();
    }
    let mut old_raw = presets
        .iter()
        .find(|p| p.id.as_str() == "agt_cli_claude")
        .ok_or("missing raw")?
        .clone();
    old_raw.id = AgentId::new("agt_old_raw_user");
    old_raw.name = "Old Raw User".to_owned();
    if let AgentRuntimeConfig::CliHarness {
        ref mut main_prompt,
        ..
    } = old_raw.runtime
    {
        *main_prompt = "OLD_RAW_PROMPT".to_owned();
    }
    let mut diff_agent = presets
        .iter()
        .find(|p| p.id.as_str() == "agt_starter_frontend")
        .ok_or("missing fe")?
        .clone();
    diff_agent.id = AgentId::new("agt_old_diff_file");
    diff_agent.name = "Old Diff Agent".to_owned();
    if let AgentRuntimeConfig::CliHarness {
        ref mut main_prompt,
        ..
    } = diff_agent.runtime
    {
        *main_prompt = "ROW_DIFF_AGENT_PROMPT".to_owned();
    }

    let base_tpl = flow_daemon::agent_configs::preconfigured_flow_graph_templates()
        .into_iter()
        .next()
        .ok_or("missing template")?;
    let make_old_flow = |id: &str, name: &str| {
        let mut flow = base_tpl.clone();
        flow.id = FlowId::from(id);
        flow.name = name.to_owned();
        if let Some(ref mut meta) = flow.ui_meta {
            meta.is_template = false;
        }
        flow
    };
    let old_flow = make_old_flow("flw_old_no_file", "Old Flow Without File");
    let diff_flow = make_old_flow("flw_old_diff_file", "Old Diff Flow");
    let same_flow = make_old_flow("flw_old_same_file", "Old Same Flow");

    let diff_agent_old_bytes = b"{\"schema_version\":1,\"agent_id\":\"agt_old_diff_file\",\"main_prompt\":\"HAND_EDITED_DISK\"}\n";
    let diff_flow_old_bytes = b"{ hand-written non-json flow note\n";
    let expected_diff_agent_export = format!(
        "{}\n",
        serde_json::to_string_pretty(
            &export_agent_config_file(&diff_agent, registry.as_ref()).ok_or("export diff_agent")?
        )?
    );
    let expected_diff_flow_export = format!(
        "{}\n",
        serde_json::to_string_pretty(&TurnRoundFlowEngine.extract_config_file(&diff_flow, false)?)?
    );
    let same_flow_export = format!(
        "{}\n",
        serde_json::to_string_pretty(&TurnRoundFlowEngine.extract_config_file(&same_flow, false)?)?
    );
    let diff_agent_runtime_json = serde_json::to_string(&diff_agent.runtime)?;
    let diff_flow_graph_json = serde_json::to_string(&diff_flow)?;

    let db = DaemonDb::connect(&data_dir).await?;
    for (prof, created_ms, updated_ms, write_copy) in [
        (&old_raw, 1_000_i64, 1_000_i64, false),
        (&untouched_be, 2_000, 2_000, true),
        (&edited_qa, 2_000, 3_000, true),
        (&diff_agent, 4_000, 4_000, false),
    ] {
        sqlx::query(
            "INSERT INTO agent_profiles (id, project_id, name, role, avatar_cas_hash, runtime_json, output_contract_json, budgets_json, created_at_utc_ms, updated_at_utc_ms, content_hash)
             VALUES (?1, NULL, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8, NULL)",
        )
        .bind(prof.id.as_str())
        .bind(&prof.name)
        .bind(&prof.role)
        .bind(serde_json::to_string(&prof.runtime)?)
        .bind(serde_json::to_string(&prof.output_contract)?)
        .bind(serde_json::to_string(&prof.budgets)?)
        .bind(created_ms)
        .bind(updated_ms)
        .execute(db.pool())
        .await?;
        if let Some(ref meta) = prof.ui_meta {
            sqlx::query("INSERT INTO agent_ui_metadata (agent_id, ui_meta_json) VALUES (?1, ?2)")
                .bind(prof.id.as_str())
                .bind(serde_json::to_string(meta)?)
                .execute(db.pool())
                .await?;
        }
        if write_copy && let Some(cfg) = export_agent_config_file(prof, registry.as_ref()) {
            std::fs::write(
                agent_config_path(&data_dir, &prof.id),
                format!("{}\n", serde_json::to_string_pretty(&cfg)?),
            )?;
        }
    }
    std::fs::write(
        agent_config_path(&data_dir, &diff_agent.id),
        diff_agent_old_bytes,
    )?;

    for (flow, updated_ms) in [
        (&old_flow, 12345_i64),
        (&diff_flow, 23456),
        (&same_flow, 34567),
    ] {
        sqlx::query(
            "INSERT INTO flows (id, name, description, graph_json, node_count, edge_count, updated_at_ms, content_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
        )
        .bind(flow.id.as_str())
        .bind(&flow.name)
        .bind(&flow.description)
        .bind(serde_json::to_string(flow)?)
        .bind(i64::try_from(flow.nodes.len())?)
        .bind(i64::try_from(flow.edges.len())?)
        .bind(updated_ms)
        .execute(db.pool())
        .await?;
    }
    std::fs::write(
        flow_config_path(&data_dir, &diff_flow.id),
        diff_flow_old_bytes,
    )?;
    std::fs::write(
        flow_config_path(&data_dir, &same_flow.id),
        &same_flow_export,
    )?;
    db.pool().close().await;

    // Simulate upgrading to a release where shipped backend & qa presets changed.
    for (id, prompt) in [
        ("agt_starter_backend", "SHIPPED_UPGRADED_BE_V2"),
        ("agt_starter_qa", "SHIPPED_QA_IGNORED"),
    ] {
        let p = defs_dir.join("agents").join(format!("{id}.json"));
        let mut c: AgentConfigFile = serde_json::from_str(&std::fs::read_to_string(&p)?)?;
        c.main_prompt = prompt.to_owned();
        std::fs::write(&p, serde_json::to_string_pretty(&c)?)?;
    }

    let d1 = start_spec004_daemon(&data_dir, None).await?;
    let (raw_path, flow_path) = (
        agent_config_path(&data_dir, &old_raw.id),
        flow_config_path(&data_dir, &old_flow.id),
    );
    let (diff_agent_path, diff_flow_path) = (
        agent_config_path(&data_dir, &diff_agent.id),
        flow_config_path(&data_dir, &diff_flow.id),
    );
    let diff_agent_backup = data_dir.join("agents/.agt_old_diff_file.json.pre-upgrade");
    let diff_flow_backup = data_dir.join("flows/.flw_old_diff_file.json.pre-upgrade");
    let qa_backup = data_dir.join("agents/.agt_starter_qa.json.pre-upgrade");
    let same_flow_backup = data_dir.join("flows/.flw_old_same_file.json.pre-upgrade");
    assert!(raw_path.is_file() && flow_path.is_file());
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&d1, Method::GET, "/api/agents/agt_old_raw_user", None)
                .await?
                .1
        ),
        Some("OLD_RAW_PROMPT")
    );
    assert_eq!(
        send_json::<FlowGraph>(&d1, Method::GET, "/api/flows/flw_old_no_file", None)
            .await?
            .1
            .name,
        "Old Flow Without File"
    );

    // Differing pre-upgrade files are renamed to .<id>.json.pre-upgrade, exports match rows, rows stay unchanged, and equal files leave no backup.
    assert_eq!(std::fs::read(&diff_agent_backup)?, diff_agent_old_bytes);
    assert_eq!(std::fs::read(&diff_flow_backup)?, diff_flow_old_bytes);
    assert_eq!(
        std::fs::read_to_string(&diff_agent_path)?,
        expected_diff_agent_export
    );
    assert_eq!(
        std::fs::read_to_string(&diff_flow_path)?,
        expected_diff_flow_export
    );
    assert!(!qa_backup.exists() && !same_flow_backup.exists());

    let diff_agent_row_1: (String, i64, Option<String>) = sqlx::query_as("SELECT runtime_json, updated_at_utc_ms, content_hash FROM agent_profiles WHERE id = 'agt_old_diff_file'")
        .fetch_one(d1.state().db.pool()).await?;
    let diff_flow_row_1: (String, i64, Option<String>) = sqlx::query_as(
        "SELECT graph_json, updated_at_ms, content_hash FROM flows WHERE id = 'flw_old_diff_file'",
    )
    .fetch_one(d1.state().db.pool())
    .await?;
    assert_eq!(diff_agent_row_1.0, diff_agent_runtime_json);
    assert_eq!(diff_agent_row_1.1, 4_000);
    assert!(diff_agent_row_1.2.is_some());
    assert_eq!(diff_flow_row_1.0, diff_flow_graph_json);
    assert_eq!(diff_flow_row_1.1, 23456);
    assert!(diff_flow_row_1.2.is_some());

    let (_, listed_agents): (_, Vec<AgentProfile>) =
        send_json(&d1, Method::GET, "/api/agents", None).await?;
    assert!(
        !listed_agents
            .iter()
            .any(|a| a.id.as_str().starts_with('.') || a.id.as_str().contains("pre-upgrade"))
    );
    let (_, listed_flows): (_, Vec<FlowSummary>) =
        send_json(&d1, Method::GET, "/api/flows", None).await?;
    let mut flow_ids: Vec<&str> = listed_flows.iter().map(|f| f.id.as_str()).collect();
    flow_ids.sort_unstable();
    assert_eq!(
        flow_ids,
        vec!["flw_old_diff_file", "flw_old_no_file", "flw_old_same_file"]
    );

    // (iii) Untouched seeded preset copy is removed and updated shipped definition wins; app-edited preset keeps user file.
    assert!(!agent_config_path(&data_dir, &untouched_be.id).exists());
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&d1, Method::GET, "/api/agents/agt_starter_backend", None)
                .await?
                .1
        ),
        Some("SHIPPED_UPGRADED_BE_V2")
    );
    assert!(agent_config_path(&data_dir, &edited_qa.id).is_file());
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&d1, Method::GET, "/api/agents/agt_starter_qa", None)
                .await?
                .1
        ),
        Some("USER_PRE_UPGRADE_QA")
    );

    // Snapshot files + raw SQLite rows after first start, and create archived agent with avatar for (ii).
    let (raw_bytes_1, flow_bytes_1) = (std::fs::read(&raw_path)?, std::fs::read(&flow_path)?);
    let raw_row_1: (String, i64, Option<String>) = sqlx::query_as("SELECT runtime_json, updated_at_utc_ms, content_hash FROM agent_profiles WHERE id = 'agt_old_raw_user'")
        .fetch_one(d1.state().db.pool()).await?;
    let flow_row_1: (String, i64, Option<String>) = sqlx::query_as(
        "SELECT graph_json, updated_at_ms, content_hash FROM flows WHERE id = 'flw_old_no_file'",
    )
    .fetch_one(d1.state().db.pool())
    .await?;
    assert!(raw_row_1.2.is_some() && flow_row_1.2.is_some());

    let quota = vec![PlanQuotaWindow {
        label: "5h".to_owned(),
        used_percent: 42,
        reset_note: "in 2h".to_owned(),
    }];
    let (_, archived): (_, AgentProfile) = send_json(
        &d1,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(CreateAgentProfileRequest {
            project_id: None,
            name: "Archived Avatar Agent".to_owned(),
            role: "Reviewer".to_owned(),
            avatar_cas_hash: None,
            runtime: old_raw.runtime.clone(),
            output_contract: OutputContract::Any,
            budgets: old_raw.budgets.clone(),
            ui_meta: Some(AgentUiMetadata {
                archived: true,
                quota_windows: quota.clone(),
                ..AgentUiMetadata::default()
            }),
            loop_guard: None,
        })?),
    )
    .await?;
    let archived_path = agent_config_path(&data_dir, &archived.id);
    d1.shutdown().await;

    // Edit archived agent's file between starts without touching old_raw or old_flow.
    let mut arch_cfg: AgentConfigFile =
        serde_json::from_str(&std::fs::read_to_string(&archived_path)?)?;
    arch_cfg.main_prompt = "ARCHIVED_EDITED_V2".to_owned();
    std::fs::write(&archived_path, serde_json::to_string_pretty(&arch_cfg)?)?;

    let d2 = start_spec004_daemon(&data_dir, None).await?;
    assert_eq!(std::fs::read(&raw_path)?, raw_bytes_1);
    assert_eq!(std::fs::read(&flow_path)?, flow_bytes_1);
    assert_eq!(std::fs::read(&diff_agent_backup)?, diff_agent_old_bytes);
    assert_eq!(std::fs::read(&diff_flow_backup)?, diff_flow_old_bytes);
    assert_eq!(
        std::fs::read_to_string(&diff_agent_path)?,
        expected_diff_agent_export
    );
    assert_eq!(
        std::fs::read_to_string(&diff_flow_path)?,
        expected_diff_flow_export
    );
    assert!(!qa_backup.exists() && !same_flow_backup.exists());
    let raw_row_2: (String, i64, Option<String>) = sqlx::query_as("SELECT runtime_json, updated_at_utc_ms, content_hash FROM agent_profiles WHERE id = 'agt_old_raw_user'")
        .fetch_one(d2.state().db.pool()).await?;
    let flow_row_2: (String, i64, Option<String>) = sqlx::query_as(
        "SELECT graph_json, updated_at_ms, content_hash FROM flows WHERE id = 'flw_old_no_file'",
    )
    .fetch_one(d2.state().db.pool())
    .await?;
    let diff_agent_row_2: (String, i64, Option<String>) = sqlx::query_as("SELECT runtime_json, updated_at_utc_ms, content_hash FROM agent_profiles WHERE id = 'agt_old_diff_file'")
        .fetch_one(d2.state().db.pool()).await?;
    let diff_flow_row_2: (String, i64, Option<String>) = sqlx::query_as(
        "SELECT graph_json, updated_at_ms, content_hash FROM flows WHERE id = 'flw_old_diff_file'",
    )
    .fetch_one(d2.state().db.pool())
    .await?;
    assert_eq!(raw_row_2, raw_row_1);
    assert_eq!(flow_row_2, flow_row_1);
    assert_eq!(diff_agent_row_2, diff_agent_row_1);
    assert_eq!(diff_flow_row_2, diff_flow_row_1);

    let (_, got_arch): (_, AgentProfile) = send_json(
        &d2,
        Method::GET,
        &format!("/api/agents/{}", archived.id),
        None,
    )
    .await?;
    assert_eq!(agent_main_prompt(&got_arch), Some("ARCHIVED_EDITED_V2"));
    let got_meta = got_arch.ui_meta.ok_or("missing ui_meta")?;
    assert!(got_meta.archived);
    assert_eq!(got_meta.quota_windows, quota);

    d2.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn file_first_write_failure_unreadable_dir_and_custom_program_preserve_state() -> TestResult {
    use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    tokio::fs::create_dir_all(data_dir.join("agents")).await?;

    let legacy_pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(data_dir.join("state.db"))
            .create_if_missing(true),
    )
    .await?;
    sqlx::raw_sql(
        "CREATE TABLE flows (id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL, \
         graph_json TEXT NOT NULL, node_count INTEGER NOT NULL, edge_count INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL); \
         CREATE TABLE agent_profiles (id TEXT PRIMARY KEY, project_id TEXT, name TEXT NOT NULL, \
         name_lower TEXT GENERATED ALWAYS AS (LOWER(name)) STORED, role TEXT NOT NULL, avatar_cas_hash TEXT, \
         runtime_json TEXT NOT NULL, output_contract_json TEXT NOT NULL, budgets_json TEXT NOT NULL, \
         created_at_utc_ms INTEGER NOT NULL, updated_at_utc_ms INTEGER NOT NULL); \
         INSERT INTO agent_profiles (id, project_id, name, role, runtime_json, output_contract_json, budgets_json, created_at_utc_ms, updated_at_utc_ms) \
         VALUES ('agt_legacy_row', NULL, 'Legacy Row', 'Dev', \
         '{\"runtime_kind\":\"cli_harness\",\"provider\":\"ClaudeCode\",\"model\":\"claude-sonnet-4-6\",\"effort\":null,\"system_prompt\":\"\",\"main_prompt\":\"ROW_WINS_ONCE_PROMPT\",\"tools\":{\"read\":true,\"edit\":false,\"shell\":false,\"web\":false,\"library_item_ids\":[]}}', \
         '{\"kind\":\"any\"}', '{\"timeout_secs\":60}', 1000, 1000);",
    ).execute(&legacy_pool).await?;
    legacy_pool.close().await;

    let stale_file = serde_json::json!({
        "schema_version": 1, "agent_id": "agt_legacy_row", "name": "Legacy Row", "role": "Dev",
        "category": "Dev", "backing_kind": "ConfigFile", "harness_class": "ClaudeCodeHarness",
        "provider": "ClaudeCode", "model": "claude-sonnet-4-6", "effort": null,
        "system_prompt": "", "main_prompt": "STALE_DISK_PROMPT", "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [], "budgets": { "timeout_secs": 60 }
    });
    tokio::fs::write(
        agent_config_path(&data_dir, &flow_contracts::AgentId::new("agt_legacy_row")),
        serde_json::to_string_pretty(&stale_file)?,
    )
    .await?;

    let daemon = start_spec004_daemon(&data_dir, None).await?;
    let (_, upgraded): (_, AgentProfile) =
        send_json(&daemon, Method::GET, "/api/agents/agt_legacy_row", None).await?;
    assert_eq!(agent_main_prompt(&upgraded), Some("ROW_WINS_ONCE_PROMPT"));

    // (vi) Creating or updating a global CustomProgram agent answers 422.
    let custom_prog_rt = AgentRuntimeConfig::CustomProgram {
        source_path: PathBuf::from("worker.py"),
        approved_hash: None,
        recognized_framework: None,
        enabled: true,
        library_item_id: None,
        entry_rel_path: None,
        declared_env_names: None,
        declared_timeout_secs: None,
        model_hint: None,
        declaration_hash: None,
        declared_inputs: None,
        declared_outputs: None,
    };
    let (cp_st, cp_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(CreateAgentProfileRequest {
            project_id: None,
            name: "Custom Prog".to_owned(),
            role: "Dev".to_owned(),
            avatar_cas_hash: None,
            runtime: custom_prog_rt.clone(),
            output_contract: OutputContract::Any,
            budgets: upgraded.budgets.clone(),
            ui_meta: None,
            loop_guard: None,
        })?),
    )
    .await?;
    assert_eq!(cp_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        cp_err
            .fields
            .iter()
            .any(|f| f.field == "runtime.runtime_kind")
    );
    let mut direct_cp = upgraded.clone();
    direct_cp.id = flow_contracts::AgentId::new("agt_direct_cp");
    direct_cp.runtime = custom_prog_rt;
    let direct_err = flow_daemon::agent_configs::persist_global_agent_profile_file_first(
        &daemon.state().db,
        &data_dir,
        &direct_cp,
        daemon.state().harness_registry.as_ref(),
        false,
        None,
    )
    .await
    .err()
    .ok_or("expected 422")?;
    assert!(format!("{direct_err:?}").contains("unsupported_agent_kind"));

    // Seed one valid flow, then block `flows` and `agents` folders so create & update (iv) fail without mutating DB.
    let (_, templates): (_, Vec<FlowGraph>) =
        send_json(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    let mut existing_flow = templates.first().ok_or("missing template")?.clone();
    existing_flow.id = flow_contracts::FlowId::from("flw_saved");
    existing_flow.name = "Original Saved Flow".to_owned();
    if let Some(ref mut meta) = existing_flow.ui_meta {
        meta.is_template = false;
    }
    assert_eq!(
        send_raw(
            &daemon,
            Method::PUT,
            "/api/flows/flw_saved",
            Some(serde_json::to_value(&existing_flow)?)
        )
        .await?
        .0,
        StatusCode::OK
    );

    tokio::fs::remove_dir_all(data_dir.join("flows")).await?;
    tokio::fs::write(data_dir.join("flows"), "not-a-dir").await?;
    let mut blocked_flow = existing_flow.clone();
    blocked_flow.id = flow_contracts::FlowId::from("flw_blocked");
    assert_eq!(
        send_raw(
            &daemon,
            Method::PUT,
            "/api/flows/flw_blocked",
            Some(serde_json::to_value(&blocked_flow)?)
        )
        .await?
        .0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert!(
        daemon
            .state()
            .db
            .get_flow(&blocked_flow.id)
            .await?
            .is_none()
    );
    let mut updated_flow = existing_flow;
    updated_flow.name = "Mutated Flow Name".to_owned();
    assert_eq!(
        send_raw(
            &daemon,
            Method::PUT,
            "/api/flows/flw_saved",
            Some(serde_json::to_value(&updated_flow)?)
        )
        .await?
        .0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        daemon
            .state()
            .db
            .get_flow(&updated_flow.id)
            .await?
            .map(|g| g.name),
        Some("Original Saved Flow".to_owned())
    );

    let before_agents = daemon.state().db.list_agents().await?;
    tokio::fs::remove_dir_all(data_dir.join("agents")).await?;
    tokio::fs::write(data_dir.join("agents"), "not-a-dir").await?;
    assert_eq!(
        send_raw(
            &daemon,
            Method::POST,
            "/api/agents",
            Some(serde_json::to_value(CreateAgentProfileRequest {
                project_id: None,
                name: "Blocked Agent".to_owned(),
                role: "Dev".to_owned(),
                avatar_cas_hash: None,
                runtime: upgraded.runtime.clone(),
                output_contract: OutputContract::Any,
                budgets: upgraded.budgets.clone(),
                ui_meta: None,
                loop_guard: None,
            })?)
        )
        .await?
        .0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let mut failed_upd_rt = upgraded.runtime.clone();
    if let AgentRuntimeConfig::CliHarness {
        ref mut main_prompt,
        ..
    } = failed_upd_rt
    {
        *main_prompt = "SHOULD_NOT_PERSIST".to_owned();
    }
    assert_eq!(
        send_raw(
            &daemon,
            Method::PUT,
            "/api/agents/agt_legacy_row",
            Some(serde_json::to_value(UpdateAgentProfileRequest {
                name: upgraded.name.clone(),
                role: upgraded.role.clone(),
                avatar_cas_hash: None,
                runtime: failed_upd_rt,
                output_contract: upgraded.output_contract.clone(),
                budgets: upgraded.budgets.clone(),
                ui_meta: upgraded.ui_meta.clone(),
                loop_guard: None,
                origin: None,
            })?)
        )
        .await?
        .0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&daemon, Method::GET, "/api/agents/agt_legacy_row", None)
                .await?
                .1
        ),
        Some("ROW_WINS_ONCE_PROMPT")
    );
    assert_eq!(
        daemon.state().db.list_agents().await?.len(),
        before_agents.len()
    );
    daemon.shutdown().await;

    // (v) Restarting with an unreadable `agents` folder (and `flows` folder) prunes nothing.
    let restarted = start_spec004_daemon(&data_dir, None).await?;
    assert_eq!(
        restarted.state().db.list_agents().await?.len(),
        before_agents.len()
    );
    assert_eq!(
        agent_main_prompt(
            &send_json::<AgentProfile>(&restarted, Method::GET, "/api/agents/agt_legacy_row", None)
                .await?
                .1
        ),
        Some("ROW_WINS_ONCE_PROMPT")
    );
    assert_eq!(
        send_json::<FlowGraph>(&restarted, Method::GET, "/api/flows/flw_saved", None)
            .await?
            .1
            .name,
        "Original Saved Flow"
    );
    restarted.shutdown().await;

    Ok(())
}
