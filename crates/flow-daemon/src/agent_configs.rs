#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::HashSet,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, post},
};
use flow_contracts::{
    AgentBackingKind, AgentCategory, AgentConfigFile, AgentConfigFileDocument, AgentId,
    AgentProfile, AgentRuntimeConfig, AgentUiMetadata, AssetHandle, AssetKind, Blake3Hash,
    CliProviderId, ContractError, DataPredicate, EdgeInteraction, EdgeKind, EffortLevel,
    ExecuteHarnessCommandRequest, ExecuteHarnessCommandResponse, FieldValidationError, FlowEdge,
    FlowEngineBackend, FlowGateRole, FlowGraph, FlowGraphUiMeta, FlowId, FlowInputMediaKind,
    FlowNode, FlowNodeUiMeta, FlowRoundDef, FlowTurnDef, FlowValue, GitSnapshot,
    HarnessClassDescriptor, InvocationBudgets, LoopPolicy, NodeId, NodeKind, NodePosition,
    OutputContract, OutputKind, PortId, ToolPermissions, default_ports_for_kind, now_utc_ms,
    ports,
};
use flow_engine::TurnRoundFlowEngine;
use flow_harnesses::{all_harness_descriptors, harness_backend_for};
use tokio::io::AsyncWriteExt;

use crate::{
    db::DaemonDb,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
};

const AGENTS_SUBDIR: &str = "agents";

// ─── AGENT CONFIG FILE STORE ────────────────────────────────────────────────

/// Validates that `agent_id` contains only safe ASCII alphanumeric, `_`, or `-` characters.
pub fn validate_safe_agent_id(agent_id: &AgentId) -> std::io::Result<&str> {
    let raw = agent_id.as_str();
    if !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(raw)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid agent id '{raw}' for config file path"),
        ))
    }
}

/// Returns the deterministic path `{data_dir}/agents/{agent_id}.json`, neutralizing any unsafe
/// characters so path traversal is impossible.
#[must_use]
pub fn agent_config_path(data_dir: &Path, agent_id: &AgentId) -> PathBuf {
    let safe_stem = match validate_safe_agent_id(agent_id) {
        Ok(valid) => valid.to_owned(),
        Err(_) => {
            let sanitized: String = agent_id
                .as_str()
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            if sanitized.is_empty() {
                "invalid_agent".to_owned()
            } else {
                sanitized
            }
        }
    };
    data_dir.join(AGENTS_SUBDIR).join(format!("{safe_stem}.json"))
}

fn backing_kind_for_profile(profile: &AgentProfile) -> AgentBackingKind {
    profile
        .ui_meta
        .as_ref()
        .and_then(|meta| meta.backing_kind)
        .unwrap_or(AgentBackingKind::ConfigFile)
}

/// Builds a declarative [`AgentConfigFile`] (`schema_version: 1`) pointing to `harness_class`
/// whenever `profile` is a `CliHarness` agent whose `ui_meta.backing_kind` is NOT
/// `Some(AgentBackingKind::CliHarnessClass)`.
#[must_use]
pub fn build_agent_config_file(profile: &AgentProfile) -> Option<AgentConfigFile> {
    if backing_kind_for_profile(profile) == AgentBackingKind::CliHarnessClass {
        return None;
    }

    let AgentRuntimeConfig::CliHarness {
        provider,
        model,
        effort,
        system_prompt,
        main_prompt,
        tools,
    } = &profile.runtime
    else {
        return None;
    };

    let backend = harness_backend_for(*provider);
    let ui_meta = profile.ui_meta.as_ref();

    let capabilities = ui_meta
        .and_then(|meta| meta.capabilities.clone())
        .unwrap_or_else(|| backend.capabilities());

    Some(AgentConfigFile {
        schema_version: 1,
        agent_id: profile.id.clone(),
        name: profile.name.clone(),
        role: profile.role.clone(),
        category: ui_meta.map_or(AgentCategory::None, |meta| meta.category),
        backing_kind: Some(AgentBackingKind::ConfigFile),
        harness_class: provider.harness_class_name().to_owned(),
        provider: *provider,
        model: model.clone(),
        effort: *effort,
        system_prompt: system_prompt.clone(),
        main_prompt: main_prompt.clone(),
        output_contract: profile.output_contract.clone(),
        tools: tools.clone(),
        fallback_models: ui_meta
            .map(|meta| meta.fallback_models.clone())
            .unwrap_or_default(),
        fallback_when_judging: ui_meta.is_some_and(|meta| meta.fallback_when_judging),
        capabilities,
        budgets: profile.budgets.clone(),
        icon_glyph: ui_meta.and_then(|meta| meta.icon_glyph.clone()),
        icon_color: ui_meta.and_then(|meta| meta.icon_color.clone()),
    })
}

async fn atomic_write_json(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("agent.json");
    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await?;
    file.write_all(contents.as_bytes()).await?;
    file.sync_all().await?;
    drop(file);

    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    Ok(())
}

/// Synchronizes `{data_dir}/agents/{id}.json` on disk for `profile`.
///
/// Removes any stale config file and returns `Ok(None)` for `CliHarnessClass` agents;
/// otherwise writes pretty JSON and returns `Ok(Some(path))`.
pub async fn sync_agent_config_file_on_disk(
    data_dir: &Path,
    profile: &AgentProfile,
) -> std::io::Result<Option<PathBuf>> {
    let _ = validate_safe_agent_id(&profile.id)?;
    let path = agent_config_path(data_dir, &profile.id);

    let Some(config) = build_agent_config_file(profile) else {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        return Ok(None);
    };

    let pretty = serde_json::to_string_pretty(&config)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    atomic_write_json(&path, &format!("{pretty}\n")).await?;
    Ok(Some(path))
}

/// Deletes `{data_dir}/agents/{id}.json` if present.
pub async fn delete_agent_config_file_on_disk(
    data_dir: &Path,
    agent_id: &AgentId,
) -> std::io::Result<()> {
    let _ = validate_safe_agent_id(agent_id)?;
    let path = agent_config_path(data_dir, agent_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Loads the [`AgentConfigFileDocument`] for `profile`, generating `{data_dir}/agents/{id}.json`
/// on demand for `ConfigFile` agents if missing on disk.
pub async fn load_agent_config_document(
    data_dir: &Path,
    profile: &AgentProfile,
) -> Result<AgentConfigFileDocument, std::io::Error> {
    let safe_id = validate_safe_agent_id(&profile.id)?;

    match &profile.runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            ..
        } => {
            let harness_class = provider.harness_class_name().to_owned();
            if backing_kind_for_profile(profile) == AgentBackingKind::CliHarnessClass {
                let backend = harness_backend_for(*provider);
                let capabilities = profile
                    .ui_meta
                    .as_ref()
                    .and_then(|meta| meta.capabilities.clone())
                    .unwrap_or_else(|| backend.capabilities());
                let class_binding = serde_json::json!({
                    "backing_kind": AgentBackingKind::CliHarnessClass,
                    "agent_id": profile.id,
                    "name": profile.name,
                    "role": profile.role,
                    "provider": provider,
                    "harness_class": harness_class,
                    "binary_name": provider.binary_name(),
                    "model": model,
                    "effort": effort,
                    "capabilities": capabilities,
                    "commands": backend.supported_commands(),
                });
                let raw_json = serde_json::to_string_pretty(&class_binding)
                    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

                return Ok(AgentConfigFileDocument {
                    agent_id: profile.id.clone(),
                    backing_kind: AgentBackingKind::CliHarnessClass,
                    harness_class,
                    file_path: None,
                    config: None,
                    raw_json,
                });
            }

            let disk_path = agent_config_path(data_dir, &profile.id);
            let raw_json = match tokio::fs::read_to_string(&disk_path).await {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let _ = sync_agent_config_file_on_disk(data_dir, profile).await?;
                    tokio::fs::read_to_string(&disk_path).await?
                }
                Err(err) => return Err(err),
            };

            let config: Option<AgentConfigFile> = serde_json::from_str(&raw_json).ok();
            let relative_path = format!("{AGENTS_SUBDIR}/{safe_id}.json");

            Ok(AgentConfigFileDocument {
                agent_id: profile.id.clone(),
                backing_kind: AgentBackingKind::ConfigFile,
                harness_class,
                file_path: Some(relative_path),
                config,
                raw_json,
            })
        }
        AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
        } => {
            let doc = serde_json::json!({
                "backing_kind": AgentBackingKind::ConfigFile,
                "agent_id": profile.id,
                "name": profile.name,
                "runtime_kind": "custom_program",
                "source_path": source_path,
                "approved_hash": approved_hash,
                "recognized_framework": recognized_framework,
                "enabled": enabled,
            });
            let raw_json = serde_json::to_string_pretty(&doc)
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

            Ok(AgentConfigFileDocument {
                agent_id: profile.id.clone(),
                backing_kind: AgentBackingKind::ConfigFile,
                harness_class: "CustomProgram".to_owned(),
                file_path: Some(source_path.to_string_lossy().into_owned()),
                config: None,
                raw_json,
            })
        }
    }
}

// ─── 14 PRE-CONFIGURED AGENTS ───────────────────────────────────────────────

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}

fn default_tools(shell: bool, web: bool, library_item_ids: Vec<&str>) -> ToolPermissions {
    ToolPermissions {
        read: true,
        edit: true,
        shell,
        web,
        library_item_ids: library_item_ids.into_iter().map(str::to_owned).collect(),
    }
}

struct RawCliAgentSpec<'a> {
    id: &'a str,
    name: &'a str,
    provider: CliProviderId,
    model: &'a str,
    capabilities: Vec<&'a str>,
    icon_glyph: &'a str,
    icon_color: &'a str,
}

fn make_raw_cli_agent(spec: RawCliAgentSpec<'_>, ts_ms: i64) -> AgentProfile {
    AgentProfile {
        id: AgentId::new(spec.id),
        project_id: None,
        name: spec.name.to_owned(),
        role: "CLI Harness".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: spec.provider,
            model: spec.model.to_owned(),
            effort: Some(EffortLevel::High),
            system_prompt: String::new(),
            main_prompt: String::new(),
            tools: default_tools(true, true, Vec::new()),
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: nz(300),
            max_turns: Some(nz(12)),
            max_consults: Some(3),
        },
        ui_meta: Some(AgentUiMetadata {
            category: AgentCategory::Cli,
            archived: false,
            icon_glyph: Some(spec.icon_glyph.to_owned()),
            icon_color: Some(spec.icon_color.to_owned()),
            brain_write: false,
            stop_on_repeat: false,
            fallback_models: Vec::new(),
            fallback_when_judging: false,
            quota_windows: Vec::new(),
            backing_kind: Some(AgentBackingKind::CliHarnessClass),
            harness_class: Some(spec.provider.harness_class_name().to_owned()),
            config_file_path: None,
            capabilities: Some(spec.capabilities.into_iter().map(str::to_owned).collect()),
        }),
        created_at_utc_ms: ts_ms,
        updated_at_utc_ms: ts_ms,
    }
}

struct PresetAgentSpec<'a> {
    id: &'a str,
    name: &'a str,
    role: &'a str,
    category: AgentCategory,
    provider: CliProviderId,
    model: &'a str,
    system_prompt: &'a str,
    main_prompt: &'a str,
    output_contract: OutputContract,
    tools: ToolPermissions,
    capabilities: Option<Vec<&'a str>>,
    icon_glyph: &'a str,
    icon_color: &'a str,
}

fn make_preset_config_agent(spec: PresetAgentSpec<'_>, ts_ms: i64) -> AgentProfile {
    let resolved_caps = spec
        .capabilities
        .map(|items| items.into_iter().map(str::to_owned).collect())
        .unwrap_or_else(|| harness_backend_for(spec.provider).capabilities());

    AgentProfile {
        id: AgentId::new(spec.id),
        project_id: None,
        name: spec.name.to_owned(),
        role: spec.role.to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: spec.provider,
            model: spec.model.to_owned(),
            effort: Some(EffortLevel::High),
            system_prompt: spec.system_prompt.to_owned(),
            main_prompt: spec.main_prompt.to_owned(),
            tools: spec.tools,
        },
        output_contract: spec.output_contract,
        budgets: InvocationBudgets {
            timeout_secs: nz(300),
            max_turns: Some(nz(12)),
            max_consults: Some(4),
        },
        ui_meta: Some(AgentUiMetadata {
            category: spec.category,
            archived: false,
            icon_glyph: Some(spec.icon_glyph.to_owned()),
            icon_color: Some(spec.icon_color.to_owned()),
            brain_write: false,
            stop_on_repeat: true,
            fallback_models: Vec::new(),
            fallback_when_judging: false,
            quota_windows: Vec::new(),
            backing_kind: Some(AgentBackingKind::ConfigFile),
            harness_class: Some(spec.provider.harness_class_name().to_owned()),
            config_file_path: Some(format!("{AGENTS_SUBDIR}/{}.json", spec.id)),
            capabilities: Some(resolved_caps),
        }),
        created_at_utc_ms: ts_ms,
        updated_at_utc_ms: ts_ms,
    }
}

/// Returns all 14 pre-configured global agents:
/// - 5 raw `CliHarnessClass` agents (`agy`, `claude`, `codex`, `pi`, `opencode`)
/// - 9 role preset `ConfigFile` agents (`Backend Dev`, `Frontend Dev`, `Systems Dev`,
///   `Nano Banana Artist`, `PM`, `QA`, `Architect`, `Deep Researcher`, `Technical Writer`)
#[must_use]
pub fn preconfigured_agent_profiles() -> Vec<AgentProfile> {
    let ts_ms = now_utc_ms();

    vec![
        // ── 5 Raw CliHarnessClass Agents ────────────────────────────────────
        make_raw_cli_agent(
            RawCliAgentSpec {
                id: "agt_cli_antigravity",
                name: "Antigravity",
                provider: CliProviderId::Antigravity,
                model: "gemini-4-carbon",
                capabilities: vec!["raw-cli", "nano-banana"],
                icon_glyph: "sparkles",
                icon_color: "#38bdf8",
            },
            ts_ms,
        ),
        make_raw_cli_agent(
            RawCliAgentSpec {
                id: "agt_cli_claude",
                name: "Claude Code",
                provider: CliProviderId::ClaudeCode,
                model: "claude-opus-4-6",
                capabilities: vec!["raw-cli", "slash-commands", "mcp", "worktree-aware"],
                icon_glyph: "terminal",
                icon_color: "#f97316",
            },
            ts_ms,
        ),
        make_raw_cli_agent(
            RawCliAgentSpec {
                id: "agt_cli_codex",
                name: "Codex",
                provider: CliProviderId::Codex,
                model: "gpt-5.4",
                capabilities: vec!["raw-cli", "slash-commands", "sandbox-exec", "worktree-aware"],
                icon_glyph: "cpu",
                icon_color: "#10b981",
            },
            ts_ms,
        ),
        make_raw_cli_agent(
            RawCliAgentSpec {
                id: "agt_cli_pi",
                name: "Pi",
                provider: CliProviderId::Pi,
                model: "pi-default",
                capabilities: vec!["raw-cli", "slash-commands", "minimal-agent"],
                icon_glyph: "compass",
                icon_color: "#a855f7",
            },
            ts_ms,
        ),
        make_raw_cli_agent(
            RawCliAgentSpec {
                id: "agt_cli_opencode",
                name: "OpenCode",
                provider: CliProviderId::OpenCode,
                model: "qwen3.5-4b-agentic-coder-v4-mlx",
                capabilities: vec!["raw-cli", "slash-commands", "local-models", "sessions"],
                icon_glyph: "code",
                icon_color: "#06b6d4",
            },
            ts_ms,
        ),
        // ── 9 Role Preset ConfigFile Agents ─────────────────────────────────
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_backend",
                name: "Backend Dev",
                role: "Backend Engineer",
                category: AgentCategory::Dev,
                provider: CliProviderId::Codex,
                model: "gpt-5.4",
                system_prompt: "You are a senior Rust and distributed-systems backend engineer. Enforce strict typing, zero unwrap/expect, clean trait boundaries, and comprehensive unit/integration tests.",
                main_prompt: "Implement the backend requirement for {{project.name}} inside {{project.root_path}}:\n\n{{brief}}\n\nRun verification checks and summarize modified modules.",
                output_contract: OutputContract::Code {
                    check_command: Some("cargo test --workspace".to_owned()),
                },
                tools: default_tools(true, false, Vec::new()),
                capabilities: None,
                icon_glyph: "server",
                icon_color: "#22c55e",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_frontend",
                name: "Frontend Dev",
                role: "Frontend Engineer",
                category: AgentCategory::Dev,
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6",
                system_prompt: "You are a senior React 19 + TypeScript 7 frontend engineer. Follow Prometheon UI rules: sober matte carbon surfaces (#0b0b0d / #121215 / border-zinc-800), plain user-first language over engine jargon, visible node output badges, progressive disclosure, strict specta contracts, and zero any/unsafe casts.",
                main_prompt: "Implement the frontend requirement for {{project.name}} inside {{project.root_path}}:\n\n{{brief}}\n\nVerify typechecks and tests pass.",
                output_contract: OutputContract::Code {
                    check_command: Some("pnpm test".to_owned()),
                },
                tools: default_tools(true, false, Vec::new()),
                capabilities: None,
                icon_glyph: "layout",
                icon_color: "#3b82f6",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_systems",
                name: "Systems Dev",
                role: "Systems & Tooling Engineer",
                category: AgentCategory::Dev,
                provider: CliProviderId::Antigravity,
                model: "gemini-4-neon",
                system_prompt: "You are a systems and tooling engineer specializing in process isolation, git worktrees, CAS storage, and cross-platform CLI reliability. Maintain strict lint cleanliness.",
                main_prompt: "Execute the systems engineering task for {{project.name}} at {{project.root_path}}:\n\n{{brief}}\n\nEnsure clippy passes with -D warnings.",
                output_contract: OutputContract::Code {
                    check_command: Some("cargo clippy --workspace".to_owned()),
                },
                tools: default_tools(true, false, Vec::new()),
                capabilities: None,
                icon_glyph: "wrench",
                icon_color: "#eab308",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_artist",
                name: "Nano Banana Artist",
                role: "Visual & Asset Artist",
                category: AgentCategory::Artist,
                provider: CliProviderId::Antigravity,
                model: "gemini-4-carbon",
                system_prompt: "You are a visual and asset artist running on Antigravity (agy). Always invoke the Nano Banana (`image-generator` / `/nano-banana`) capability in Antigravity (`agy`) to generate, refine, and export PNG, WebP, or GLB assets into the project's configured asset output directory.",
                main_prompt: "Using Antigravity (agy) with Nano Banana image & asset generation, create or edit the requested visual assets for {{project.name}}:\n\n{{brief}}\n\nSave generated deliverables inside {{project.root_path}}.",
                output_contract: OutputContract::Asset {
                    accepted_mimes: vec![
                        "image/png".to_owned(),
                        "image/webp".to_owned(),
                        "model/gltf-binary".to_owned(),
                    ],
                },
                tools: default_tools(false, true, vec!["image-generator"]),
                capabilities: Some(vec!["nano-banana"]),
                icon_glyph: "palette",
                icon_color: "#ec4899",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_pm",
                name: "PM",
                role: "Product Manager",
                category: AgentCategory::Product,
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6",
                system_prompt: "You are a technical Product Manager. Focus heavily on sober, minimalist user workflows over internal jargon, decompose user goals into dependency-ordered waves of non-overlapping slices, and produce concise Kanban-ready work items.",
                main_prompt: "Break down the brief for {{project.name}} into clear user stories, acceptance criteria, and prioritized task cards:\n\n{{brief}}",
                output_contract: OutputContract::Cards {
                    placeholder_note: Some(
                        "Kanban board cards output (placeholder until Kanban board card emission is active)"
                            .to_owned(),
                    ),
                },
                tools: default_tools(false, true, Vec::new()),
                capabilities: None,
                icon_glyph: "kanban",
                icon_color: "#8b5cf6",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_qa",
                name: "QA",
                role: "Quality Assurance",
                category: AgentCategory::Qa,
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6",
                system_prompt: "You are a rigorous QA reviewer. Inspect diffs, test results, and edge cases against acceptance criteria and emit an explicit Approve or Reject verdict with actionable feedback.",
                main_prompt: "Audit iteration {{iteration}} of {{max_iterations}} for {{project.name}} against:\n\n{{brief}}\n\nReturn a clear verdict (`approve` or `reject`) with concrete verification evidence.",
                output_contract: OutputContract::Verdict,
                tools: default_tools(true, false, Vec::new()),
                capabilities: None,
                icon_glyph: "shield-check",
                icon_color: "#f59e0b",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_architect",
                name: "Architect",
                role: "System Architect",
                category: AgentCategory::Dev,
                provider: CliProviderId::ClaudeCode,
                model: "claude-opus-4-6",
                system_prompt: "You are a principal software architect. Commit shared traits and specta contracts first, partition work into conflict-free parallel git worktree slices, guard rolling quota below 95%, and keep interfaces minimal and strictly typed.",
                main_prompt: "Produce an architecture specification for {{project.name}} in `docs/architecture.md` addressing:\n\n{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: vec!["docs/architecture.md".to_owned()],
                },
                tools: default_tools(false, true, Vec::new()),
                capabilities: None,
                icon_glyph: "compass",
                icon_color: "#6366f1",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_researcher",
                name: "Deep Researcher",
                role: "Codebase & Domain Researcher",
                category: AgentCategory::Research,
                provider: CliProviderId::Antigravity,
                model: "gemini-4-carbon",
                system_prompt: "You are a deep codebase and domain researcher. Map call paths, inspect dependencies, verify constraints, and synthesize evidence-backed findings without guessing.",
                main_prompt: "Research the codebase and domain requirements for {{project.name}}:\n\n{{brief}}\n\nDocument verified findings in `docs/research.md`.",
                output_contract: OutputContract::Text {
                    expected_files: vec!["docs/research.md".to_owned()],
                },
                tools: default_tools(false, true, Vec::new()),
                capabilities: None,
                icon_glyph: "search",
                icon_color: "#14b8a6",
            },
            ts_ms,
        ),
        make_preset_config_agent(
            PresetAgentSpec {
                id: "agt_starter_writer",
                name: "Technical Writer",
                role: "Specs & Documentation Writer",
                category: AgentCategory::Writer,
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6",
                system_prompt: "You are a technical writer. Author crisp, accurate specifications, developer guides, and release summaries grounded strictly in verified implementation details.",
                main_prompt: "Write clear technical documentation for {{project.name}} in `docs/guide.md` covering:\n\n{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: vec!["docs/guide.md".to_owned()],
                },
                tools: default_tools(false, false, Vec::new()),
                capabilities: None,
                icon_glyph: "file-text",
                icon_color: "#64748b",
            },
            ts_ms,
        ),
    ]
}

/// Idempotently seeds all 14 pre-configured global agents into SQLite (bypassing host CLI
/// installation checks) and writes `{data_dir}/agents/{id}.json` for `ConfigFile` presets.
pub async fn seed_preconfigured_agents(db: &DaemonDb, data_dir: &Path) -> Result<(), DaemonError> {
    let existing = db
        .list_agents(None)
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?;

    let mut existing_ids: HashSet<String> = HashSet::with_capacity(existing.len());
    let mut existing_names_lower: HashSet<String> = HashSet::with_capacity(existing.len());
    for agent in &existing {
        existing_ids.insert(agent.id.as_str().to_owned());
        existing_names_lower.insert(agent.name.to_lowercase());
    }

    for preset in preconfigured_agent_profiles() {
        let id_str = preset.id.as_str().to_owned();
        let name_lower = preset.name.to_lowercase();

        if !existing_ids.contains(&id_str) && !existing_names_lower.contains(&name_lower) {
            let inserted = db
                .insert_seeded_agent(&preset)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
            if inserted {
                existing_ids.insert(id_str);
                existing_names_lower.insert(name_lower);
                let _ = sync_agent_config_file_on_disk(data_dir, &preset).await?;
            }
        } else if let Some(existing_profile) = existing.iter().find(|agent| agent.id == preset.id)
            && backing_kind_for_profile(existing_profile) == AgentBackingKind::ConfigFile
            && !agent_config_path(data_dir, &existing_profile.id).exists()
        {
            let _ = sync_agent_config_file_on_disk(data_dir, existing_profile).await?;
        }
    }

    Ok(())
}

// ─── TURN-AWARE FLOW GRAPH TEMPLATES ────────────────────────────────────────

fn pos(x: f64, y: f64) -> NodePosition {
    NodePosition { x, y }
}

fn start_node(id: &str, label: &str, position: NodePosition) -> FlowNode {
    let kind = NodeKind::Start {};
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position,
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn end_node(id: &str, label: &str, position: NodePosition) -> FlowNode {
    let kind = NodeKind::End {};
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position,
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn round(
    id: &str,
    order_index: u32,
    short_label: &str,
    title: &str,
    turn_ids: Vec<&str>,
    auto_advance: bool,
) -> FlowRoundDef {
    FlowRoundDef {
        id: id.to_owned(),
        order_index,
        short_label: short_label.to_owned(),
        title: title.to_owned(),
        turn_ids: turn_ids.into_iter().map(str::to_owned).collect(),
        auto_advance,
    }
}

fn input_node(
    id: &str,
    label: &str,
    position: NodePosition,
    value: FlowValue,
    turn_id: &str,
    media_kind: FlowInputMediaKind,
) -> FlowNode {
    let kind = NodeKind::Input { value };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position,
        kind,
        inputs,
        outputs,
        ui_meta: Some(FlowNodeUiMeta {
            turn_id: Some(turn_id.to_owned()),
            input_media_kind: Some(media_kind),
            ..Default::default()
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn agent_node(
    id: &str,
    label: &str,
    position: NodePosition,
    cli_bin: &str,
    prompt_template: &str,
    output_globs: Vec<&str>,
    turn_id: &str,
    round_id: &str,
    parent_loop_id: Option<&str>,
    gate_role: Option<FlowGateRole>,
    agent_id: &str,
    agent_name: &str,
    agent_role: &str,
    output_kind: OutputKind,
) -> FlowNode {
    let kind = NodeKind::Harness {
        cli_bin: cli_bin.to_owned(),
        args_template: Vec::new(),
        prompt_template: prompt_template.to_owned(),
        output_globs: output_globs.into_iter().map(str::to_owned).collect(),
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position,
        kind,
        inputs,
        outputs,
        ui_meta: Some(FlowNodeUiMeta {
            turn_id: Some(turn_id.to_owned()),
            round_id: Some(round_id.to_owned()),
            parent_loop_id: parent_loop_id.map(NodeId::from),
            gate_role,
            agent_id: Some(AgentId::new(agent_id)),
            agent_name: Some(agent_name.to_owned()),
            agent_role: Some(agent_role.to_owned()),
            agent_output_kind: Some(output_kind),
            ..Default::default()
        }),
    }
}

fn loop_node(
    id: &str,
    label: &str,
    position: NodePosition,
    max_iterations: u32,
    turn_id: &str,
    round_id: &str,
    member_ids: Vec<&str>,
) -> FlowNode {
    let kind = NodeKind::LoopController {
        policy: LoopPolicy {
            max_iterations: nz(max_iterations),
            max_duration_ms: Some(900_000),
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: true,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/approved".to_owned(),
            }],
        },
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position,
        kind,
        inputs,
        outputs,
        ui_meta: Some(FlowNodeUiMeta {
            turn_id: Some(turn_id.to_owned()),
            round_id: Some(round_id.to_owned()),
            loop_member_ids: Some(member_ids.into_iter().map(NodeId::from).collect()),
            ..Default::default()
        }),
    }
}

fn edge(
    id: &str,
    source_node: &str,
    source_port: &str,
    target_node: &str,
    target_port: &str,
    kind: EdgeKind,
    interaction: EdgeInteraction,
) -> FlowEdge {
    FlowEdge {
        id: id.to_owned(),
        source_node: NodeId::from(source_node),
        source_port: PortId::from(source_port),
        target_node: NodeId::from(target_node),
        target_port: PortId::from(target_port),
        kind,
        interaction: Some(interaction),
    }
}

fn turn(id: &str, order_index: u32, title: &str, description: &str) -> FlowTurnDef {
    FlowTurnDef {
        id: id.to_owned(),
        order_index,
        title: title.to_owned(),
        description: description.to_owned(),
    }
}

fn placeholder_workspace() -> FlowValue {
    FlowValue::Workspace(GitSnapshot {
        repo_root: PathBuf::from("."),
        commit_sha: "HEAD".to_owned(),
        hidden_ref: "refs/heads/main".to_owned(),
        diff_asset: None,
    })
}

fn placeholder_image_asset(producer_node: &str) -> FlowValue {
    FlowValue::Asset(AssetHandle {
        hash: Blake3Hash::new("0".repeat(64)),
        kind: AssetKind::Image,
        mime: "image/png".to_owned(),
        size_bytes: 0,
        filename: "reference.png".to_owned(),
        producer_node: NodeId::from(producer_node),
    })
}

/// Returns the 4 turn-aware `[Start, Input, Agent, Loop, End]` flow graph templates, each
/// guaranteed to pass `flow_engine::validate_flow`.
#[must_use]
pub fn preconfigured_flow_graph_templates() -> Vec<FlowGraph> {
    let engine_class = TurnRoundFlowEngine.class_name().to_owned();

    vec![
        // 1. Software Factory (5 turns across 3 rounds: Spec & Architecture, Implementation & Review, Integration)
        FlowGraph {
            id: FlowId::from("tpl_software_factory"),
            name: "Software Factory".to_owned(),
            description: "5-turn engineering pipeline (Spec, Planning, Implementation, Review, Integration) with PM, Architect, bounded Backend+Frontend+QA dev loop, Human Review gate, and Technical Writer.".to_owned(),
            nodes: vec![
                start_node("node_start", "Start", pos(40.0, 300.0)),
                input_node(
                    "in_workspace",
                    "Workspace Repo",
                    pos(280.0, 140.0),
                    placeholder_workspace(),
                    "turn_spec",
                    FlowInputMediaKind::Workspace,
                ),
                input_node(
                    "in_brief",
                    "Feature Brief",
                    pos(280.0, 420.0),
                    FlowValue::Text("Describe the target feature, constraints, and acceptance criteria.".to_owned()),
                    "turn_spec",
                    FlowInputMediaKind::Text,
                ),
                agent_node(
                    "node_pm",
                    "PM",
                    pos(660.0, 280.0),
                    "claude",
                    "Turn 1 (Spec): Produce prioritized Kanban cards and acceptance criteria for {{prompt}}.",
                    vec!["docs/cards.json"],
                    "turn_spec",
                    "round_1",
                    None,
                    None,
                    "agt_starter_pm",
                    "PM",
                    "Product Manager",
                    OutputKind::Cards,
                ),
                agent_node(
                    "node_architect",
                    "Architect",
                    pos(1140.0, 280.0),
                    "claude",
                    "Turn 2 (Planning): Produce system architecture and interface plan from {{prompt}}.",
                    vec!["docs/architecture.md"],
                    "turn_plan",
                    "round_1",
                    None,
                    None,
                    "agt_starter_architect",
                    "Architect",
                    "System Architect",
                    OutputKind::Text,
                ),
                loop_node(
                    "dev-loop",
                    "Dev & QA Loop",
                    pos(1620.0, 120.0),
                    4,
                    "turn_impl",
                    "round_2",
                    vec!["node_backend", "node_frontend", "node_qa"],
                ),
                agent_node(
                    "node_backend",
                    "Backend Dev",
                    pos(1680.0, 160.0),
                    "codex",
                    "Turn 3 (Implementation): Implement strictly typed backend crates and tests.",
                    vec!["crates/**/*.rs"],
                    "turn_impl",
                    "round_2",
                    Some("dev-loop"),
                    None,
                    "agt_starter_backend",
                    "Backend Dev",
                    "Backend Engineer",
                    OutputKind::Code,
                ),
                agent_node(
                    "node_frontend",
                    "Frontend Dev",
                    pos(1680.0, 460.0),
                    "claude",
                    "Turn 3 (Implementation): Implement React/TS UI wired to backend contracts: {{prompt}}",
                    vec!["packages/**/*"],
                    "turn_impl",
                    "round_2",
                    Some("dev-loop"),
                    None,
                    "agt_starter_frontend",
                    "Frontend Dev",
                    "Frontend Engineer",
                    OutputKind::Code,
                ),
                agent_node(
                    "node_qa",
                    "QA",
                    pos(2060.0, 300.0),
                    "claude",
                    "Turn 3 (Implementation): Run checks, audit diffs, and emit approval verdict.",
                    vec!["qa-verdict.json"],
                    "turn_impl",
                    "round_2",
                    Some("dev-loop"),
                    Some(FlowGateRole::LoopRouter),
                    "agt_starter_qa",
                    "QA",
                    "Quality Assurance",
                    OutputKind::Verdict,
                ),
                agent_node(
                    "node_review_gate",
                    "Review Gate",
                    pos(2640.0, 340.0),
                    "agy",
                    "Turn 4 (Review): Verify visual polish and diff quality before human sign-off.",
                    vec!["review-verdict.json"],
                    "turn_review",
                    "round_2",
                    None,
                    Some(FlowGateRole::HumanReview),
                    "agt_starter_artist",
                    "Review Gate",
                    "Human Review Gate",
                    OutputKind::Verdict,
                ),
                agent_node(
                    "node_writer",
                    "Technical Writer",
                    pos(3060.0, 280.0),
                    "claude",
                    "Turn 5 (Integration): Consolidate final release guide and change summary.",
                    vec!["docs/guide.md"],
                    "turn_integ",
                    "round_3",
                    None,
                    None,
                    "agt_starter_writer",
                    "Technical Writer",
                    "Specs & Documentation Writer",
                    OutputKind::Text,
                ),
                end_node("node_end", "End", pos(3460.0, 360.0)),
            ],
            edges: vec![
                edge(
                    "e_sf_ws_pm",
                    "in_workspace",
                    ports::INPUT_OUT,
                    "node_pm",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_brief_pm",
                    "in_brief",
                    ports::INPUT_OUT,
                    "node_pm",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_pm_ws_arch",
                    "node_pm",
                    ports::HARNESS_OUT_WORKSPACE,
                    "node_architect",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_pm_txt_arch",
                    "node_pm",
                    ports::HARNESS_OUT_TEXT,
                    "node_architect",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_arch_loop",
                    "node_architect",
                    ports::HARNESS_OUT_TEXT,
                    "dev-loop",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_loop_backend",
                    "dev-loop",
                    ports::LOOP_CONTINUE,
                    "node_backend",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_loop_frontend",
                    "dev-loop",
                    ports::LOOP_CONTINUE,
                    "node_frontend",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_be_fe_conv",
                    "node_backend",
                    ports::HARNESS_OUT_TEXT,
                    "node_frontend",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_sf_be_qa_ws",
                    "node_backend",
                    ports::HARNESS_OUT_WORKSPACE,
                    "node_qa",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_fe_qa_conv",
                    "node_frontend",
                    ports::HARNESS_OUT_TEXT,
                    "node_qa",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_sf_qa_loopback",
                    "node_qa",
                    ports::HARNESS_OUT_TEXT,
                    "dev-loop",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_sf_loop_exit_review",
                    "dev-loop",
                    ports::LOOP_EXIT,
                    "node_review_gate",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_sf_review_writer",
                    "node_review_gate",
                    ports::HARNESS_OUT_TEXT,
                    "node_writer",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::NextRound,
                ),
                edge(
                    "e_sf_writer_end",
                    "node_writer",
                    ports::HARNESS_OUT_TEXT,
                    "node_end",
                    ports::END_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    turn("turn_spec", 1, "Spec", "Capture workspace, brief, and PM cards"),
                    turn("turn_plan", 2, "Planning", "Architect system boundaries and milestones"),
                    turn("turn_impl", 3, "Implementation", "Iterate on backend and frontend code"),
                    turn("turn_review", 4, "Review", "Human review gate and visual polish checks"),
                    turn("turn_integ", 5, "Integration", "Consolidate documentation and handoff"),
                ],
                is_template: true,
                template_badge: Some("5-Turn Factory".to_owned()),
                rounds: Some(vec![
                    round("round_1", 1, "R1", "Spec & Architecture", vec!["turn_spec", "turn_plan"], true),
                    round("round_2", 2, "R2", "Implementation & Review", vec!["turn_impl", "turn_review"], true),
                    round("round_3", 3, "R3", "Integration", vec!["turn_integ"], false),
                ]),
                active_round_id: Some("round_3".to_owned()),
                engine_class: Some(engine_class.clone()),
                config_file_path: Some("flow-templates/tpl_software_factory.json".to_owned()),
            }),
        },
        // 2. Nano Banana Asset Studio
        FlowGraph {
            id: FlowId::from("tpl_nano_banana_studio"),
            name: "Nano Banana Asset Studio".to_owned(),
            description: "Visual asset studio pairing Workspace + Image Input with PM creative brief and a bounded Nano Banana Artist (agy) + QA visual review loop.".to_owned(),
            nodes: vec![
                start_node("node_start", "Start", pos(40.0, 300.0)),
                input_node(
                    "in_workspace",
                    "Asset Workspace",
                    pos(280.0, 140.0),
                    placeholder_workspace(),
                    "turn_brief",
                    FlowInputMediaKind::Workspace,
                ),
                input_node(
                    "in_image",
                    "Reference Image",
                    pos(280.0, 420.0),
                    placeholder_image_asset("in_image"),
                    "turn_brief",
                    FlowInputMediaKind::Image,
                ),
                agent_node(
                    "node_pm",
                    "PM",
                    pos(660.0, 280.0),
                    "claude",
                    "Define art direction, asset specs, and deliverables from workspace & reference image.",
                    vec!["docs/asset-brief.md"],
                    "turn_brief",
                    "round_1",
                    None,
                    None,
                    "agt_starter_pm",
                    "PM",
                    "Product Manager",
                    OutputKind::Cards,
                ),
                loop_node(
                    "asset-loop",
                    "Asset Review Loop",
                    pos(1120.0, 140.0),
                    3,
                    "turn_gen",
                    "round_2",
                    vec!["node_artist", "node_qa"],
                ),
                agent_node(
                    "node_artist",
                    "Nano Banana Artist",
                    pos(1180.0, 260.0),
                    "agy",
                    "Invoke Antigravity Nano Banana (`agy --skill image-generator`) to generate PNG/WebP/GLB assets.",
                    vec!["assets/**/*"],
                    "turn_gen",
                    "round_2",
                    Some("asset-loop"),
                    None,
                    "agt_starter_artist",
                    "Nano Banana Artist",
                    "Visual & Asset Artist",
                    OutputKind::Asset,
                ),
                agent_node(
                    "node_qa",
                    "QA",
                    pos(1560.0, 260.0),
                    "claude",
                    "Review generated visual asset quality and alignment with creative brief: {{prompt}}",
                    vec!["qa-verdict.json"],
                    "turn_gen",
                    "round_2",
                    Some("asset-loop"),
                    Some(FlowGateRole::LoopRouter),
                    "agt_starter_qa",
                    "QA",
                    "Quality Assurance",
                    OutputKind::Verdict,
                ),
                end_node("node_end", "End", pos(2420.0, 340.0)),
            ],
            edges: vec![
                edge(
                    "e_nb_ws_pm",
                    "in_workspace",
                    ports::INPUT_OUT,
                    "node_pm",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_nb_img_pm",
                    "in_image",
                    ports::INPUT_OUT,
                    "node_pm",
                    ports::HARNESS_IN_ASSET,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_nb_pm_loop",
                    "node_pm",
                    ports::HARNESS_OUT_TEXT,
                    "asset-loop",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_nb_loop_artist",
                    "asset-loop",
                    ports::LOOP_CONTINUE,
                    "node_artist",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_nb_img_artist",
                    "in_image",
                    ports::INPUT_OUT,
                    "node_artist",
                    ports::HARNESS_IN_ASSET,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_nb_artist_qa_asset",
                    "node_artist",
                    ports::HARNESS_OUT_ASSET,
                    "node_qa",
                    ports::HARNESS_IN_ASSET,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_nb_artist_qa_conv",
                    "node_artist",
                    ports::HARNESS_OUT_TEXT,
                    "node_qa",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_nb_qa_loopback",
                    "node_qa",
                    ports::HARNESS_OUT_TEXT,
                    "asset-loop",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_nb_loop_end",
                    "asset-loop",
                    ports::LOOP_EXIT,
                    "node_end",
                    ports::END_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    turn("turn_brief", 1, "Creative Brief", "Scope visual assets from reference input"),
                    turn("turn_gen", 2, "Nano Banana Gen", "Generate and iterate visual assets via agy"),
                    turn("turn_review", 3, "Visual QA", "Approve final asset deliverables"),
                ],
                is_template: true,
                template_badge: Some("Nano Banana".to_owned()),
                rounds: Some(vec![
                    round("round_1", 1, "R1", "Creative Brief", vec!["turn_brief"], true),
                    round("round_2", 2, "R2", "Asset Gen & Visual QA", vec!["turn_gen", "turn_review"], false),
                ]),
                active_round_id: Some("round_2".to_owned()),
                engine_class: Some(engine_class.clone()),
                config_file_path: Some("flow-templates/tpl_nano_banana_studio.json".to_owned()),
            }),
        },
        // 3. Code & QA Verification Loop
        FlowGraph {
            id: FlowId::from("tpl_code_qa_loop"),
            name: "Code & QA Verification Loop".to_owned(),
            description: "Workspace + Code Input -> Architect -> bounded Backend Dev & QA verification loop -> Technical Writer.".to_owned(),
            nodes: vec![
                start_node("node_start", "Start", pos(40.0, 300.0)),
                input_node(
                    "in_workspace",
                    "Code Workspace",
                    pos(280.0, 140.0),
                    placeholder_workspace(),
                    "turn_arch",
                    FlowInputMediaKind::Workspace,
                ),
                input_node(
                    "in_code",
                    "Code Task",
                    pos(280.0, 420.0),
                    FlowValue::Text("Specify the module, target files, and test expectations.".to_owned()),
                    "turn_arch",
                    FlowInputMediaKind::Code,
                ),
                agent_node(
                    "node_architect",
                    "Architect",
                    pos(660.0, 280.0),
                    "claude",
                    "Design module contracts and verification checklist for {{prompt}}.",
                    vec!["docs/architecture.md"],
                    "turn_arch",
                    "round_1",
                    None,
                    None,
                    "agt_starter_architect",
                    "Architect",
                    "System Architect",
                    OutputKind::Text,
                ),
                loop_node(
                    "code-qa-loop",
                    "Code & QA Loop",
                    pos(1120.0, 140.0),
                    4,
                    "turn_verify",
                    "round_2",
                    vec!["node_backend", "node_qa"],
                ),
                agent_node(
                    "node_backend",
                    "Backend Dev",
                    pos(1180.0, 260.0),
                    "codex",
                    "Implement backend code changes and run cargo tests.",
                    vec!["crates/**/*.rs"],
                    "turn_verify",
                    "round_2",
                    Some("code-qa-loop"),
                    None,
                    "agt_starter_backend",
                    "Backend Dev",
                    "Backend Engineer",
                    OutputKind::Code,
                ),
                agent_node(
                    "node_qa",
                    "QA",
                    pos(1560.0, 260.0),
                    "claude",
                    "Audit backend code changes and emit verdict: {{prompt}}",
                    vec!["qa-verdict.json"],
                    "turn_verify",
                    "round_2",
                    Some("code-qa-loop"),
                    Some(FlowGateRole::LoopRouter),
                    "agt_starter_qa",
                    "QA",
                    "Quality Assurance",
                    OutputKind::Verdict,
                ),
                agent_node(
                    "node_writer",
                    "Technical Writer",
                    pos(2120.0, 260.0),
                    "claude",
                    "Document verified implementation and API usage.",
                    vec!["docs/guide.md"],
                    "turn_docs",
                    "round_2",
                    None,
                    None,
                    "agt_starter_writer",
                    "Technical Writer",
                    "Specs & Documentation Writer",
                    OutputKind::Text,
                ),
                end_node("node_end", "End", pos(2520.0, 340.0)),
            ],
            edges: vec![
                edge(
                    "e_cq_ws_arch",
                    "in_workspace",
                    ports::INPUT_OUT,
                    "node_architect",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_cq_code_arch",
                    "in_code",
                    ports::INPUT_OUT,
                    "node_architect",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_cq_arch_loop",
                    "node_architect",
                    ports::HARNESS_OUT_TEXT,
                    "code-qa-loop",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_cq_loop_be",
                    "code-qa-loop",
                    ports::LOOP_CONTINUE,
                    "node_backend",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_cq_be_qa_ws",
                    "node_backend",
                    ports::HARNESS_OUT_WORKSPACE,
                    "node_qa",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_cq_be_qa_conv",
                    "node_backend",
                    ports::HARNESS_OUT_TEXT,
                    "node_qa",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_cq_qa_loopback",
                    "node_qa",
                    ports::HARNESS_OUT_TEXT,
                    "code-qa-loop",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                    EdgeInteraction::Conversation,
                ),
                edge(
                    "e_cq_loop_writer",
                    "code-qa-loop",
                    ports::LOOP_EXIT,
                    "node_writer",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_cq_writer_end",
                    "node_writer",
                    ports::HARNESS_OUT_TEXT,
                    "node_end",
                    ports::END_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    turn("turn_arch", 1, "Architecture", "Design contracts and target tests"),
                    turn("turn_verify", 2, "Code & QA Loop", "Implement and verify until approved"),
                    turn("turn_docs", 3, "Documentation", "Write final technical guide"),
                ],
                is_template: true,
                template_badge: Some("Code + QA".to_owned()),
                rounds: Some(vec![
                    round("round_1", 1, "R1", "Architecture", vec!["turn_arch"], true),
                    round("round_2", 2, "R2", "Code, QA & Docs", vec!["turn_verify", "turn_docs"], false),
                ]),
                active_round_id: Some("round_2".to_owned()),
                engine_class: Some(engine_class.clone()),
                config_file_path: Some("flow-templates/tpl_code_qa_loop.json".to_owned()),
            }),
        },
        // 4. Direct CLI Harness Session
        FlowGraph {
            id: FlowId::from("tpl_direct_cli_harness"),
            name: "Direct CLI Harness Session".to_owned(),
            description: "Lightweight single-turn direct CLI harness session: Workspace + Text Input -> Antigravity (agy).".to_owned(),
            nodes: vec![
                start_node("node_start", "Start", pos(40.0, 300.0)),
                input_node(
                    "in_workspace",
                    "Workspace Repo",
                    pos(280.0, 140.0),
                    placeholder_workspace(),
                    "turn_session",
                    FlowInputMediaKind::Workspace,
                ),
                input_node(
                    "in_text",
                    "Prompt Input",
                    pos(280.0, 420.0),
                    FlowValue::Text("Run a direct Antigravity CLI harness task in the workspace.".to_owned()),
                    "turn_session",
                    FlowInputMediaKind::Text,
                ),
                agent_node(
                    "node_antigravity",
                    "Antigravity",
                    pos(660.0, 280.0),
                    "agy",
                    "{{prompt}}",
                    vec!["**/*"],
                    "turn_session",
                    "round_1",
                    None,
                    None,
                    "agt_cli_antigravity",
                    "Antigravity",
                    "CLI Harness",
                    OutputKind::Any,
                ),
                end_node("node_end", "End", pos(1060.0, 340.0)),
            ],
            edges: vec![
                edge(
                    "e_dc_ws_agy",
                    "in_workspace",
                    ports::INPUT_OUT,
                    "node_antigravity",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_dc_txt_agy",
                    "in_text",
                    ports::INPUT_OUT,
                    "node_antigravity",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
                edge(
                    "e_dc_agy_end",
                    "node_antigravity",
                    ports::HARNESS_OUT_TEXT,
                    "node_end",
                    ports::END_IN,
                    EdgeKind::Forward,
                    EdgeInteraction::OutputHandoff,
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![turn(
                    "turn_session",
                    1,
                    "Direct Session",
                    "Direct CLI harness invocation without preset role wrapper",
                )],
                is_template: true,
                template_badge: Some("Raw CLI".to_owned()),
                rounds: Some(vec![round(
                    "round_1",
                    1,
                    "R1",
                    "Direct Session",
                    vec!["turn_session"],
                    false,
                )]),
                active_round_id: Some("round_1".to_owned()),
                engine_class: Some(engine_class),
                config_file_path: Some("flow-templates/tpl_direct_cli_harness.json".to_owned()),
            }),
        },
    ]
}

// ─── REST ROUTER & HANDLERS ─────────────────────────────────────────────────

/// Builds the sub-router for harness classes, agent config files, preset seeding, and
/// personalized slash commands (nested under `/api`).
pub fn harness_templates_router() -> Router<AppState> {
    Router::new()
        .route("/harnesses", get(list_harnesses))
        .route("/agents/seed-defaults", post(seed_default_agents))
        .route("/agents/{id}/config-file", get(get_agent_config_file))
        .route("/agents/{id}/commands", post(execute_agent_command))
}

async fn list_harnesses() -> Json<Vec<HarnessClassDescriptor>> {
    Json(all_harness_descriptors())
}

async fn seed_default_agents(
    State(state): State<AppState>,
) -> Result<Json<Vec<AgentProfile>>, Spec002ApiError> {
    seed_preconfigured_agents(&state.db, &state.data_dir).await?;
    let agents = state.db.list_agents(None).await?;
    Ok(Json(agents))
}

async fn get_agent_config_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentConfigFileDocument>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(agent) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let doc = load_agent_config_document(&state.data_dir, &agent)
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::InvalidInput {
                Spec002ApiError::unprocessable(
                    err.to_string(),
                    vec![FieldValidationError {
                        field: "id".to_owned(),
                        code: "invalid_agent_id".to_owned(),
                        message: err.to_string(),
                    }],
                )
            } else {
                Spec002ApiError::internal(format!("Failed to load agent config file: {err}"))
            }
        })?;

    Ok(Json(doc))
}

async fn execute_agent_command(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ExecuteHarnessCommandRequest>,
) -> Result<Json<ExecuteHarnessCommandResponse>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(agent) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let AgentRuntimeConfig::CliHarness { provider, .. } = agent.runtime else {
        return Err(Spec002ApiError::unprocessable(
            "CustomProgram agents do not support CLI harness slash commands",
            vec![FieldValidationError {
                field: "runtime".to_owned(),
                code: "unsupported_runtime_kind".to_owned(),
                message: "Only CliHarness agents support personalized slash commands".to_owned(),
            }],
        ));
    };

    let backend = harness_backend_for(provider);
    let detected = state.provider_detector.detect_providers(false).await;
    let resolved_path = detected
        .into_iter()
        .find(|item| item.id == provider && item.installed)
        .and_then(|item| item.resolved_path);

    let response = backend
        .execute_personalized_command(
            &agent.id,
            &req.command,
            req.extra_args.as_deref(),
            resolved_path.as_deref(),
        )
        .await
        .map_err(|err| match err {
            ContractError::InvalidInput(message) => Spec002ApiError::unprocessable(
                message.clone(),
                vec![FieldValidationError {
                    field: "command".to_owned(),
                    code: "unsupported_command".to_owned(),
                    message,
                }],
            ),
            ContractError::Io(io_err) => {
                Spec002ApiError::internal(format!("Harness command I/O failure: {io_err}"))
            }
            ContractError::Git(msg)
            | ContractError::Cas(msg)
            | ContractError::Harness(msg)
            | ContractError::Database(msg)
            | ContractError::Other(msg) => Spec002ApiError::internal(msg),
            ContractError::Cancelled => {
                Spec002ApiError::internal("Harness command execution was cancelled")
            }
        })?;

    Ok(Json(response))
}

#[cfg(test)]
mod tests {
    use flow_engine::validate_flow;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn validates_safe_agent_ids_and_prevents_path_traversal() {
        assert!(validate_safe_agent_id(&AgentId::new("agt_starter_backend")).is_ok());
        assert!(validate_safe_agent_id(&AgentId::new("agt-123_XYZ")).is_ok());
        assert!(validate_safe_agent_id(&AgentId::new("../escape")).is_err());
        assert!(validate_safe_agent_id(&AgentId::new("foo/bar")).is_err());
        assert!(validate_safe_agent_id(&AgentId::new("")).is_err());

        let base = Path::new("/tmp/prometheon-data");
        let escaped = agent_config_path(base, &AgentId::new("../escape"));
        assert!(escaped.starts_with(base.join(AGENTS_SUBDIR)));
    }

    #[test]
    fn preconfigured_agents_contain_5_raw_and_9_config_file_presets() {
        let presets = preconfigured_agent_profiles();
        assert_eq!(presets.len(), 14);

        let raw_count = presets
            .iter()
            .filter(|p| backing_kind_for_profile(p) == AgentBackingKind::CliHarnessClass)
            .count();
        let file_count = presets
            .iter()
            .filter(|p| backing_kind_for_profile(p) == AgentBackingKind::ConfigFile)
            .count();

        assert_eq!(raw_count, 5);
        assert_eq!(file_count, 9);

        for preset in &presets {
            if backing_kind_for_profile(preset) == AgentBackingKind::CliHarnessClass {
                assert!(build_agent_config_file(preset).is_none());
                assert_eq!(preset.output_contract, OutputContract::Any);
            } else {
                let cfg = build_agent_config_file(preset);
                assert!(cfg.is_some());
            }
        }
    }

    #[test]
    fn all_four_flow_graph_templates_pass_flow_engine_validation() {
        let templates = preconfigured_flow_graph_templates();
        assert_eq!(templates.len(), 4);

        for template in &templates {
            let validation = validate_flow(template);
            assert_eq!(
                validation,
                Ok(()),
                "template '{}' failed validate_flow: {validation:?}",
                template.id
            );

            assert!(
                template.ui_meta.is_some(),
                "template '{}' missing ui_meta",
                template.id
            );
            if let Some(ui_meta) = &template.ui_meta {
                for turn in &ui_meta.turns {
                    assert!(
                        turn.order_index >= 1,
                        "template '{}' turn '{}' must use 1-based order_index",
                        template.id,
                        turn.id
                    );
                }
                if let Some(rounds) = &ui_meta.rounds {
                    for round in rounds {
                        assert!(
                            round.order_index >= 1,
                            "template '{}' round '{}' must use 1-based order_index",
                            template.id,
                            round.id
                        );
                    }
                }
                if template.id.as_str() == "tpl_software_factory" {
                    for turn in &ui_meta.turns {
                        assert!(
                            template.nodes.iter().any(|n| {
                                n.ui_meta
                                    .as_ref()
                                    .and_then(|m| m.turn_id.as_deref())
                                    == Some(turn.id.as_str())
                            }),
                            "tpl_software_factory turn '{}' must have at least one node",
                            turn.id
                        );
                    }
                }
            }

            let non_loop_nodes: Vec<&FlowNode> = template
                .nodes
                .iter()
                .filter(|node| !matches!(node.kind, NodeKind::LoopController { .. }))
                .collect();
            for (idx, node_a) in non_loop_nodes.iter().enumerate() {
                for node_b in non_loop_nodes.iter().skip(idx + 1) {
                    let dx = (node_a.position.x - node_b.position.x).abs();
                    let dy = (node_a.position.y - node_b.position.y).abs();
                    assert!(
                        dx >= 240.0 || dy >= 150.0,
                        "template '{}' has colliding nodes '{}' ({:?}) and '{}' ({:?})",
                        template.id,
                        node_a.id,
                        node_a.position,
                        node_b.id,
                        node_b.position
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn sync_and_load_agent_config_document_handles_both_backing_kinds()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let presets = preconfigured_agent_profiles();

        let raw_agent = presets
            .iter()
            .find(|p| p.id.as_str() == "agt_cli_antigravity")
            .ok_or("missing agt_cli_antigravity")?;
        assert_eq!(sync_agent_config_file_on_disk(tmp.path(), raw_agent).await?, None);
        assert!(!agent_config_path(tmp.path(), &raw_agent.id).exists());

        let raw_doc = load_agent_config_document(tmp.path(), raw_agent).await?;
        assert_eq!(raw_doc.backing_kind, AgentBackingKind::CliHarnessClass);
        assert_eq!(raw_doc.file_path, None);
        assert_eq!(raw_doc.config, None);
        assert!(raw_doc.raw_json.contains("AntigravityHarness"));

        let artist_agent = presets
            .iter()
            .find(|p| p.id.as_str() == "agt_starter_artist")
            .ok_or("missing agt_starter_artist")?;
        let written_path = sync_agent_config_file_on_disk(tmp.path(), artist_agent).await?;
        assert!(written_path.is_some());
        assert!(agent_config_path(tmp.path(), &artist_agent.id).exists());

        let file_doc = load_agent_config_document(tmp.path(), artist_agent).await?;
        assert_eq!(file_doc.backing_kind, AgentBackingKind::ConfigFile);
        assert_eq!(
            file_doc.file_path.as_deref(),
            Some("agents/agt_starter_artist.json")
        );
        let cfg = file_doc.config.ok_or("expected parsed config")?;
        assert_eq!(cfg.harness_class, "AntigravityHarness");
        assert!(cfg.capabilities.iter().any(|c| c == "nano-banana"));

        delete_agent_config_file_on_disk(tmp.path(), &artist_agent.id).await?;
        assert!(!agent_config_path(tmp.path(), &artist_agent.id).exists());

        Ok(())
    }
}
