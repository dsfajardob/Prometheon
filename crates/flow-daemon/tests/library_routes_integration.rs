#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{num::NonZeroU32, path::Path, process::Command, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AgentRuntimeConfig, ApiErrorEnvelope, ApiErrorResponse, CliProviderDetector,
    CreateAgentProfileRequest, HarnessDetection, HarnessId, InvocationBudgets, LibraryItemKind,
    LibraryScanPreview, LibraryScannedItem, LibrarySourceKind, LibrarySourceRecord,
    LibraryUpdateDiff, LocalMcpServerConfig, LoginState, OutputContract, OutputKind, Project,
    ProjectSettingsFile, ToolPermissions, UpdateAgentProfileRequest, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, library_db::LibraryConfigStore, start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct StaticDetector;
#[async_trait]
impl CliProviderDetector for StaticDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("2.1.0-test".to_owned()),
            resolved_path: Some("/usr/bin/claude".into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn boot_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(StaticDetector),
    )
    .await?;
    Ok(daemon)
}

async fn send_req(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    extra_headers: &[(&str, &str)],
    payload: Option<Value>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let body = match payload {
        Some(v) => serde_json::to_vec(&v)?,
        None => Vec::new(),
    };
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let resp = daemon
        .router()
        .oneshot(builder.body(Body::from(body))?)
        .await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    extra_headers: &[(&str, &str)],
    payload: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, _, bytes) = send_req(daemon, method.clone(), uri, extra_headers, payload).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "{method} {uri} -> {status}: parse error ({e}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

fn run_git(repo: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=Prometheon Test",
            "-c",
            "user.email=test@prometheon.local",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn sample_agent_req(
    project_id: Option<flow_contracts::ProjectId>,
    name: &str,
    library_item_ids: Vec<String>,
) -> CreateAgentProfileRequest {
    CreateAgentProfileRequest {
        project_id,
        name: name.to_owned(),
        role: "Library tester".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: None,
            system_prompt: "System.".to_owned(),
            main_prompt: "Prompt.".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids,
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::new(60).unwrap_or(NonZeroU32::MIN),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    }
}

#[tokio::test]
async fn builtin_knowledge_appears_and_plugin_settings_validate_and_persist() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("workspace");
    let plugin_dir = tmp.path().join("plugin-pkg");
    std::fs::create_dir_all(&ws_dir)?;
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("prometheon-plugin.json"),
        json!({
            "schema_version": 2,
            "plugin_id": "sample-notes",
            "name": "Sample Notes",
            "version": "1.0.0",
            "description": "Fixture plugin",
            "capabilities": ["mcp_tools"],
            "env_names": [],
            "settings_schema": [{
                "key": "note_limit",
                "label": "Note limit",
                "field_type": "integer",
                "default_value": 15,
                "min": 1,
                "max": 100
            }],
            "mcp_server": { "command": "node", "args": ["server.mjs"], "transport": "stdio" }
        })
        .to_string(),
    )?;
    let daemon = boot_daemon(&data_dir).await?;

    let source = json!({ "kind": "local_folder", "path": plugin_dir });
    let (st, shown): (_, serde_json::Value) = send_json(
        &daemon,
        Method::POST,
        "/api/plugins/preview",
        &[],
        Some(source.clone()),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _): (_, serde_json::Value) = send_json(
        &daemon,
        Method::POST,
        "/api/plugins/install",
        &[],
        Some(json!({
            "source": source,
            "approved_review_hash": shown["review_hash"],
            "expected_pin": shown["pin"],
            "confirmed_notice_hash": shown["notice"]["notice_hash"],
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, listed): (_, serde_json::Value) =
        send_json(&daemon, Method::GET, "/api/plugins", &[], None).await?;
    assert_eq!(st, StatusCode::OK);
    let sample = listed["installed"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|e| e["manifest"]["plugin_id"] == json!("sample-notes"))
        })
        .ok_or("missing sample-notes plugin entry")?;
    assert_eq!(sample["state"], json!("off"));
    assert!(!ws_dir.join(".prometheon").exists());
    assert!(!data_dir.join("library").exists());

    // Reject secret-shaped values with 422
    let (st, err): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/library/plugins/sample-notes/settings",
        &[],
        Some(json!({
            "enabled": true,
            "settings": { "note_limit": 20, "api_token": "sk-proj-secret1234567890abcdef" }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.code, "UNPROCESSABLE_ENTITY");

    // Save valid global plugin settings
    let (st, _, _) = send_req(
        &daemon,
        Method::PUT,
        "/api/library/plugins/sample-notes/settings",
        &[],
        Some(json!({ "enabled": true, "settings": { "note_limit": 20 } })),
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let saved = LibraryConfigStore::new(&data_dir).load()?;
    assert_eq!(
        saved.plugin_settings.get("sample-notes"),
        Some(&json!({ "note_limit": 20 }))
    );

    // Register a project and persist project-scoped plugin settings into <workspace>/.prometheon/settings.json
    let (st, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        &[],
        Some(json!({ "name": "Graph Project", "description": "", "root_path": ws_dir })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send_req(
        &daemon,
        Method::PUT,
        "/api/library/plugins/sample-notes/settings",
        &[],
        Some(json!({
            "enabled": true,
            "settings": { "note_limit": 35 },
            "project_id": project.id
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let ps_raw = std::fs::read_to_string(WorkspacePaths::of(&ws_dir).settings_file)?;
    let ps: ProjectSettingsFile = serde_json::from_str(&ps_raw)?;
    let saved = serde_json::to_value(&ps.plugins)?;
    assert_eq!(saved["sample-notes"]["enabled"], json!(true));
    assert_eq!(
        saved["sample-notes"]["settings"],
        json!({ "note_limit": 35 })
    );

    let (st, scopes): (_, serde_json::Value) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/plugins/scopes?project_id={}", project.id),
        &[],
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let effective = scopes["plugins"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["plugin_id"] == json!("sample-notes")))
        .ok_or("missing sample-notes in project scopes")?;
    assert_eq!(effective["effective"]["enabled"], json!(true));

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_folder_and_git_repo_lifecycle_with_template_update_and_409_delete() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("workspace");
    let local_dir = tmp.path().join("local-lib");
    let git_repo = tmp.path().join("remote-lib");
    std::fs::create_dir_all(&ws_dir)?;
    std::fs::create_dir_all(local_dir.join("skills/long-skill"))?;
    std::fs::create_dir_all(local_dir.join("agents"))?;
    std::fs::create_dir_all(&git_repo)?;

    // Long UTF-8 skill (> 2000 chars) to verify full content_preview on GET /items/{id}
    let long_body = format!("# Deep Skill\n{}", "x".repeat(2_400));
    std::fs::write(local_dir.join("skills/long-skill/SKILL.md"), &long_body)?;

    // Secret-stripped .mcp.json
    std::fs::write(
        local_dir.join(".mcp.json"),
        r#"{"mcpServers":{"docs":{"command":"npx","args":["docs-mcp"],"env":{"DOCS_TOKEN":"ghp_SecretShouldNeverLeak99999"}}}}"#,
    )?;

    // AgentTemplate JSON
    let tpl_json = json!({
        "schema_version": 1,
        "agent_id": "tpl_reviewer",
        "name": "Template Reviewer",
        "role": "Reviews diffs carefully",
        "category": "Qa",
        "harness_class": "ClaudeCodeHarness",
        "provider": "ClaudeCode",
        "model": "claude-sonnet-4-6",
        "system_prompt": "Review everything.",
        "main_prompt": "Inspect {{brief}}.",
        "output_contract": { "kind": "verdict" },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [],
        "fallback_when_judging": false,
        "capabilities": [],
        "budgets": { "timeout_secs": 180 },
        "env_names": ["REVIEW_MODE"]
    });
    std::fs::write(
        local_dir.join("agents/reviewer.json"),
        serde_json::to_string_pretty(&tpl_json)?,
    )?;

    // Seed local git repo simulating GitHub remote
    run_git(&git_repo, &["init", "-b", "main"])?;
    std::fs::write(
        git_repo.join("SKILL.md"),
        "---\nname: Git Skill v1\ndescription: From git\n---\n# Git Skill v1\n",
    )?;
    run_git(&git_repo, &["add", "."])?;
    run_git(&git_repo, &["commit", "-m", "v1"])?;
    let commit1 = run_git(&git_repo, &["rev-parse", "HEAD"])?;

    let daemon = boot_daemon(&data_dir).await?;
    let (st, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        &[],
        Some(json!({ "name": "Lib Workspace", "description": "", "root_path": ws_dir })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    // 1) Local folder preview -> selective install with AgentTemplate
    let local_loc = local_dir.to_string_lossy().into_owned();
    let (st, prev_local): (_, LibraryScanPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources",
        &[],
        Some(json!({ "location": local_loc })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prev_local.kind, LibrarySourceKind::LocalFolder);
    assert_eq!(prev_local.items.len(), 3);

    let tpl_id = "src_local--AgentTemplate--agents_reviewer.json";
    let skill_id = "src_local--Skill--skills_long-skill_SKILL.md";
    let mcp_id = "src_local--McpServer--.mcp.json--docs";
    let (st, _): (_, LibrarySourceRecord) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_local/install",
        &[],
        Some(json!({
            "location": local_loc,
            "selected_item_ids": [tpl_id, skill_id]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Verify created global agent has OutputKind::Text
    let (st, agents): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", &[], None).await?;
    assert_eq!(st, StatusCode::OK);
    let created_tpl = agents
        .iter()
        .find(|a| a.name == "Template Reviewer")
        .ok_or("missing created global agent from AgentTemplate")?;
    assert_eq!(created_tpl.output_contract.kind(), OutputKind::Text);

    // Duplicate AgentTemplate name on another install returns 409 Conflict
    let (st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_local_dup/install",
        &[],
        Some(json!({
            "location": local_loc,
            "selected_item_ids": ["src_local_dup--AgentTemplate--agents_reviewer.json"]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);

    // Verify full UTF-8 content on GET /api/library/items/{id} and stripped env_names on MCP item
    let (st, full_skill): (_, LibraryScannedItem) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/library/items/{skill_id}"),
        &[],
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        full_skill.content_preview.as_deref(),
        Some(long_body.as_str())
    );

    let (st, mcp_item): (_, LibraryScannedItem) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/library/items/{mcp_id}"),
        &[],
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mcp_item.env_names, vec!["DOCS_TOKEN".to_owned()]);
    assert!(!serde_json::to_string(&mcp_item)?.contains("ghp_SecretShouldNeverLeak99999"));

    // 2) GitHub URL offline lifecycle via X-Prometheon-Test-Git-Origin header
    let gh_url = "https://github.com/prometheon-test/offline-library";
    let git_hdr_val = git_repo.to_string_lossy().into_owned();
    let git_hdrs = [("X-Prometheon-Test-Git-Origin", git_hdr_val.as_str())];

    let (st, prev_gh): (_, LibraryScanPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources",
        &git_hdrs,
        Some(json!({ "location": gh_url })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prev_gh.kind, LibrarySourceKind::GitHub);
    assert_eq!(prev_gh.pinned_commit.as_deref(), Some(commit1.as_str()));

    let gh_skill_id = "src_gh--Skill--SKILL.md";
    let (st, gh_rec): (_, LibrarySourceRecord) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_gh/install",
        &git_hdrs,
        Some(json!({
            "location": gh_url,
            "pinned_commit": commit1,
            "selected_item_ids": [gh_skill_id]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(gh_rec.enabled_item_ids, vec![gh_skill_id.into()]);
    let clone_dir = WorkspacePaths::of(&ws_dir)
        .library_source_dir(&gh_rec.id)
        .ok_or("missing library_source_dir")?;
    assert!(clone_dir.join("SKILL.md").is_file());
    assert!(
        !data_dir.join("library").exists(),
        "HC8: never clone into FLOW_DATA_DIR"
    );

    // Advance git repo: remove SKILL.md, add commands/audit.md
    std::fs::remove_file(git_repo.join("SKILL.md"))?;
    std::fs::create_dir_all(git_repo.join("commands"))?;
    std::fs::write(git_repo.join("commands/audit.md"), "# Audit\nCheck code.")?;
    run_git(&git_repo, &["add", "-A"])?;
    run_git(&git_repo, &["commit", "-m", "v2"])?;
    let commit2 = run_git(&git_repo, &["rev-parse", "HEAD"])?;

    // Update diff apply: false
    let (st, dry_diff): (_, LibraryUpdateDiff) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_gh/update",
        &git_hdrs,
        Some(json!({ "apply": false })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dry_diff.old_commit.as_deref(), Some(commit1.as_str()));
    assert_eq!(dry_diff.new_commit.as_deref(), Some(commit2.as_str()));
    assert_eq!(dry_diff.removed_ids, vec![gh_skill_id.into()]);
    assert!(clone_dir.join("SKILL.md").is_file());

    // Update diff apply: true disables removed item
    let (st, applied): (_, LibraryUpdateDiff) = send_json(
        &daemon,
        Method::POST,
        "/api/library/sources/src_gh/update",
        &git_hdrs,
        Some(json!({ "apply": true })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(applied.new_commit.as_deref(), Some(commit2.as_str()));
    let (st, srcs_after): (_, Vec<LibrarySourceRecord>) =
        send_json(&daemon, Method::GET, "/api/library/sources", &[], None).await?;
    assert_eq!(st, StatusCode::OK);
    let gh_after = srcs_after
        .iter()
        .find(|s| s.id.as_str() == "src_gh")
        .ok_or("missing src_gh")?;
    assert!(gh_after.enabled_item_ids.is_empty());

    // Attach remaining item from src_gh to a new agent -> DELETE returns 409 naming agent -> detach -> DELETE succeeds
    let gh_cmd_id = "src_gh--Command--commands_audit.md";
    let (st, bound_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        &[],
        Some(serde_json::to_value(sample_agent_req(
            Some(project.id.clone()),
            "Audit Guard",
            vec![gh_cmd_id.to_owned()],
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, conflict): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::DELETE,
        "/api/library/sources/src_gh",
        &[],
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(conflict.message.contains("Audit Guard"));
    let fields = conflict.fields.ok_or("missing conflict fields")?;
    assert_eq!(fields[0].field, "referencing_agents");
    assert!(fields[0].message.contains("Audit Guard"));

    // Detach item from agent
    let AgentRuntimeConfig::CliHarness {
        provider,
        model,
        effort,
        system_prompt,
        main_prompt,
        mut tools,
        asset_worker,
    } = bound_agent.runtime
    else {
        return Err("expected CliHarness".into());
    };
    tools.library_item_ids.clear();
    let update_req = UpdateAgentProfileRequest {
        name: bound_agent.name,
        role: bound_agent.role,
        avatar_cas_hash: bound_agent.avatar_cas_hash,
        runtime: AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt,
            main_prompt,
            tools,
            asset_worker,
        },
        output_contract: bound_agent.output_contract,
        budgets: bound_agent.budgets,
        ui_meta: bound_agent.ui_meta,
        loop_guard: None,
        origin: None,
    };
    let (st, _): (_, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", bound_agent.id),
        &[],
        Some(serde_json::to_value(update_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Delete now succeeds and removes cached clone
    let (st, _, _) = send_req(
        &daemon,
        Method::DELETE,
        "/api/library/sources/src_gh",
        &[],
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!clone_dir.exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn agent_validation_rejects_unknown_library_item_ids_and_local_mcp_rejects_secrets()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;

    // POST /api/agents with missing_item returns 422 naming tools.library_item_ids
    let (st, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        &[],
        Some(serde_json::to_value(sample_agent_req(
            None,
            "Invalid Lib Agent",
            vec!["missing_item".to_owned()],
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        err.fields
            .iter()
            .any(|f| f.field == "tools.library_item_ids")
    );

    // Valid agent with empty library_item_ids succeeds, then PUT with missing_item returns 422
    let (st, ok_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        &[],
        Some(serde_json::to_value(sample_agent_req(
            None,
            "Valid Empty Lib",
            vec![],
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let AgentRuntimeConfig::CliHarness {
        provider,
        model,
        effort,
        system_prompt,
        main_prompt,
        mut tools,
        asset_worker,
    } = ok_agent.runtime
    else {
        return Err("expected CliHarness".into());
    };
    tools.library_item_ids = vec!["missing_item".to_owned()];
    let (st, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", ok_agent.id),
        &[],
        Some(serde_json::to_value(UpdateAgentProfileRequest {
            name: ok_agent.name,
            role: ok_agent.role,
            avatar_cas_hash: ok_agent.avatar_cas_hash,
            runtime: AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                system_prompt,
                main_prompt,
                tools,
                asset_worker,
            },
            output_contract: ok_agent.output_contract,
            budgets: ok_agent.budgets,
            ui_meta: ok_agent.ui_meta,
            loop_guard: None,
            origin: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        err.fields
            .iter()
            .any(|f| f.field == "tools.library_item_ids")
    );

    // PUT /api/library/local-mcp rejects KEY=VALUE in env_names and secret shapes with 422
    let bad_mcp = vec![LocalMcpServerConfig {
        id: "mcp_bad".into(),
        name: "Bad MCP".into(),
        command: "node".into(),
        args: vec!["srv.mjs".into()],
        env_names: vec!["OPENAI_API_KEY=sk-proj-secret1234567890abcdef".to_owned()],
        enabled: true,
        one_at_a_time: None,
    }];
    let (st, _): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/library/local-mcp",
        &[],
        Some(serde_json::to_value(&bad_mcp)?),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Valid local MCP saves, appears in GET /local-mcp and GET /items with source_id = "local_mcp"
    let good_mcp = vec![LocalMcpServerConfig {
        id: "mcp_good".into(),
        name: "Good MCP".into(),
        command: "npx".into(),
        args: vec!["-y".into(), "good-mcp".into()],
        env_names: vec!["OPENAI_API_KEY".to_owned()],
        enabled: true,
        one_at_a_time: None,
    }];
    let (st, saved): (_, Vec<LocalMcpServerConfig>) = send_json(
        &daemon,
        Method::PUT,
        "/api/library/local-mcp",
        &[],
        Some(serde_json::to_value(&good_mcp)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(saved, good_mcp);

    let (st, items): (_, Vec<LibraryScannedItem>) =
        send_json(&daemon, Method::GET, "/api/library/items", &[], None).await?;
    assert_eq!(st, StatusCode::OK);
    let mcp_item = items
        .iter()
        .find(|i| i.id.as_str() == "mcp_good")
        .ok_or("missing local mcp item")?;
    assert_eq!(mcp_item.source_id.as_str(), "local_mcp");
    assert_eq!(mcp_item.kind, LibraryItemKind::McpServer);
    assert_eq!(mcp_item.env_names, vec!["OPENAI_API_KEY".to_owned()]);

    daemon.shutdown().await;
    Ok(())
}
