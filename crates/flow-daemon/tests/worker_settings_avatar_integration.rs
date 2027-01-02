#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{collections::BTreeSet, num::NonZeroU32, path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, ApiErrorEnvelope,
    AppSettings, CliProviderDetector, ContextMode, CreateAgentProfileRequest, HarnessDetection,
    HarnessId, InvocationBudgets, LoginState, OutputContract, Project, ToolPermissions,
    UpdateAgentProfileRequest, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::agent_config_path, start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SAMPLE_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
const SAMPLE_JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\x00\x10JFIF";
const SAMPLE_WEBP: &[u8] = b"RIFF\x10\x00\x00\x00WEBPVP8 ";

struct StaticDetector;

#[async_trait]
impl CliProviderDetector for StaticDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-test".to_owned()),
            resolved_path: Some("/usr/bin/claude".into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn boot_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let daemon = start_daemon_with_detector(
        DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        },
        Arc::new(StaticDetector),
    )
    .await?;
    Ok(daemon)
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    if let Some(ct) = content_type {
        builder = builder.header(header::CONTENT_TYPE, ct);
    }
    let req = builder.body(Body::from(body))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send_bytes(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> TestResult<(StatusCode, Option<String>, Vec<u8>)> {
    let (status, headers, bytes) = send_raw(daemon, method, uri, content_type, body).await?;
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    Ok((status, ct, bytes))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    payload: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let body = match payload {
        Some(v) => serde_json::to_vec(&v)?,
        None => Vec::new(),
    };
    let ct = (!body.is_empty()).then_some("application/json");
    let (status, _, bytes) = send_bytes(daemon, method.clone(), uri, ct, body).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "{method} {uri} -> {status}: failed to parse JSON ({err}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

fn sample_agent_req(
    project_id: Option<flow_contracts::ProjectId>,
    name: &str,
    ui_meta: Option<AgentUiMetadata>,
) -> CreateAgentProfileRequest {
    CreateAgentProfileRequest {
        project_id,
        name: name.to_owned(),
        role: "Engineer".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: None,
            system_prompt: "You help.".to_owned(),
            main_prompt: "Do work.".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: vec![],
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::new(60).unwrap_or(NonZeroU32::MIN),
            max_turns: None,
            max_consults: None,
        },
        ui_meta,
        loop_guard: None,
    }
}

async fn sqlite_table_names(daemon: &RunningDaemon) -> TestResult<BTreeSet<String>> {
    let rows = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(daemon.state().db.pool())
    .await?;
    let mut names = BTreeSet::new();
    for row in rows {
        names.insert(row.try_get::<String, _>("name")?);
    }
    Ok(names)
}

#[tokio::test]
async fn settings_persistence_unknown_key_preservation_and_validation() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;
    let settings_path = data_dir.join("settings.json");

    // GET before settings.json exists returns {} and never writes.
    let (st, initial): (_, Value) = send_json(&daemon, Method::GET, "/api/settings", None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(initial, json!({}));
    assert!(!settings_path.exists());

    // Pre-populate an unknown key on disk, then PUT known settings.
    std::fs::write(&settings_path, r#"{"future_flag": {"keep": 42}}"#)?;
    let (st, saved): (_, AppSettings) = send_json(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(json!({
            "default_orchestrator_harness": "ClaudeCode",
            "default_max_parallel_cards": 4,
            "workspace_root": "/tmp/workspaces"
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(saved.default_max_parallel_cards, NonZeroU32::new(4));

    let raw_on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&settings_path)?)?;
    assert_eq!(raw_on_disk["future_flag"], json!({"keep": 42}));
    assert_eq!(raw_on_disk["default_max_parallel_cards"], json!(4));

    let (st, reloaded): (_, AppSettings) =
        send_json(&daemon, Method::GET, "/api/settings", None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reloaded, saved);

    // Zero parallel cards and secret patterns are refused with 422.
    let (st, zero_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(json!({ "default_max_parallel_cards": 0 })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        zero_err
            .fields
            .iter()
            .any(|f| f.field == "default_max_parallel_cards")
    );

    let (st, secret_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(json!({ "legacy_code_check_command": "sk-ant-a1a1a1a1a1a1a1a1a1a1a1a1" })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        secret_err
            .fields
            .iter()
            .any(|f| f.code == "forbidden_secret")
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn avatar_lifecycle_global_and_project_scope_without_new_db_tables() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let project_dir = tmp.path().join("project_a");
    std::fs::create_dir_all(&project_dir)?;
    let daemon = boot_daemon(&data_dir).await?;
    let tables_before = sqlite_table_names(&daemon).await?;

    // Create global agent and exercise upload / GET / replace / errors / DELETE / agent delete.
    let (st, global_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(sample_agent_req(
            None,
            "Avatar Global",
            None,
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let avatar_uri = format!("/api/agents/{}/avatar", global_agent.id);

    // 404 before upload and for unknown agent.
    let (st, _, _) = send_bytes(&daemon, Method::GET, &avatar_uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send_bytes(
        &daemon,
        Method::POST,
        "/api/agents/agt_missing/avatar",
        None,
        SAMPLE_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 413 for oversized body (> 256 KiB) and 422 for non-image text (even with fake image header).
    let (st, _, _) = send_bytes(
        &daemon,
        Method::POST,
        &avatar_uri,
        Some("image/png"),
        vec![0u8; 256 * 1024 + 1],
    )
    .await?;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    let (st, _, body) = send_bytes(
        &daemon,
        Method::POST,
        &avatar_uri,
        Some("image/png"),
        b"not an image".to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let err: ApiErrorEnvelope = serde_json::from_slice(&body)?;
    assert!(
        err.fields
            .iter()
            .any(|f| f.field == "avatar" && f.code == "unsupported_image")
    );

    // Upload PNG -> stored beside definition, served with image/png.
    let (st, _, body) = send_bytes(
        &daemon,
        Method::POST,
        &avatar_uri,
        Some("application/octet-stream"),
        SAMPLE_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let updated: AgentProfile = serde_json::from_slice(&body)?;
    assert_eq!(
        updated
            .ui_meta
            .as_ref()
            .and_then(|m| m.avatar_file.as_deref()),
        Some(format!("{}.avatar.png", global_agent.id).as_str())
    );
    let png_path = data_dir
        .join("agents")
        .join(format!("{}.avatar.png", global_agent.id));
    assert!(png_path.exists());

    let (st, ct, got) = send_bytes(&daemon, Method::GET, &avatar_uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ct.as_deref(), Some("image/png"));
    assert_eq!(got, SAMPLE_PNG);

    // Replace with WebP -> old PNG removed, only WebP remains.
    let (st, _, _) = send_bytes(
        &daemon,
        Method::POST,
        &avatar_uri,
        None,
        SAMPLE_WEBP.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let webp_path = data_dir
        .join("agents")
        .join(format!("{}.avatar.webp", global_agent.id));
    assert!(!png_path.exists());
    assert!(webp_path.exists());
    let (st, ct, got) = send_bytes(&daemon, Method::GET, &avatar_uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ct.as_deref(), Some("image/webp"));
    assert_eq!(got, SAMPLE_WEBP);

    // DELETE removes file and clears avatar_file; second DELETE is also 204.
    let (st, _, _) = send_bytes(&daemon, Method::DELETE, &avatar_uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!webp_path.exists());
    let (st, _, _) = send_bytes(&daemon, Method::DELETE, &avatar_uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // Re-upload JPEG then delete the agent -> picture is removed too.
    let (st, _, _) = send_bytes(
        &daemon,
        Method::POST,
        &avatar_uri,
        None,
        SAMPLE_JPEG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let jpg_path = data_dir
        .join("agents")
        .join(format!("{}.avatar.jpg", global_agent.id));
    assert!(jpg_path.exists());
    let (st, _, _) = send_bytes(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", global_agent.id),
        None,
        vec![],
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!jpg_path.exists());

    // Project agent avatar lands in workspace `.prometheon/agents/`, never in data_dir.
    let (st, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Avatar Project", "description": "", "root_path": project_dir })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let (st, proj_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(sample_agent_req(
            Some(project.id),
            "Avatar Local",
            None,
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send_bytes(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/avatar", proj_agent.id),
        None,
        SAMPLE_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let ws_avatar = WorkspacePaths::of(&project_dir)
        .agent_avatar_file(&proj_agent.id, "png")
        .ok_or("missing workspace avatar path")?;
    assert!(ws_avatar.exists());
    assert!(
        !data_dir
            .join("agents")
            .join(format!("{}.avatar.png", proj_agent.id))
            .exists()
    );
    assert_eq!(sqlite_table_names(&daemon).await?, tables_before);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn v2_agent_config_sync_and_env_names_validation() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;

    // Reject invalid and case-duplicate env_names on create with 422.
    let bad_meta = AgentUiMetadata {
        env_names: Some(vec![
            "GOOD_VAR".to_owned(),
            "good_var".to_owned(),
            "BAD-VAR".to_owned(),
        ]),
        ..AgentUiMetadata::default()
    };
    let (st, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(sample_agent_req(
            None,
            "Bad Env Agent",
            Some(bad_meta),
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(err.fields.iter().any(|f| f.code == "duplicate_env_name"));
    assert!(err.fields.iter().any(|f| f.code == "invalid_env_name"));

    // Create global agent with v2 fields -> written to disk config file and round-tripped.
    let v2_meta = AgentUiMetadata {
        context_mode: Some(ContextMode::Resume),
        env_names: Some(vec!["RUST_LOG".to_owned(), "CI".to_owned()]),
        sort_index: Some(5),
        plugins: Some(std::collections::BTreeMap::from([(
            flow_contracts::PluginId::new("notes"),
            flow_contracts::PluginOverride {
                switches: Some(flow_contracts::PluginAgentSwitchValues(
                    std::collections::BTreeMap::from([("save_notes".to_owned(), true)]),
                )),
                ..flow_contracts::PluginOverride::default()
            },
        )])),
        ..AgentUiMetadata::default()
    };
    let (st, created): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(sample_agent_req(
            None,
            "V2 Config Agent",
            Some(v2_meta),
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let cfg_path = agent_config_path(&data_dir, &created.id);
    let disk_cfg: AgentConfigFile = serde_json::from_str(&std::fs::read_to_string(&cfg_path)?)?;
    assert_eq!(disk_cfg.context_mode, Some(ContextMode::Resume));
    assert_eq!(
        disk_cfg.env_names,
        Some(vec!["RUST_LOG".to_owned(), "CI".to_owned()])
    );
    assert_eq!(disk_cfg.sort_index, Some(5));
    assert_eq!(
        disk_cfg
            .plugins
            .as_ref()
            .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
            .and_then(|p| p.switches.as_ref())
            .and_then(|s| s.0.get("save_notes")),
        Some(&true)
    );

    // Reject invalid env_names on update with 422.
    let bad_update = UpdateAgentProfileRequest {
        name: created.name.clone(),
        role: created.role.clone(),
        avatar_cas_hash: None,
        runtime: created.runtime.clone(),
        output_contract: created.output_contract.clone(),
        budgets: created.budgets.clone(),
        ui_meta: Some(AgentUiMetadata {
            env_names: Some(vec!["A".repeat(129)]),
            ..AgentUiMetadata::default()
        }),
        loop_guard: None,
        origin: None,
    };
    let (st, upd_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", created.id),
        Some(serde_json::to_value(bad_update)?),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(upd_err.fields.iter().any(|f| f.code == "invalid_env_name"));

    daemon.shutdown().await;
    Ok(())
}

async fn create_global_agent(daemon: &RunningDaemon, name: &str) -> TestResult<AgentProfile> {
    let payload = serde_json::to_value(sample_agent_req(None, name, None))?;
    let (st, agent): (_, AgentProfile) =
        send_json(daemon, Method::POST, "/api/agents", Some(payload)).await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok(agent)
}

#[tokio::test]
async fn profile_put_preserves_avatar_file_and_avatar_get_sets_no_cache() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = boot_daemon(&tmp.path().join("data")).await?;
    let agent = create_global_agent(&daemon, "Keep Avatar").await?;
    let profile_uri = format!("/api/agents/{}", agent.id);
    let avatar_uri = format!("{profile_uri}/avatar");
    let put_avatar_meta = |avatar_file: Option<&str>| UpdateAgentProfileRequest {
        name: agent.name.clone(),
        role: agent.role.clone(),
        avatar_cas_hash: None,
        runtime: agent.runtime.clone(),
        output_contract: agent.output_contract.clone(),
        budgets: agent.budgets.clone(),
        ui_meta: Some(AgentUiMetadata {
            avatar_file: avatar_file.map(str::to_owned),
            ..AgentUiMetadata::default()
        }),
        loop_guard: None,
        origin: None,
    };

    // PUT cannot set avatar_file before upload.
    let (st, spoofed): (_, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &profile_uri,
        Some(serde_json::to_value(put_avatar_meta(Some("spoof.png")))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        spoofed
            .ui_meta
            .as_ref()
            .and_then(|m| m.avatar_file.as_deref()),
        None
    );

    // Upload PNG -> GET serves it with Cache-Control: no-cache.
    let (st, _, _) = send_bytes(
        &daemon,
        Method::POST,
        &avatar_uri,
        None,
        SAMPLE_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, hdrs, got) = send_raw(&daemon, Method::GET, &avatar_uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        hdrs.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        hdrs.get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        hdrs.get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    assert_eq!(got, SAMPLE_PNG);

    // PUT without avatar_file (or with a different one) preserves the uploaded avatar_file.
    let expected = format!("{}.avatar.png", agent.id);
    for attempted in [None, Some("other.jpg")] {
        let (st, updated): (_, AgentProfile) = send_json(
            &daemon,
            Method::PUT,
            &profile_uri,
            Some(serde_json::to_value(put_avatar_meta(attempted))?),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            updated
                .ui_meta
                .as_ref()
                .and_then(|m| m.avatar_file.as_deref()),
            Some(expected.as_str())
        );
    }
    let (st, _, got_after) = send_bytes(&daemon, Method::GET, &avatar_uri, None, vec![]).await?;
    assert_eq!((st, got_after.as_slice()), (StatusCode::OK, SAMPLE_PNG));
    daemon.shutdown().await;
    Ok(())
}

/// The agent form rebuilds `ui_meta` without `coordinator_commands`: a PUT that leaves the key
/// out keeps the stored list, a list replaces it and an empty list clears it.
#[tokio::test]
async fn profile_put_keeps_coordinator_commands_unless_the_request_names_them() -> TestResult {
    use flow_contracts::CoordinatorCommandKind as Command;
    let tmp = TempDir::new()?;
    let daemon = boot_daemon(&tmp.path().join("data")).await?;
    let meta = |commands: Option<Vec<Command>>| AgentUiMetadata {
        coordinator_commands: commands,
        ..AgentUiMetadata::default()
    };
    let declared = vec![Command::SessionState, Command::CreateCard];
    let create = sample_agent_req(None, "Coordinates", Some(meta(Some(declared.clone()))));
    let (st, agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(create)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let uri = format!("/api/agents/{}", agent.id);
    let put = |commands| UpdateAgentProfileRequest {
        name: agent.name.clone(),
        role: agent.role.clone(),
        avatar_cas_hash: None,
        runtime: agent.runtime.clone(),
        output_contract: agent.output_contract.clone(),
        budgets: agent.budgets.clone(),
        ui_meta: Some(meta(commands)),
        loop_guard: None,
        origin: None,
    };
    for (sent, kept) in [
        (None, declared),
        (
            Some(vec![Command::PauseSession]),
            vec![Command::PauseSession],
        ),
        (Some(Vec::new()), Vec::new()),
    ] {
        let label = format!("{sent:?}");
        let body = serde_json::to_value(put(sent))?;
        let (st, _): (_, AgentProfile) = send_json(&daemon, Method::PUT, &uri, Some(body)).await?;
        assert_eq!(st, StatusCode::OK, "{label}");
        let (_, stored): (_, AgentProfile) = send_json(&daemon, Method::GET, &uri, None).await?;
        let stored = stored.ui_meta.and_then(|m| m.coordinator_commands);
        assert_eq!(stored.unwrap_or_default(), kept, "{label}");
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn settings_put_refuses_secret_in_existing_unknown_key_without_modifying_file() -> TestResult
{
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;
    let settings_path = data_dir.join("settings.json");
    let original = format!(r#"{{"custom_unknown": "sk-{}"}}"#, "a1".repeat(12));
    std::fs::write(&settings_path, &original)?;

    let (st, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(json!({ "default_max_parallel_cards": 2 })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(err.fields.iter().any(|f| f.code == "forbidden_secret"));
    assert_eq!(std::fs::read(&settings_path)?, original.as_bytes());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn delete_agent_succeeds_when_avatar_removal_fails() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;
    let agent = create_global_agent(&daemon, "Unremovable Avatar").await?;
    std::fs::create_dir_all(
        data_dir
            .join("agents")
            .join(format!("{}.avatar.png", agent.id)),
    )?;

    let uri = format!("/api/agents/{}", agent.id);
    let (st, _, _) = send_bytes(&daemon, Method::DELETE, &uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _) = send_bytes(&daemon, Method::GET, &uri, None, vec![]).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn rebuild_honors_explicit_plugin_switches_in_definition_file() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;
    let agent = create_global_agent(&daemon, "Plugin Switch Rebuild").await?;
    daemon.shutdown().await;

    let cfg_path = agent_config_path(&data_dir, &agent.id);
    for expected in [true, false] {
        let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path)?)?;
        if let Some(obj) = cfg.as_object_mut() {
            obj.insert(
                "plugins".to_owned(),
                json!({ "notes": { "switches": { "save_notes": expected } } }),
            );
        }
        std::fs::write(&cfg_path, serde_json::to_string_pretty(&cfg)?)?;
        let daemon = boot_daemon(&data_dir).await?;
        let uri = format!("/api/agents/{}", agent.id);
        let (st, reloaded): (_, AgentProfile) = send_json(&daemon, Method::GET, &uri, None).await?;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            reloaded
                .ui_meta
                .as_ref()
                .and_then(|m| m.plugins.as_ref())
                .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes"))
                .copied(),
            Some(expected)
        );
        daemon.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn agent_loop_guard_is_saved_on_create_and_kept_on_update_without_it() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = boot_daemon(&tmp.path().join("data")).await?;
    let guard = |enabled: bool, threshold: u32| flow_contracts::projects_agents::LoopGuardConfig {
        enabled,
        repeat_threshold: NonZeroU32::new(threshold).unwrap_or(NonZeroU32::MIN),
    };
    let mut req = sample_agent_req(None, "Guarded", None);
    req.loop_guard = Some(guard(true, 2));
    let (st, refused): (_, Value) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(&req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["fields"][0]["field"], "loop_guard.repeat_threshold");
    req.loop_guard = Some(guard(false, 3));
    let (st, created): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(&req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(created.loop_guard, Some(guard(false, 3)));

    let uri = format!("/api/agents/{}", created.id);
    for (sent, kept) in [
        (None, guard(false, 3)),
        (Some(guard(true, 9)), guard(true, 9)),
    ] {
        let update = UpdateAgentProfileRequest {
            name: created.name.clone(),
            role: created.role.clone(),
            avatar_cas_hash: None,
            runtime: created.runtime.clone(),
            output_contract: created.output_contract.clone(),
            budgets: created.budgets.clone(),
            ui_meta: None,
            loop_guard: sent,
            origin: None,
        };
        let (st, _): (_, AgentProfile) = send_json(
            &daemon,
            Method::PUT,
            &uri,
            Some(serde_json::to_value(&update)?),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        let (_, read): (_, AgentProfile) = send_json(&daemon, Method::GET, &uri, None).await?;
        assert_eq!(read.loop_guard, Some(kept));
    }
    Ok(())
}
