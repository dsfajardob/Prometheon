#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
    AgentRuntimeConfig, AgentUiMetadata, ApiErrorEnvelope, CliProviderDetector,
    CreateAgentProfileRequest, DetectedProvider, EffortId, FlowGraph, HarnessCommandReport,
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
    async fn detect_providers(&self, _force_refresh: bool) -> Vec<DetectedProvider> {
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
                DetectedProvider {
                    id: desc.harness_id,
                    display_name: desc.display_name,
                    binary_name: desc.binary_name,
                    installed,
                    version: installed.then(|| "1.0.0-stub".to_owned()),
                    resolved_path,
                    catalog_models: Vec::new(),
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
        DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            max_concurrency: 4,
            static_dir: None,
            allowed_origins: Vec::new(),
        },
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

    let daemon =
        start_spec004_daemon(data_dir.path(), Some(bin_dir.path().to_path_buf())).await?;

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
    assert_eq!(
        agy.descriptor.default_model.as_deref(),
        Some("gemini-4-carbon")
    );
    assert!(!agy.descriptor.models.is_empty());
    assert!(agy.descriptor.commands.iter().any(|c| c.command == "/status"));
    assert!(agy.descriptor.commands.iter().any(|c| c.command == "/usage"));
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
    ] {
        assert!(config_agents.iter().any(|a| a.id.as_str() == bonus_id));
    }

    // Exactly expected.config_file .json files exist in {data_dir}/agents/
    let agents_dir = data_dir.path().join("agents");
    let mut disk_json_count = 0usize;
    let mut entries = tokio::fs::read_dir(&agents_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.path().extension().and_then(|e| e.to_str()) == Some("json") {
            disk_json_count += 1;
        }
    }
    assert_eq!(disk_json_count, expected.config_file);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn start_daemon_seeds_all_defined_agents_automatically() -> TestResult {
    let expected = count_agent_definitions_on_disk()?;
    assert!(expected.total > 0);
    let data_dir = TempDir::new()?;
    let daemon = start_daemon(DaemonConfig {
        data_dir: data_dir.path().to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 2,
        static_dir: None,
        allowed_origins: Vec::new(),
    })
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
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: vec!["claude-opus-4-6".to_owned()],
        fallback_when_judging: false,
        quota_windows: vec![],
        backing_kind: None,
        harness_class: None,
        config_file_path: None,
        capabilities: None,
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
        },
        output_contract: created.output_contract.clone(),
        budgets: created.budgets.clone(),
        ui_meta: None,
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
    assert_eq!(usage_report.invoked, "agy usage");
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
            "/status",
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
        assert_eq!(status, expected_status, "unexpected status for {uri} {command}");
        if let Some(code) = expected_code {
            assert!(
                err.fields.iter().any(|f| f.code == code),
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
    assert_eq!(templates.len(), 7);

    for expected_id in [
        "tpl_software_factory",
        "tpl_nano_banana_studio",
        "tpl_code_qa_loop",
        "tpl_direct_cli_harness",
        "flw_single_agent",
        "tpl_parallel_fanout",
        "tpl_bounded_loop",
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

    let cases = [
        (
            "ClaudeCode",
            InvocationPreviewRequest {
                model: Some("claude-opus-4-6".to_owned()),
                effort: Some(EffortId::new("high")),
                system_prompt: "Keep types strict.".to_owned(),
                prompt: "Run checks".to_owned(),
            },
            "claude",
            vec![
                "--print",
                "--output-format",
                "json",
                "--model",
                "claude-opus-4-6",
                "--effort",
                "high",
                "--append-system-prompt",
                "Keep types strict.",
                "Run checks",
            ],
        ),
        (
            "Codex",
            InvocationPreviewRequest {
                model: Some("gpt-5.4".to_owned()),
                effort: Some(EffortId::new("high")),
                system_prompt: "Sys".to_owned(),
                prompt: "Task".to_owned(),
            },
            "codex",
            vec![
                "exec",
                "--json",
                "--model",
                "gpt-5.4",
                "-c",
                "model_reasoning_effort=\"high\"",
                "Sys\n\nTask",
            ],
        ),
        (
            "Hermes",
            InvocationPreviewRequest {
                model: None,
                effort: None,
                system_prompt: String::new(),
                prompt: "Hello".to_owned(),
            },
            "hermes",
            vec!["chat", "--query", "Hello"],
        ),
    ];

    for (harness_id, req, expected_program, expected_args) in cases {
        let (status, preview): (_, InvocationPreview) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/harnesses/{harness_id}/invocation-preview"),
            Some(serde_json::to_value(&req)?),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "unexpected status for {harness_id}");
        assert_eq!(preview.program, expected_program);
        assert_eq!(preview.args, expected_args);
    }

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
    for known in ["ClaudeCode", "Codex", "Antigravity", "Pi", "Hermes", "OpenCode"] {
        assert!(
            err.detail.contains(known),
            "expected '{known}' in 404 detail: {}",
            err.detail
        );
    }

    daemon.shutdown().await;
    Ok(())
}
