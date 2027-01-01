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
    process::Stdio,
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentCategory, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, ApiErrorEnvelope,
    AttentionKind, AttentionSnapshot, BoardColumn, BrowseDirectoryResponse, CardSize,
    CheckDirectoryRequest, CheckDirectoryResponse, CliProviderDetector, CopySessionDocsRequest,
    CopySessionDocsResponse, CreateAgentProfileRequest, CreateDirectoryRequest,
    CreateProjectRequest, CreateProjectSpecRequest, CreateSessionCardRequest, CreateSessionRequest,
    CreateSessionTurnInput, EffortId, FlowId, FolderLinkStatus, HarnessDetection, HarnessId,
    HarnessRegistry, InvocationBudgets, LinkedFolder, LoginState, OutputContract, OutputKind,
    PlanQuotaWindow, Project, ProjectSpecDetail, ProjectSpecStatus, ReviseSessionSpecRequest,
    ReviseSessionSpecResponse, Session, SessionFolderBinding, SessionStatus, SpecDocument,
    SyncTurnCardsRequest, ToolPermissions, TurnConversationItem, TurnOutputRecord,
    TurnOutputRequirement, TurnOutputSpec, TurnStatus, UpdateAgentProfileRequest,
    UpdateProjectSpecRequest, UpdateSessionRequest, UpdateSessionTurnRequest, WorkspacePaths,
    session_branch_name,
};
use flow_daemon::{DaemonConfig, RunningDaemon, acquire_dir_lock, start_daemon_with_detector};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use serde_json::json;
use tempfile::TempDir;
use tokio::process::Command;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 16 * 1024 * 1024;
const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct StubCliProviderDetector;

#[async_trait]
impl CliProviderDetector for StubCliProviderDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        DefaultHarnessRegistry::default()
            .descriptors()
            .into_iter()
            .map(|desc| HarnessDetection {
                harness_id: desc.harness_id,
                installed: true,
                version: Some("1.0.0-stub".to_owned()),
                resolved_path: Some(PathBuf::from(format!(
                    "/usr/local/bin/{}",
                    desc.binary_name
                ))),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}

async fn start_spec003_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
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
        Arc::new(StubCliProviderDetector),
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
            "failed to decode JSON response for {uri} (status {status}): {err}; raw='{}'",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn run_git(cwd: &Path, args: &[&str]) -> TestResult {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = cmd.output().await?;
    if !output.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(())
}

async fn init_git_repo(dir: &Path, branch: &str) -> TestResult {
    tokio::fs::create_dir_all(dir).await?;
    run_git(dir, &["init"]).await?;
    run_git(dir, &["checkout", "-B", branch]).await?;
    tokio::fs::write(dir.join("README.md"), "# Spec 003 Repo\n").await?;
    run_git(dir, &["add", "-A"]).await?;
    run_git(
        dir,
        &[
            "-c",
            "user.name=Prometheon Test",
            "-c",
            "user.email=test@prometheon.local",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--no-verify",
            "-m",
            "initial commit",
        ],
    )
    .await?;
    Ok(())
}

fn encode_query_component(raw: &str) -> String {
    let mut encoded = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        let ch = *byte;
        if ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(ch));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{ch:02X}");
        }
    }
    encoded
}

#[tokio::test]
async fn fs_browse_and_mkdir_detects_git_hidden_folders_and_validates() -> TestResult {
    let data_dir = TempDir::new()?;
    let browse_root = TempDir::new()?;
    let daemon = start_spec003_daemon(data_dir.path()).await?;

    let git_repo_dir = browse_root.path().join("alpha-repo");
    init_git_repo(&git_repo_dir, "feat/fs-browser").await?;

    let plain_dir = browse_root.path().join("beta-docs");
    tokio::fs::create_dir_all(&plain_dir).await?;

    let hidden_dir = browse_root.path().join(".hidden-cache");
    tokio::fs::create_dir_all(&hidden_dir).await?;

    // Regular file should NOT be listed as a directory entry, and triggers 409 if mkdir collides.
    let regular_file = browse_root.path().join("notes.txt");
    tokio::fs::write(&regular_file, "hello").await?;

    let root_encoded = encode_query_component(&browse_root.path().to_string_lossy());

    // 1. Browse without hidden folders.
    let (status, listed): (_, BrowseDirectoryResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/fs/browse?path={root_encoded}&include_hidden=false"),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        listed.current_path,
        tokio::fs::canonicalize(browse_root.path()).await?
    );
    assert!(listed.is_writable_on_disk);
    assert_eq!(listed.git_branch, None);
    assert!(!listed.shortcuts.is_empty());

    let names: Vec<&str> = listed.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["alpha-repo", "beta-docs"]);
    assert_eq!(
        listed.entries[0].git_branch.as_deref(),
        Some("feat/fs-browser")
    );
    assert!(listed.entries[0].is_writable_on_disk);
    assert!(!listed.entries[0].is_hidden);
    assert_eq!(listed.entries[1].git_branch, None);

    // 2. Browse with include_hidden=true shows .hidden-cache.
    let (status_hidden, listed_hidden): (_, BrowseDirectoryResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/fs/browse?path={root_encoded}&include_hidden=true"),
        None,
    )
    .await?;
    assert_eq!(status_hidden, StatusCode::OK);
    assert!(
        listed_hidden
            .entries
            .iter()
            .any(|e| e.name == ".hidden-cache" && e.is_hidden)
    );

    // 3. Browse invalid directory returns 422 with field "path" / code "invalid_directory".
    let missing_encoded =
        encode_query_component(&browse_root.path().join("nope").to_string_lossy());
    let (status_err, err_env): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/fs/browse?path={missing_encoded}"),
        None,
    )
    .await?;
    assert_eq!(status_err, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        err_env
            .fields
            .iter()
            .any(|f| f.field == "path" && f.code == "invalid_directory")
    );

    // 3b. POST /api/fs/check verifies writability and git branch on picked directories.
    let (check_status, checked): (_, CheckDirectoryResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/check",
        Some(serde_json::to_value(CheckDirectoryRequest {
            path: git_repo_dir.clone(),
        })?),
    )
    .await?;
    assert_eq!(check_status, StatusCode::OK);
    assert_eq!(
        checked.canonical_path,
        tokio::fs::canonicalize(&git_repo_dir).await?
    );
    assert!(checked.is_writable_on_disk);
    assert_eq!(checked.git_branch.as_deref(), Some("feat/fs-browser"));

    // 4. POST /api/fs/mkdir creates a new directory and returns BrowseDirectoryResponse.
    let mkdir_req = CreateDirectoryRequest {
        parent_path: browse_root.path().to_path_buf(),
        name: "gamma-app".to_owned(),
        init_git: None,
    };
    let (mkdir_status, created_browse): (_, BrowseDirectoryResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/mkdir",
        Some(serde_json::to_value(mkdir_req)?),
    )
    .await?;
    assert_eq!(mkdir_status, StatusCode::CREATED);
    assert_eq!(
        created_browse.current_path,
        tokio::fs::canonicalize(browse_root.path().join("gamma-app")).await?
    );
    assert!(browse_root.path().join("gamma-app").is_dir());

    // 5. POST /api/fs/mkdir rejects invalid names with 422.
    for bad_name in ["", "  ", "..", "a/b"] {
        let bad_req = CreateDirectoryRequest {
            parent_path: browse_root.path().to_path_buf(),
            name: bad_name.to_owned(),
            init_git: None,
        };
        let (bad_status, bad_env): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            "/api/fs/mkdir",
            Some(serde_json::to_value(bad_req)?),
        )
        .await?;
        assert_eq!(bad_status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad_env.fields.iter().any(|f| f.field == "name"));
    }

    // 6. POST /api/fs/mkdir returns 409 when colliding with an existing file.
    let conflict_req = CreateDirectoryRequest {
        parent_path: browse_root.path().to_path_buf(),
        name: "notes.txt".to_owned(),
        init_git: None,
    };
    let (conflict_status, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/mkdir",
        Some(serde_json::to_value(conflict_req)?),
    )
    .await?;
    assert_eq!(conflict_status, StatusCode::CONFLICT);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn agent_ui_metadata_round_trips_through_create_list_get_and_update() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec003_daemon(data_dir.path()).await?;

    let initial_meta = AgentUiMetadata {
        category: AgentCategory::Dev,
        archived: false,
        icon_glyph: Some("terminal".to_owned()),
        icon_color: Some("#38bdf8".to_owned()),
        stop_on_repeat: true,
        fallback_models: vec!["claude-haiku-5-5".to_owned()],
        fallback_when_judging: false,
        fallbacks: None,
        quota_windows: vec![PlanQuotaWindow {
            label: "5h window".to_owned(),
            used_percent: 42,
            reset_note: "resets in 2h".to_owned(),
        }],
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
        name: "Neon Coder".to_owned(),
        role: "Rust Implementer".to_owned(),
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
    assert_eq!(created.ui_meta, Some(initial_meta.clone()));

    let (list_status, listed): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(list_status, StatusCode::OK);
    let found_in_list = listed
        .iter()
        .find(|a| a.id == created.id)
        .ok_or("created agent missing from list")?;
    assert_eq!(found_in_list.ui_meta, Some(initial_meta.clone()));

    let updated_meta = AgentUiMetadata {
        category: AgentCategory::Qa,
        archived: true,
        icon_glyph: Some("shield-check".to_owned()),
        icon_color: Some("#f59e0b".to_owned()),
        stop_on_repeat: true,
        fallback_models: vec!["claude-opus-4-6".to_owned()],
        fallback_when_judging: true,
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

    let update_req = UpdateAgentProfileRequest {
        name: created.name.clone(),
        role: "Lead QA".to_owned(),
        avatar_cas_hash: None,
        runtime: created.runtime.clone(),
        output_contract: created.output_contract.clone(),
        budgets: created.budgets.clone(),
        ui_meta: Some(updated_meta.clone()),
        loop_guard: None,
        origin: None,
    };

    let (update_status, updated): (_, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", created.id),
        Some(serde_json::to_value(update_req)?),
    )
    .await?;
    assert_eq!(update_status, StatusCode::OK);
    assert_eq!(updated.ui_meta, Some(updated_meta.clone()));

    let (get_status, fetched): (_, AgentProfile) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}", created.id),
        None,
    )
    .await?;
    assert_eq!(get_status, StatusCode::OK);
    assert_eq!(fetched.ui_meta, Some(updated_meta));

    // Also verify clearing ui_meta via DB layer removes the row cleanly.
    let mut cleared = fetched;
    cleared.ui_meta = None;
    let db_updated = daemon
        .state()
        .db
        .update_agent_with_hash(&cleared, "hash_cleared")
        .await?
        .ok_or("agent should exist")?;
    assert_eq!(db_updated.ui_meta, None);

    let (get_after_clear, fetched_after_clear): (_, AgentProfile) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}", cleared.id),
        None,
    )
    .await?;
    assert_eq!(get_after_clear, StatusCode::OK);
    assert_eq!(fetched_after_clear.ui_meta, None);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn personalized_sessions_turns_cards_and_attention_lifecycle() -> TestResult {
    let data_dir = TempDir::new()?;
    let project_dir = TempDir::new()?;
    let daemon = start_spec003_daemon(data_dir.path()).await?;

    // Create a project so session resolves project_name automatically.
    let proj_req = CreateProjectRequest {
        name: "Prometheon Core".to_owned(),
        description: "Workspace".to_owned(),
        root_path: project_dir.path().to_path_buf(),
        asset_output_subdir: None,
        init_git: None,
    };
    let (proj_status, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(proj_req)?),
    )
    .await?;
    assert_eq!(proj_status, StatusCode::CREATED);

    // Reject empty session title with 422.
    let bad_session_req = CreateSessionRequest {
        project_id: Some(project.id.clone()),
        flow_id: None,
        project_name: None,
        title: "   ".to_owned(),
        brief: "Empty title check".to_owned(),
        yolo_enabled: false,
        turns: Vec::new(),
        delivery_policy: None,
        commit_author_mode: None,
        disabled_node_ids: None,
        spec_id: None,
        spec_version: None,
        skip_spec_turn: None,
        skip_optional_steps: None,
        folder_bindings: None,
        ..Default::default()
    };
    let (bad_status, bad_env): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(bad_session_req)?),
    )
    .await?;
    assert_eq!(bad_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad_env.fields.iter().any(|f| f.field == "title"));

    // Create a session with 3 personalized turns (None, Optional, Required).
    let create_req = CreateSessionRequest {
        project_id: Some(project.id.clone()),
        flow_id: None,
        project_name: None,
        title: "Ship SPEC-003 Backend".to_owned(),
        brief: "Build sessions, turns, and folder browser".to_owned(),
        yolo_enabled: false,
        turns: vec![
            CreateSessionTurnInput {
                title: "Gather Context".to_owned(),
                round: 1,
                requires: "Read repository layout".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::None,
                    expected_kind: None,
                    description: "Mental context only".to_owned(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: vec!["Researcher".to_owned()],
            },
            CreateSessionTurnInput {
                title: "Draft Architecture".to_owned(),
                round: 1,
                requires: "Propose module boundaries".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: Some(OutputKind::Text),
                    description: "Optional notes".to_owned(),
                },
                human_gate: true,
                loop_label: None,
                agent_names: vec!["Architect".to_owned()],
            },
            CreateSessionTurnInput {
                title: "Implement Code".to_owned(),
                round: 2,
                requires: "Write Rust modules and tests".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Code),
                    description: "Passing workspace diff".to_owned(),
                },
                human_gate: false,
                loop_label: Some("QA Loop".to_owned()),
                agent_names: vec!["Coder".to_owned()],
            },
        ],
        delivery_policy: None,
        commit_author_mode: None,
        disabled_node_ids: None,
        spec_id: None,
        spec_version: None,
        skip_spec_turn: None,
        skip_optional_steps: None,
        folder_bindings: None,
        ..Default::default()
    };

    let (create_status, session): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(create_req)?),
    )
    .await?;
    assert_eq!(create_status, StatusCode::CREATED);
    assert_eq!(session.project_name, "Prometheon Core");
    assert_eq!(session.status, SessionStatus::Paused);
    assert_eq!(session.current_round, 1);
    assert_eq!(session.turns.len(), 3);
    assert_eq!(session.active_turn_id, Some(session.turns[0].id.clone()));
    assert_eq!(
        session.turns[0].output_spec.requirement,
        TurnOutputRequirement::None
    );
    assert_eq!(
        session.turns[1].output_spec.requirement,
        TurnOutputRequirement::Optional
    );
    assert_eq!(
        session.turns[2].output_spec.requirement,
        TurnOutputRequirement::Required
    );
    assert_eq!(session.turns[2].loop_label.as_deref(), Some("QA Loop"));

    let t1_id = session.turns[0].id.clone();
    let t2_id = session.turns[1].id.clone();
    let t3_id = session.turns[2].id.clone();

    // 1. Start Turn 1 (None output requirement) -> Running.
    let (t1_run_status, s_t1_run): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/turns/{}", session.id, t1_id),
        Some(serde_json::to_value(UpdateSessionTurnRequest {
            title: None,
            round: None,
            requires: None,
            output_spec: None,
            human_gate: None,
            loop_label: None,
            status: Some(TurnStatus::Running),
            add_output: None,
            add_conversation: None,
            add_activity: Some("Started scanning crates".to_owned()),
        })?),
    )
    .await?;
    assert_eq!(t1_run_status, StatusCode::OK);
    assert_eq!(s_t1_run.status, SessionStatus::Running);
    assert!(s_t1_run.turns[0].started_at_utc_ms.is_some());
    assert_eq!(s_t1_run.turns[0].activity.len(), 1);
    assert_eq!(s_t1_run.turns[0].agents[0].status, TurnStatus::Running);

    // 2. Complete Turn 1 WITHOUT outputs -> succeeds & advances active_turn_id to Turn 2.
    let (t1_done_status, s_t1_done): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/turns/{}", session.id, t1_id),
        Some(serde_json::to_value(UpdateSessionTurnRequest {
            title: None,
            round: None,
            requires: None,
            output_spec: None,
            human_gate: None,
            loop_label: None,
            status: Some(TurnStatus::Done),
            add_output: None,
            add_conversation: None,
            add_activity: None,
        })?),
    )
    .await?;
    assert_eq!(t1_done_status, StatusCode::OK);
    assert_eq!(s_t1_done.turns[0].status, TurnStatus::Done);
    assert!(s_t1_done.turns[0].outputs.is_empty());
    assert!(s_t1_done.turns[0].ended_at_utc_ms.is_some());
    assert_eq!(s_t1_done.active_turn_id, Some(t2_id.clone()));

    // 3. Turn 2 (human_gate: true, Optional output) waits for user -> NeedsYou + /api/attention.
    let (_, s_t2_wait): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/turns/{}", session.id, t2_id),
        Some(serde_json::to_value(UpdateSessionTurnRequest {
            title: None,
            round: None,
            requires: None,
            output_spec: None,
            human_gate: None,
            loop_label: None,
            status: Some(TurnStatus::WaitingForYou),
            add_output: None,
            add_conversation: Some(TurnConversationItem {
                id: "msg_1".to_owned(),
                speaker: "Architect".to_owned(),
                role: "question".to_owned(),
                text: "Proceed with SQLite JSON column?".to_owned(),
                timestamp_utc_ms: 1_700_000_000_000,
            }),
            add_activity: None,
        })?),
    )
    .await?;
    assert_eq!(s_t2_wait.status, SessionStatus::NeedsYou);

    let (att_status, attention): (_, AttentionSnapshot) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    assert_eq!(att_status, StatusCode::OK);
    let attention_items = attention.items;
    assert_eq!(attention_items.len(), 1);
    assert_eq!(attention_items[0].kind, AttentionKind::HumanReviewGate);
    assert_eq!(attention_items[0].action_label, "Review");
    assert_eq!(attention_items[0].turn_id, Some(t2_id.clone()));

    // Complete Turn 2 without outputs -> advances active_turn_id to Turn 3 and round 2.
    let (_, s_t2_done): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/turns/{}", session.id, t2_id),
        Some(serde_json::to_value(UpdateSessionTurnRequest {
            title: None,
            round: None,
            requires: None,
            output_spec: None,
            human_gate: None,
            loop_label: None,
            status: Some(TurnStatus::Done),
            add_output: None,
            add_conversation: None,
            add_activity: None,
        })?),
    )
    .await?;
    assert_eq!(s_t2_done.active_turn_id, Some(t3_id.clone()));
    assert_eq!(s_t2_done.current_round, 2);

    // 4. Complete Turn 3 (Required output) WITH an output record -> Session becomes Completed.
    let (_, s_t3_done): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/turns/{}", session.id, t3_id),
        Some(serde_json::to_value(UpdateSessionTurnRequest {
            title: None,
            round: None,
            requires: None,
            output_spec: None,
            human_gate: None,
            loop_label: None,
            status: Some(TurnStatus::Done),
            add_output: Some(TurnOutputRecord {
                id: "out_1".to_owned(),
                label: "sessions_routes.rs".to_owned(),
                kind: OutputKind::Code,
                summary: "Implemented session REST endpoints".to_owned(),
                card_code: Some("C-1".to_owned()),
                branch_or_path: Some("crates/flow-daemon/src/sessions_routes.rs".to_owned()),
                status_badge: Some("Passing".to_owned()),
                asset_hash: None,
                created_at_utc_ms: 1_700_000_000_500,
            }),
            add_conversation: None,
            add_activity: None,
        })?),
    )
    .await?;
    assert_eq!(s_t3_done.status, SessionStatus::Completed);
    assert_eq!(s_t3_done.turns[2].outputs.len(), 1);
    assert_eq!(s_t3_done.active_turn_id, None);

    // 5. Add a card -> generates code "C-1"; its work blocks it (no route moves a card there)
    // -> NeedsYou & BlockedCard attention once the board is written again.
    let (card_status, s_with_card): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(serde_json::to_value(CreateSessionCardRequest {
            code: None,
            title: "Verify Windows job object".to_owned(),
            brief: "Needs Windows runner check".to_owned(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: Some("Platform".to_owned()),
            folder_id: None,
            group_id: None,
            tags: vec!["windows".to_owned()],
            depends_on_codes: vec![],
            assigned_agent_name: Some("Coder".to_owned()),
            author_name: None,
            round: None,
            size: Some(CardSize::S),
            chat_draft: None,
        })?),
    )
    .await?;
    assert_eq!(card_status, StatusCode::CREATED);
    assert_eq!(s_with_card.cards.len(), 1);
    assert_eq!(s_with_card.cards[0].code, "C-1");
    let card_id = s_with_card.cards[0].id.clone();
    let store = daemon.state().workspaces.open(project_dir.path()).await?;
    support::set_card_column(&store, &session.id, &card_id, BoardColumn::Blocked).await?;
    let card_uri = format!("/api/sessions/{}/cards/{}", session.id, card_id);
    let (_, s_with_card): (_, Session) =
        send_json(&daemon, Method::PATCH, &card_uri, Some(json!({}))).await?;
    assert_eq!(s_with_card.status, SessionStatus::NeedsYou);

    let (_, attention_card): (_, AttentionSnapshot) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    let attention_card = attention_card.items;
    assert_eq!(attention_card.len(), 1);
    assert_eq!(attention_card[0].kind, AttentionKind::BlockedCard);
    assert_eq!(attention_card[0].action_label, "Look");
    assert_eq!(attention_card[0].card_code.as_deref(), Some("C-1"));

    // Return the card to the Backlog (a session with no flow: only the board changes) ->
    // clears attention and restores SessionStatus::Completed.
    let (move_status, s_resolved): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("{card_uri}/return"),
        Some(json!({"comment": "Later"})),
    )
    .await?;
    assert_eq!(move_status, StatusCode::OK);
    assert_eq!(s_resolved.cards[0].column, BoardColumn::Backlog);
    assert_eq!(s_resolved.status, SessionStatus::Completed);

    let (_, attention_cleared): (_, AttentionSnapshot) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    assert!(attention_cleared.items.is_empty());

    // 6. Append and delete a turn, verify re-indexing, and update session metadata.
    let (add_turn_status, s_added_turn): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/turns", session.id),
        Some(serde_json::to_value(CreateSessionTurnInput {
            title: "Extra Polish".to_owned(),
            round: 3,
            requires: String::new(),
            output_spec: TurnOutputSpec {
                requirement: TurnOutputRequirement::None,
                expected_kind: None,
                description: String::new(),
            },
            human_gate: false,
            loop_label: None,
            agent_names: vec![],
        })?),
    )
    .await?;
    assert_eq!(add_turn_status, StatusCode::CREATED);
    assert_eq!(s_added_turn.turns.len(), 4);
    assert_eq!(s_added_turn.turns[3].order_index, 3);
    let extra_turn_id = s_added_turn.turns[3].id.clone();

    let (del_turn_status, s_after_del_turn): (_, Session) = send_json(
        &daemon,
        Method::DELETE,
        &format!("/api/sessions/{}/turns/{}", session.id, extra_turn_id),
        None,
    )
    .await?;
    assert_eq!(del_turn_status, StatusCode::OK);
    assert_eq!(s_after_del_turn.turns.len(), 3);

    // Update session title and yolo flag.
    let (patch_session_status, s_patched): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}", session.id),
        Some(serde_json::to_value(UpdateSessionRequest {
            title: Some("Shipped SPEC-003 Backend".to_owned()),
            flow_id: None,
            status: None,
            yolo_enabled: Some(true),
            delivered_round: Some(2),
            current_round: None,
            delivery_policy: None,
            commit_author_mode: None,
            active_turn_id: None,
            after_restart: None,
            max_parallel_cards: None,
            reset_max_parallel_cards: None,
        })?),
    )
    .await?;
    assert_eq!(patch_session_status, StatusCode::OK);
    assert_eq!(s_patched.title, "Shipped SPEC-003 Backend");
    // No switch anywhere (no flow, no project switches): YOLO stays off.
    assert!(!s_patched.yolo_enabled);
    assert_eq!(s_patched.yolo, None);
    assert_eq!(s_patched.delivered_round, 2);

    // Delete card & session cleanly.
    let (del_card_status, s_no_cards): (_, Session) = send_json(
        &daemon,
        Method::DELETE,
        &format!("/api/sessions/{}/cards/{}", session.id, card_id),
        None,
    )
    .await?;
    assert_eq!(del_card_status, StatusCode::OK);
    assert!(s_no_cards.cards.is_empty());

    let (del_session_status, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/sessions/{}", session.id),
        None,
    )
    .await?;
    assert_eq!(del_session_status, StatusCode::NO_CONTENT);

    let (list_after_del_status, remaining): (_, Vec<Session>) =
        send_json(&daemon, Method::GET, "/api/sessions", None).await?;
    assert_eq!(list_after_del_status, StatusCode::OK);
    assert!(remaining.is_empty());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cross_workspace_sessions_and_attention_merge_and_skip_unavailable() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, fresh_dir, ws_a, ws_b) = (
        tmp.path().join("data"),
        tmp.path().join("fresh"),
        tmp.path().join("ws-a"),
        tmp.path().join("ws-b"),
    );
    tokio::fs::create_dir_all(&ws_a).await?;
    tokio::fs::create_dir_all(&ws_b).await?;

    let daemon = start_spec003_daemon(&data_dir).await?;
    let mut projects = Vec::new();
    for (name, root) in [("Alpha", &ws_a), ("Beta", &ws_b)] {
        let body = json!({ "name": name, "description": "", "root_path": root });
        projects.push(
            send_json::<Project>(&daemon, Method::POST, "/api/projects", Some(body))
                .await?
                .1,
        );
    }
    let mut sessions = Vec::new();
    for (proj, title) in [(&projects[0], "Alpha Ses"), (&projects[1], "Beta Ses")] {
        let body = json!({
            "project_id": proj.id, "title": title, "brief": "B", "yolo_enabled": false,
            "turns": [{
                "title": format!("{title} Gate"), "round": 1, "requires": "",
                "output_spec": { "requirement": "Optional", "expected_kind": "Text", "description": "" },
                "human_gate": true, "agent_names": []
            }]
        });
        let ses = send_json::<Session>(&daemon, Method::POST, "/api/sessions", Some(body))
            .await?
            .1;
        let uri = format!("/api/sessions/{}/turns/{}", ses.id, ses.turns[0].id);
        let upd = send_json::<Session>(
            &daemon,
            Method::PATCH,
            &uri,
            Some(json!({ "status": "WaitingForYou" })),
        )
        .await?
        .1;
        sessions.push(upd);
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    let (s_st, merged_s): (_, Vec<Session>) =
        send_json(&daemon, Method::GET, "/api/sessions", None).await?;
    let (a_st, merged_a): (_, AttentionSnapshot) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    let merged_a = merged_a.items;
    assert_eq!((s_st, a_st), (StatusCode::OK, StatusCode::OK));
    assert_eq!(
        merged_s.iter().map(|s| &s.id).collect::<Vec<_>>(),
        vec![&sessions[1].id, &sessions[0].id]
    );
    assert_eq!(
        merged_a.iter().map(|a| &a.session_id).collect::<Vec<_>>(),
        vec![&sessions[1].id, &sessions[0].id]
    );
    daemon.shutdown().await;

    // Move Beta away -> reported unavailable on /projects, skipped on /sessions & /attention.
    let moved_b = tmp.path().join("ws-b-moved");
    tokio::fs::rename(&ws_b, &moved_b).await?;
    let restarted = start_spec003_daemon(&data_dir).await?;
    let (_, projs): (_, Vec<Project>) =
        send_json(&restarted, Method::GET, "/api/projects", None).await?;
    assert_eq!(
        projs
            .iter()
            .find(|p| p.id == projects[0].id)
            .and_then(|p| p.available),
        Some(true)
    );
    assert_eq!(
        projs
            .iter()
            .find(|p| p.id == projects[1].id)
            .and_then(|p| p.available),
        Some(false)
    );
    let (s_st, part_s): (_, Vec<Session>) =
        send_json(&restarted, Method::GET, "/api/sessions", None).await?;
    let (a_st, part_a): (_, AttentionSnapshot) =
        send_json(&restarted, Method::GET, "/api/attention", None).await?;
    let part_a = part_a.items;
    assert_eq!((s_st, a_st), (StatusCode::OK, StatusCode::OK));
    assert_eq!(
        part_s.iter().map(|s| &s.id).collect::<Vec<_>>(),
        vec![&sessions[0].id]
    );
    assert_eq!(
        part_a.iter().map(|a| &a.session_id).collect::<Vec<_>>(),
        vec![&sessions[0].id]
    );
    restarted.shutdown().await;
    tokio::fs::rename(&moved_b, &ws_b).await?;

    // Fresh empty data_dir (no cache) re-reads both workspaces without loss.
    let fresh = start_spec003_daemon(&fresh_dir).await?;
    for (name, root) in [("Alpha", &ws_a), ("Beta", &ws_b)] {
        let body = json!({ "name": name, "description": "", "root_path": root });
        assert_eq!(
            send_json::<Project>(&fresh, Method::POST, "/api/projects", Some(body))
                .await?
                .0,
            StatusCode::CREATED
        );
    }
    let (_, rebuilt_s): (_, Vec<Session>) =
        send_json(&fresh, Method::GET, "/api/sessions", None).await?;
    let (_, rebuilt_a): (_, AttentionSnapshot) =
        send_json(&fresh, Method::GET, "/api/attention", None).await?;
    assert_eq!((rebuilt_s.len(), rebuilt_a.items.len()), (2, 2));
    fresh.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn writes_to_unavailable_workspace_return_409_with_folder_and_reason() -> TestResult {
    #[cfg(unix)]
    struct RestoreMode(PathBuf, u32);
    #[cfg(unix)]
    impl Drop for RestoreMode {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(self.1));
        }
    }

    let tmp = TempDir::new()?;
    let (data_dir, ws_a, ws_b, ws_bad) = (
        tmp.path().join("data"),
        tmp.path().join("ws-target"),
        tmp.path().join("ws-healthy"),
        tmp.path().join("ws-bad"),
    );
    for dir in [&ws_a, &ws_b, &ws_bad] {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(WorkspacePaths::of(&ws_bad).root, "not a dir").await?;

    let daemon = start_spec003_daemon(&data_dir).await?;
    assert_eq!(
        send_json::<ApiErrorEnvelope>(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(json!({ "name": "Bad", "description": "", "root_path": ws_bad }))
        )
        .await?
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let proj_a = send_json::<Project>(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Target", "description": "", "root_path": ws_a })),
    )
    .await?
    .1;
    let proj_b = send_json::<Project>(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Healthy", "description": "", "root_path": ws_b })),
    )
    .await?
    .1;
    let spec_a = send_json::<ProjectSpecDetail>(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", proj_a.id),
        Some(json!({ "title": "Spec A", "markdown_body": "# A" })),
    )
    .await?
    .1;
    let spec_b = send_json::<ProjectSpecDetail>(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", proj_b.id),
        Some(json!({ "title": "Spec B", "markdown_body": "# B" })),
    )
    .await?
    .1;
    let ses_a = send_json::<Session>(&daemon, Method::POST, "/api/sessions", Some(json!({ "project_id": proj_a.id, "title": "Ses A", "brief": "B", "yolo_enabled": false, "turns": [] }))).await?.1;
    let agt_a = send_json::<AgentProfile>(&daemon, Method::POST, "/api/agents", Some(json!({
        "project_id": proj_a.id, "name": "Scoped A", "role": "Dev",
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6", "system_prompt": "t", "main_prompt": "{{brief}}", "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
        "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 }
    }))).await?.1;
    assert_eq!(
        send_json::<ApiErrorEnvelope>(
            &daemon,
            Method::PATCH,
            "/api/specs/spc_missing",
            Some(json!({ "title": "X" }))
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );

    let (folder_str, paths_a, ses_uri) = (
        proj_a.root_path.display().to_string(),
        WorkspacePaths::of(&proj_a.root_path),
        format!("/api/sessions/{}", ses_a.id),
    );
    let check_409 = |label: &str, (st, err): (StatusCode, ApiErrorEnvelope), reason: &str| {
        assert_eq!(st, StatusCode::CONFLICT, "{label}: {err:?}");
        assert!(
            err.fields.iter().any(|f| f.code == "workspace_unavailable"),
            "{label}: {err:?}"
        );
        assert!(
            err.detail.contains(&folder_str) && err.detail.contains(reason),
            "{label}: {}",
            err.detail
        );
    };

    // 1. Locked: PATCH session + one locked check per helper path + healthy workspace still writable.
    daemon.state().workspaces.close_all().await;
    let lock_a = acquire_dir_lock(&paths_a.root)?;
    for (label, method, uri, body) in [
        (
            "locked/session",
            Method::PATCH,
            ses_uri.clone(),
            Some(json!({ "title": "Upd" })),
        ),
        (
            "locked/find_spec",
            Method::PATCH,
            format!("/api/specs/{}", spec_a.spec.id),
            Some(json!({ "title": "Upd" })),
        ),
        (
            "locked/find_agent",
            Method::DELETE,
            format!("/api/agents/{}", agt_a.id),
            None,
        ),
        (
            "locked/create_open",
            Method::POST,
            format!("/api/projects/{}/specs", proj_a.id),
            Some(json!({ "title": "New", "markdown_body": "#" })),
        ),
    ] {
        check_409(
            label,
            send_json(&daemon, method, &uri, body).await?,
            "in use by another Prometheon instance",
        );
    }
    assert_eq!(
        send_json::<ProjectSpecDetail>(
            &daemon,
            Method::PATCH,
            &format!("/api/specs/{}", spec_b.spec.id),
            Some(json!({ "title": "Spec B Ok" }))
        )
        .await?
        .0,
        StatusCode::OK
    );
    drop(lock_a);

    // 2. Read-only .prometheon (skipped as root on Unix; RAII guard always restores permissions).
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if std::fs::metadata(tmp.path())?.uid() != 0 {
            daemon.state().workspaces.close_all().await;
            std::fs::set_permissions(&paths_a.root, std::fs::Permissions::from_mode(0o555))?;
            let _restore = RestoreMode(paths_a.root.clone(), 0o755);
            check_409(
                "readonly",
                send_json(
                    &daemon,
                    Method::PATCH,
                    &ses_uri,
                    Some(json!({ "title": "Upd" })),
                )
                .await?,
                "not writable",
            );
        }
    }

    // 3. Missing folder: its session may be in it, so a read answers 409 too, never 404 (gone).
    daemon.state().workspaces.close_all().await;
    tokio::fs::rename(&proj_a.root_path, tmp.path().join("ws-target-moved")).await?;
    check_409(
        "missing",
        send_json(
            &daemon,
            Method::PATCH,
            &ses_uri,
            Some(json!({ "title": "Upd" })),
        )
        .await?,
        "missing",
    );
    check_409(
        "missing/read",
        send_json(&daemon, Method::GET, &ses_uri, None).await?,
        "missing",
    );
    // Told its project, a read looks in that folder only: 409 only for that folder itself, and
    // an id the healthy folder does not hold is gone (404), where a read without it cannot tell.
    check_409(
        "missing/read in its project",
        send_json(
            &daemon,
            Method::GET,
            &format!("{ses_uri}?project_id={}", proj_a.id),
            None,
        )
        .await?,
        "missing",
    );
    let hinted = format!("/api/sessions/ses_missing?project_id={}", proj_b.id);
    let (hint_st, _): (_, ApiErrorEnvelope) =
        send_json(&daemon, Method::GET, &hinted, None).await?;
    assert_eq!(hint_st, StatusCode::NOT_FOUND);
    let (unhinted_st, _): (_, ApiErrorEnvelope) =
        send_json(&daemon, Method::GET, "/api/sessions/ses_missing", None).await?;
    assert_eq!(unhinted_st, StatusCode::CONFLICT);
    tokio::fs::rename(tmp.path().join("ws-target-moved"), &proj_a.root_path).await?;
    daemon.state().workspaces.close_all().await;
    let (back_st, back): (_, Session) = send_json(&daemon, Method::GET, &ses_uri, None).await?;
    assert_eq!((back_st, back.id), (StatusCode::OK, ses_a.id.clone()));
    let (gone_st, _): (_, ApiErrorEnvelope) =
        send_json(&daemon, Method::GET, "/api/sessions/ses_missing", None).await?;
    assert_eq!(gone_st, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn folder_scoped_session_launch_validation_and_persistence() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, git_rw_dir, git_rw2_dir, non_git_dir, ro_dir, missing_dir) = (
        tmp.path().join("data"),
        tmp.path().join("git-rw"),
        tmp.path().join("git-rw-2"),
        tmp.path().join("non-git-rw"),
        tmp.path().join("docs-ro"),
        tmp.path().join("missing-dir"),
    );
    init_git_repo(&git_rw_dir, "main").await?;
    init_git_repo(&git_rw2_dir, "develop").await?;
    tokio::fs::create_dir_all(&non_git_dir).await?;
    tokio::fs::create_dir_all(&ro_dir).await?;
    tokio::fs::create_dir_all(&missing_dir).await?;

    let daemon = start_spec003_daemon(&data_dir).await?;
    let (p_st, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "MultiFolder", "description": "", "root_path": git_rw_dir })),
    )
    .await?;
    assert_eq!(p_st, StatusCode::CREATED);

    let root_folder_id = project.linked_folders[0].id.clone();
    // Set default_target_branch on root folder.
    let (upd_st, root_updated): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/folders/{root_folder_id}", project.id),
        Some(json!({
            "path": git_rw_dir, "label": "Project Root", "is_primary_output": true,
            "access": "ReadWrite", "description": "", "default_target_branch": "main"
        })),
    )
    .await?;
    assert_eq!(upd_st, StatusCode::OK);
    assert_eq!(root_updated.default_target_branch.as_deref(), Some("main"));

    let (_, git_rw2): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(json!({
            "path": git_rw2_dir, "label": "Worker Repo", "is_primary_output": false,
            "access": "ReadWrite", "description": "", "default_target_branch": "develop"
        })),
    )
    .await?;
    let (_, non_git): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(json!({
            "path": non_git_dir, "label": "Asset Out", "is_primary_output": false,
            "access": "ReadWrite", "description": ""
        })),
    )
    .await?;
    let (_, docs_ro): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(json!({
            "path": ro_dir, "label": "Ref Docs", "is_primary_output": false,
            "access": "ReadOnly", "description": ""
        })),
    )
    .await?;
    let (_, missing_fld): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(json!({
            "path": missing_dir, "label": "Gone Soon", "is_primary_output": false,
            "access": "ReadWrite", "description": ""
        })),
    )
    .await?;

    // Delete missing_dir on disk -> NotFound blocks session creation with 422.
    tokio::fs::remove_dir_all(&missing_dir).await?;
    let (missing_st, missing_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "flow_id": "tpl_research_report",
            "title": "Blocked Missing",
            "brief": "Should fail",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": missing_fld.id }]
        })),
    )
    .await?;
    assert_eq!(missing_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        missing_err
            .fields
            .iter()
            .any(|f| f.code == "folder_not_found")
    );

    // Unknown folder_id -> 422.
    let (unknown_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "title": "Unknown Folder",
            "brief": "Should fail",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": "fld_not_in_project" }]
        })),
    )
    .await?;
    assert_eq!(unknown_st, StatusCode::UNPROCESSABLE_ENTITY);

    // Remove the missing folder so default folder_bindings omits it.
    let (del_f_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/projects/{}/folders/{}", project.id, missing_fld.id),
        None,
    )
    .await?;
    assert_eq!(del_f_st, StatusCode::NO_CONTENT);

    // Reshape rule: code flow with only non-Git writable folder -> 422; only ReadOnly -> 422.
    for (label, fid) in [("non-git", &non_git.id), ("readonly", &docs_ro.id)] {
        let (st, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project.id,
                "flow_id": "tpl_software_factory",
                "title": format!("Code Blocked {label}"),
                "brief": "Requires RW Git repo",
                "yolo_enabled": false,
                "turns": [],
                "folder_bindings": [{ "folder_id": fid }]
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{label}: {err:?}");
        assert!(
            err.fields
                .iter()
                .any(|f| f.code == "writable_git_folder_required")
        );
    }

    // Non-code flow with non-Git writable folder -> 201, and folderless -> 201.
    let (ng_ok_st, ng_ses): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "flow_id": "tpl_research_report",
            "title": "Non-Git Research",
            "brief": "Allowed",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": non_git.id }]
        })),
    )
    .await?;
    assert_eq!(ng_ok_st, StatusCode::CREATED);
    assert_eq!(
        ng_ses.folder_bindings,
        Some(vec![SessionFolderBinding {
            folder_id: non_git.id.clone(),
            target_branch: None,
            session_branch: None,
        }])
    );

    let (fl_ok_st, fl_ses): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "flow_id": "tpl_research_report",
            "title": "Folderless Research",
            "brief": "Allowed",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": []
        })),
    )
    .await?;
    assert_eq!(fl_ok_st, StatusCode::CREATED);
    assert_eq!(fl_ses.folder_bindings, Some(Vec::new()));

    // Omitting folder_bindings defaults to all project linked folders with default_target_branch
    // and persists rows in session_folders, round-tripping through GET /api/sessions & GET /api/sessions/{id}.
    let (def_st, def_ses): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "flow_id": "tpl_software_factory",
            "title": "Default Scoped Code Session",
            "brief": "Uses project folders",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    assert_eq!(def_st, StatusCode::CREATED);
    let expected_bindings = vec![
        SessionFolderBinding {
            folder_id: root_folder_id.clone(),
            target_branch: Some("main".to_owned()),
            session_branch: None,
        },
        SessionFolderBinding {
            folder_id: git_rw2.id.clone(),
            target_branch: Some("develop".to_owned()),
            session_branch: None,
        },
        SessionFolderBinding {
            folder_id: non_git.id.clone(),
            target_branch: None,
            session_branch: None,
        },
        SessionFolderBinding {
            folder_id: docs_ro.id.clone(),
            target_branch: None,
            session_branch: None,
        },
    ];
    assert_eq!(def_ses.folder_bindings.as_ref(), Some(&expected_bindings));

    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let sf_rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT folder_id, target_branch FROM session_folders WHERE session_id = ?1 ORDER BY rowid ASC",
    )
    .bind(def_ses.id.as_str())
    .fetch_all(store.db().pool())
    .await?;
    assert_eq!(
        sf_rows,
        vec![
            (root_folder_id, Some("main".to_owned())),
            (git_rw2.id, Some("develop".to_owned())),
            (non_git.id, None),
            (docs_ro.id, None),
        ]
    );

    let (get_st, got_ses): (_, Session) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{}", def_ses.id),
        None,
    )
    .await?;
    assert_eq!(get_st, StatusCode::OK);
    // Once its first step starts, a writable Git folder's binding names the session's branch.
    let started = |s: &Session| {
        let mut bindings = s.folder_bindings.clone().unwrap_or_default();
        for b in &mut bindings {
            if b.session_branch
                .take()
                .is_some_and(|n| n != session_branch_name(&s.id))
            {
                b.folder_id.clear();
            }
        }
        bindings
    };
    assert_eq!(started(&got_ses), expected_bindings);

    let (list_st, listed): (_, Vec<Session>) =
        send_json(&daemon, Method::GET, "/api/sessions", None).await?;
    assert_eq!(list_st, StatusCode::OK);
    let listed_def = listed
        .iter()
        .find(|s| s.id == def_ses.id)
        .ok_or("missing default session in list")?;
    assert_eq!(started(listed_def), expected_bindings);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn session_cards_folder_scope_linked_groups_and_copy_to_project() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, repo_a_dir, repo_b_dir, ro_dir) = (
        tmp.path().join("data"),
        tmp.path().join("repo-a"),
        tmp.path().join("repo-b"),
        tmp.path().join("docs-ro"),
    );
    init_git_repo(&repo_a_dir, "main").await?;
    init_git_repo(&repo_b_dir, "main").await?;
    tokio::fs::create_dir_all(&ro_dir).await?;

    let daemon = start_spec003_daemon(&data_dir).await?;
    let (_, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "CardsScope", "description": "", "root_path": repo_a_dir })),
    )
    .await?;
    let fld_a = project.linked_folders[0].id.clone();
    let (_, fld_b): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(json!({
            "path": repo_b_dir, "label": "Repo B", "is_primary_output": false,
            "access": "ReadWrite", "description": ""
        })),
    )
    .await?;
    let (_, fld_ro): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(json!({
            "path": ro_dir, "label": "ReadOnly Docs", "is_primary_output": false,
            "access": "ReadOnly", "description": ""
        })),
    )
    .await?;

    let (ses_st, session): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project.id.clone()),
            flow_id: Some(FlowId::from("tpl_software_factory")),
            project_name: None,
            title: "Card Scope & Copy".to_owned(),
            brief: "Test card folders, groups, and doc copy".to_owned(),
            yolo_enabled: false,
            turns: vec![
                CreateSessionTurnInput {
                    title: "Plan".to_owned(),
                    round: 1,
                    requires: String::new(),
                    output_spec: TurnOutputSpec {
                        requirement: TurnOutputRequirement::Required,
                        expected_kind: Some(OutputKind::Cards),
                        description: "Cards".to_owned(),
                    },
                    human_gate: false,
                    loop_label: None,
                    agent_names: vec!["PM".to_owned()],
                },
                CreateSessionTurnInput {
                    title: "Write Spec".to_owned(),
                    round: 1,
                    requires: String::new(),
                    output_spec: TurnOutputSpec {
                        requirement: TurnOutputRequirement::Required,
                        expected_kind: Some(OutputKind::Text),
                        description: "Markdown doc".to_owned(),
                    },
                    human_gate: false,
                    loop_label: None,
                    agent_names: vec!["Architect".to_owned()],
                },
            ],
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: None,
            spec_id: None,
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: Some(vec![
                SessionFolderBinding {
                    folder_id: fld_a.clone(),
                    target_branch: Some("main".to_owned()),
                    session_branch: None,
                },
                SessionFolderBinding {
                    folder_id: fld_b.id.clone(),
                    target_branch: Some("main".to_owned()),
                    session_branch: None,
                },
                SessionFolderBinding {
                    folder_id: fld_ro.id.clone(),
                    target_branch: None,
                    session_branch: None,
                },
            ]),
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(ses_st, StatusCode::CREATED);

    // 1. Card folder validation: missing folder_id in multi-folder session, ReadOnly, unscoped -> 422.
    for (bad_folder, expected_code) in [
        (None, "ambiguous_card_folder"),
        (Some(fld_ro.id.as_str()), "folder_not_writable"),
        (Some("fld_unscoped"), "folder_out_of_scope"),
    ] {
        let (st, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/sessions/{}/cards", session.id),
            Some(serde_json::to_value(CreateSessionCardRequest {
                code: None,
                title: "Bad Card".to_owned(),
                brief: "Should reject".to_owned(),
                acceptance_criteria: None,
                column: BoardColumn::Backlog,
                group_name: None,
                folder_id: bad_folder.map(str::to_owned),
                group_id: None,
                tags: vec![],
                depends_on_codes: vec![],
                assigned_agent_name: None,
                author_name: None,
                round: None,
                size: None,
                chat_draft: None,
            })?),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.fields.iter().any(|f| f.code == expected_code),
            "{err:?}"
        );
    }

    // Create C-1 in Backlog targeting fld_a, edit folder_id in Backlog -> fld_b, move to InProgress,
    // then changing folder_id out of Backlog is rejected with 422.
    let (c1_st, s_c1): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(serde_json::to_value(CreateSessionCardRequest {
            code: Some("C-1".to_owned()),
            title: "Root Auth Card".to_owned(),
            brief: "Backend auth".to_owned(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: None,
            folder_id: Some(fld_a.clone()),
            group_id: Some("grp_auth".to_owned()),
            tags: vec![],
            depends_on_codes: vec![],
            assigned_agent_name: None,
            author_name: None,
            round: None,
            size: None,
            chat_draft: None,
        })?),
    )
    .await?;
    assert_eq!(c1_st, StatusCode::CREATED);
    let c1_id = s_c1.cards[0].id.clone();

    let (edit_bl_st, s_bl): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{c1_id}", session.id),
        Some(json!({ "folder_id": fld_b.id })),
    )
    .await?;
    assert_eq!(edit_bl_st, StatusCode::OK);
    assert_eq!(s_bl.cards[0].folder_id.as_deref(), Some(fld_b.id.as_str()));

    // Its work takes it to In progress (no route moves a card there).
    let store = daemon.state().workspaces.open(&repo_a_dir).await?;
    support::set_card_column(&store, &session.id, &c1_id, BoardColumn::InProgress).await?;

    let (locked_st, locked_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{c1_id}", session.id),
        Some(json!({ "folder_id": fld_a })),
    )
    .await?;
    assert_eq!(locked_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        locked_err
            .fields
            .iter()
            .any(|f| f.code == "folder_locked_outside_backlog")
    );

    // 2. Multi-root linked-card group -> 422, then valid linked child via sync-cards -> 200.
    let (multi_root_st, multi_root_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(serde_json::to_value(CreateSessionCardRequest {
            code: Some("C-2".to_owned()),
            title: "Independent Root In Same Group".to_owned(),
            brief: "No dep on C-1".to_owned(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: None,
            folder_id: Some(fld_a.clone()),
            group_id: Some("grp_auth".to_owned()),
            tags: vec![],
            depends_on_codes: vec![],
            assigned_agent_name: None,
            author_name: None,
            round: None,
            size: None,
            chat_draft: None,
        })?),
    )
    .await?;
    assert_eq!(multi_root_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        multi_root_err
            .fields
            .iter()
            .any(|f| f.code == "multiple_group_roots")
    );

    let plan_turn_id = session.turns[0].id.clone();
    let (sync_ok_st, s_synced): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/sessions/{}/turns/{plan_turn_id}/sync-cards",
            session.id
        ),
        Some(serde_json::to_value(SyncTurnCardsRequest {
            author_name: "PM".to_owned(),
            cards: vec![flow_contracts::StructuredCardDraft {
                code: Some("C-2".to_owned()),
                title: "UI Auth Card".to_owned(),
                brief: "Depends on C-1".to_owned(),
                acceptance_criteria: None,
                tags: vec![],
                depends_on_codes: vec!["C-1".to_owned()],
                assigned_agent_name: None,
                group_name: None,
                folder_id: Some(fld_a.clone()),
                group_id: Some("grp_auth".to_owned()),
                size: Some(CardSize::M),
                later: None,
            }],
        })?),
    )
    .await?;
    assert_eq!(sync_ok_st, StatusCode::OK);
    assert_eq!(s_synced.cards.len(), 2);

    let (cycle_st, cycle_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{c1_id}", session.id),
        Some(json!({ "depends_on_codes": ["C-2"] })),
    )
    .await?;
    assert_eq!(cycle_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        cycle_err
            .fields
            .iter()
            .any(|f| f.code == "group_dependency_cycle")
    );

    // 3. Copy session docs to project folder + ReadOnly/missing/unsafe rejection.
    let docs_turn_id = session.turns[1].id.clone();
    let (done_turn_st, _): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/turns/{docs_turn_id}", session.id),
        Some(serde_json::to_value(UpdateSessionTurnRequest {
            title: None,
            round: None,
            requires: None,
            output_spec: None,
            human_gate: None,
            loop_label: None,
            status: Some(TurnStatus::Done),
            add_output: Some(TurnOutputRecord {
                id: "out_doc".to_owned(),
                label: "Decision Log".to_owned(),
                kind: OutputKind::Text,
                summary: "Use SQLite WAL and Git worktrees.".to_owned(),
                card_code: None,
                branch_or_path: None,
                status_badge: None,
                asset_hash: None,
                created_at_utc_ms: 1_700_000_001_000,
            }),
            add_conversation: None,
            add_activity: None,
        })?),
    )
    .await?;
    assert_eq!(done_turn_st, StatusCode::OK);

    let session_docs_dir = WorkspacePaths::of(&repo_a_dir)
        .root
        .join("sessions")
        .join(session.id.as_str())
        .join("docs");
    tokio::fs::create_dir_all(&session_docs_dir).await?;
    tokio::fs::write(session_docs_dir.join("plan.md"), "# Session Plan\nBody\n").await?;
    tokio::fs::write(session_docs_dir.join("ignored.md"), "# Excluded\n").await?;

    for (bad_fid, bad_paths, expected_code) in [
        (fld_ro.id.as_str(), None, "folder_not_writable"),
        ("fld_missing", None, "folder_not_found"),
        (
            fld_a.as_str(),
            Some(vec!["../secret.md".to_owned()]),
            "invalid_relative_path",
        ),
    ] {
        let (st, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/sessions/{}/copy-to-project", session.id),
            Some(serde_json::to_value(CopySessionDocsRequest {
                overwrite: None,
                confirm_overwrite: None,
                folder_id: bad_fid.to_owned(),
                relative_paths: bad_paths,
                target_subdir: Some("docs/session".to_owned()),
            })?),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{err:?}");
        assert!(
            err.fields.iter().any(|f| f.code == expected_code),
            "{err:?}"
        );
    }

    let (copy_st, copied): (_, CopySessionDocsResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/copy-to-project", session.id),
        Some(serde_json::to_value(CopySessionDocsRequest {
            overwrite: None,
            confirm_overwrite: None,
            folder_id: fld_b.id.clone(),
            relative_paths: Some(vec!["plan.md".to_owned(), "decision-log.md".to_owned()]),
            target_subdir: Some("docs/session".to_owned()),
        })?),
    )
    .await?;
    assert_eq!(copy_st, StatusCode::OK);
    assert_eq!(copied.folder_id, fld_b.id);
    assert_eq!(
        copied.written_paths,
        vec![
            "docs/session/decision-log.md".to_owned(),
            "docs/session/plan.md".to_owned(),
        ]
    );
    assert_eq!(
        tokio::fs::read_to_string(repo_b_dir.join("docs/session/plan.md")).await?,
        "# Session Plan\nBody\n"
    );
    assert!(
        tokio::fs::read_to_string(repo_b_dir.join("docs/session/decision-log.md"))
            .await?
            .contains("Use SQLite WAL and Git worktrees.")
    );
    assert!(!repo_b_dir.join("docs/session/ignored.md").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn spec_linked_session_materialization_skip_turn_and_revision_lifecycle() -> TestResult {
    let data_dir = TempDir::new()?;
    let workspace_root = TempDir::new()?;
    let project_a_dir = workspace_root.path().join("project-a");
    let project_b_dir = workspace_root.path().join("project-b");
    init_git_repo(&project_a_dir, "main").await?;
    init_git_repo(&project_b_dir, "main").await?;
    let daemon = start_spec003_daemon(data_dir.path()).await?;

    let (st_pa, project_a): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Project Alpha".to_owned(),
            description: String::new(),
            root_path: project_a_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(st_pa, StatusCode::CREATED);

    let (st_pb, project_b): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Project Beta".to_owned(),
            description: String::new(),
            root_path: project_b_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(st_pb, StatusCode::CREATED);

    // 1. Create single-doc Draft spec, multi-doc Draft spec, and Archived spec in Project Alpha.
    let (st_s1, single_spec): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project_a.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Single Doc Spec".to_owned(),
            markdown_body: "# Alpha Spec v1\nSingle document body.\n".to_owned(),
            author_label: None,
            documents: Some(vec![SpecDocument {
                path: "notes/custom-single.md".to_owned(),
                content: "# Alpha Spec v1\nSingle document body.\n".to_owned(),
            }]),
        })?),
    )
    .await?;
    assert_eq!(st_s1, StatusCode::CREATED);
    assert_eq!(single_spec.spec.status, ProjectSpecStatus::Draft);

    let (st_sm, multi_spec): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project_a.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Multi Doc Spec".to_owned(),
            markdown_body: String::new(),
            author_label: None,
            documents: Some(vec![
                SpecDocument {
                    path: "overview.md".to_owned(),
                    content: "# Multi Overview v1\n".to_owned(),
                },
                SpecDocument {
                    path: "api/endpoints.md".to_owned(),
                    content: "# Endpoints v1\n".to_owned(),
                },
            ]),
        })?),
    )
    .await?;
    assert_eq!(st_sm, StatusCode::CREATED);

    let (st_sa, archived_spec): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project_a.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Archived Spec".to_owned(),
            markdown_body: "# Old".to_owned(),
            author_label: None,
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(st_sa, StatusCode::CREATED);
    let (st_arch, _): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/specs/{}", archived_spec.spec.id),
        Some(serde_json::to_value(UpdateProjectSpecRequest {
            title: None,
            status: Some(ProjectSpecStatus::Archived),
            markdown_body: None,
            author_label: None,
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(st_arch, StatusCode::OK);

    // 2. Reject Archived spec (422) and cross-project spec (404).
    // Deliberately use non-"Spec"/non-"PM" names to verify HC1 contract-driven behavior.
    let base_turns = || {
        vec![
            CreateSessionTurnInput {
                title: "Phase Alpha".to_owned(),
                round: 1,
                requires: "Brief".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: Some(OutputKind::Text),
                    description: "Written requirements".to_owned(),
                },
                human_gate: true,
                loop_label: None,
                agent_names: vec!["AuthoringBot".to_owned()],
            },
            CreateSessionTurnInput {
                title: "Phase Beta".to_owned(),
                round: 1,
                requires: "Requirements".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Cards),
                    description: "Work cards".to_owned(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: vec!["OrganizerBot".to_owned()],
            },
            CreateSessionTurnInput {
                title: "Phase Gamma".to_owned(),
                round: 1,
                requires: "Cards".to_owned(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Required,
                    expected_kind: Some(OutputKind::Code),
                    description: "Code changes".to_owned(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: vec!["BuilderBot".to_owned()],
            },
        ]
    };

    let (arch_st, arch_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project_a.id.clone()),
            flow_id: None,
            project_name: None,
            title: "Should Fail Archived".to_owned(),
            brief: "Test".to_owned(),
            yolo_enabled: false,
            turns: base_turns(),
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: None,
            spec_id: Some(archived_spec.spec.id.clone()),
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: None,
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(arch_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        arch_err
            .fields
            .iter()
            .any(|f| f.field == "spec_id" && f.code == "archived_spec"),
        "{arch_err:?}"
    );

    let (cross_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project_b.id.clone()),
            flow_id: None,
            project_name: None,
            title: "Cross Project".to_owned(),
            brief: "Test".to_owned(),
            yolo_enabled: false,
            turns: base_turns(),
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: None,
            spec_id: Some(single_spec.spec.id.clone()),
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: None,
            ..Default::default()
        })?),
    )
    .await?;
    assert!(
        cross_st == StatusCode::NOT_FOUND || cross_st == StatusCode::UNPROCESSABLE_ENTITY,
        "expected 404 or 422, got {cross_st}"
    );

    // 3. Create session linked to single-doc spec (default skip_spec_turn=true):
    //    - transitions Draft -> InProgress
    //    - pins spec_version=1 and returns it on GET /api/sessions & GET /api/sessions/{id}
    //    - marks contract-matched Phase Alpha turn Skipped & advances active_turn_id to Phase Beta
    //    - materializes single-doc to <workspace>/.prometheon/sessions/<id>/docs/product-spec.md
    let (s1_st, ses1): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project_a.id.clone()),
            flow_id: None,
            project_name: None,
            title: "Linked Single Spec".to_owned(),
            brief: "Build from single spec".to_owned(),
            yolo_enabled: false,
            turns: base_turns(),
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: None,
            spec_id: Some(single_spec.spec.id.clone()),
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: None,
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(s1_st, StatusCode::CREATED);
    assert_eq!(ses1.spec_id.as_ref(), Some(&single_spec.spec.id));
    assert_eq!(ses1.spec_version, Some(1));
    assert_eq!(ses1.skip_spec_turn, Some(true));
    assert_eq!(ses1.turns[0].status, TurnStatus::Skipped);
    assert_eq!(ses1.turns[1].status, TurnStatus::Pending);
    assert_eq!(ses1.active_turn_id.as_ref(), Some(&ses1.turns[1].id));

    let (get_spec_st, spec_after_create): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/specs/{}", single_spec.spec.id),
        None,
    )
    .await?;
    assert_eq!(get_spec_st, StatusCode::OK);
    assert_eq!(spec_after_create.spec.status, ProjectSpecStatus::InProgress);

    let (get_ses_st, got_ses1): (_, Session) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{}", ses1.id),
        None,
    )
    .await?;
    assert_eq!(get_ses_st, StatusCode::OK);
    assert_eq!(got_ses1.spec_id.as_ref(), Some(&single_spec.spec.id));
    assert_eq!(got_ses1.spec_version, Some(1));

    let (list_ses_st, listed_ses): (_, Vec<Session>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/sessions?project_id={}", project_a.id),
        None,
    )
    .await?;
    assert_eq!(list_ses_st, StatusCode::OK);
    assert_eq!(listed_ses[0].spec_id.as_ref(), Some(&single_spec.spec.id));
    assert_eq!(listed_ses[0].spec_version, Some(1));

    let ses1_docs_dir = WorkspacePaths::of(&project_a_dir)
        .root
        .join("sessions")
        .join(ses1.id.as_str())
        .join("docs");
    assert_eq!(
        tokio::fs::read_to_string(ses1_docs_dir.join("product-spec.md")).await?,
        "# Alpha Spec v1\nSingle document body.\n"
    );
    assert!(!project_a_dir.join("docs").exists());
    assert!(!data_dir.path().join("sessions").exists());

    // 4. Multi-doc spec session with skip_spec_turn=false keeps Phase Alpha Pending
    //    and materializes all relative doc files under .prometheon/sessions/<id>/docs/.
    let (sm_st, ses_multi): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project_a.id.clone()),
            flow_id: None,
            project_name: None,
            title: "Linked Multi Spec".to_owned(),
            brief: "Build from multi spec".to_owned(),
            yolo_enabled: false,
            turns: base_turns(),
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: None,
            spec_id: Some(multi_spec.spec.id.clone()),
            spec_version: Some(1),
            skip_spec_turn: Some(false),
            skip_optional_steps: None,
            folder_bindings: None,
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(sm_st, StatusCode::CREATED);
    assert_eq!(ses_multi.skip_spec_turn, Some(false));
    assert_eq!(ses_multi.turns[0].status, TurnStatus::Pending);
    assert_eq!(
        ses_multi.active_turn_id.as_ref(),
        Some(&ses_multi.turns[0].id)
    );

    let ses_multi_docs_dir = WorkspacePaths::of(&project_a_dir)
        .root
        .join("sessions")
        .join(ses_multi.id.as_str())
        .join("docs");
    assert_eq!(
        tokio::fs::read_to_string(ses_multi_docs_dir.join("overview.md")).await?,
        "# Multi Overview v1\n"
    );
    assert_eq!(
        tokio::fs::read_to_string(ses_multi_docs_dir.join("api/endpoints.md")).await?,
        "# Endpoints v1\n"
    );
    assert!(!project_a_dir.join("docs").exists());

    // 5. Revise validation guards: unlinked session -> 422, path traversal & secret -> 422.
    let (unlinked_st, unlinked_ses): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project_a.id.clone()),
            flow_id: None,
            project_name: None,
            title: "Unlinked".to_owned(),
            brief: "No spec".to_owned(),
            yolo_enabled: false,
            turns: base_turns(),
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: None,
            spec_id: None,
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: None,
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(unlinked_st, StatusCode::CREATED);

    let (rev_unlinked_st, rev_unlinked_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/spec/revise", unlinked_ses.id),
        Some(serde_json::to_value(ReviseSessionSpecRequest {
            note: Some("Should reject".to_owned()),
            ..ReviseSessionSpecRequest::default()
        })?),
    )
    .await?;
    assert_eq!(rev_unlinked_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        rev_unlinked_err
            .fields
            .iter()
            .any(|f| f.code == "unlinked_spec"),
        "{rev_unlinked_err:?}"
    );

    let (trav_st, trav_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/spec/revise", ses1.id),
        Some(serde_json::to_value(ReviseSessionSpecRequest {
            documents: Some(vec![SpecDocument {
                path: "../outside.md".to_owned(),
                content: "sk-ant-api03-secretvalue1234567890abcdef".to_owned(),
            }]),
            ..ReviseSessionSpecRequest::default()
        })?),
    )
    .await?;
    assert_eq!(trav_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        trav_err
            .fields
            .iter()
            .any(|f| f.code == "invalid_relative_path"),
        "{trav_err:?}"
    );
    assert!(
        trav_err.fields.iter().any(|f| f.code == "forbidden_secret"),
        "{trav_err:?}"
    );

    // 6. Seed cards on ses1: manual Backlog card, generated InProgress card, and generated unstarted Backlog card.
    let (c_man_st, ses1): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", ses1.id),
        Some(serde_json::to_value(CreateSessionCardRequest {
            code: Some("C-1".to_owned()),
            title: "Manual Backlog".to_owned(),
            brief: "Created by user".to_owned(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: vec![],
            depends_on_codes: vec![],
            assigned_agent_name: None,
            author_name: Some("User".to_owned()),
            round: None,
            size: None,
            chat_draft: None,
        })?),
    )
    .await?;
    assert_eq!(c_man_st, StatusCode::CREATED);
    let manual_card_id = ses1.cards[0].id.clone();

    let (c_sync_st, ses1): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/sessions/{}/turns/{}/sync-cards",
            ses1.id, ses1.turns[1].id
        ),
        Some(serde_json::to_value(SyncTurnCardsRequest {
            author_name: "OrganizerBot".to_owned(),
            cards: vec![
                flow_contracts::StructuredCardDraft {
                    code: Some("C-2".to_owned()),
                    title: "Started Generated Card".to_owned(),
                    brief: "In progress".to_owned(),
                    acceptance_criteria: None,
                    tags: vec![],
                    depends_on_codes: vec![],
                    assigned_agent_name: None,
                    group_name: None,
                    folder_id: None,
                    group_id: None,
                    size: Some(CardSize::M),
                    later: None,
                },
                flow_contracts::StructuredCardDraft {
                    code: Some("C-3".to_owned()),
                    title: "Unstarted Generated Card".to_owned(),
                    brief: "Replaceable".to_owned(),
                    acceptance_criteria: None,
                    tags: vec![],
                    depends_on_codes: vec![],
                    assigned_agent_name: None,
                    group_name: None,
                    folder_id: None,
                    group_id: None,
                    size: Some(CardSize::S),
                    later: None,
                },
            ],
        })?),
    )
    .await?;
    assert_eq!(c_sync_st, StatusCode::OK);
    let started_card_id = ses1.cards[1].id.clone();
    let unstarted_card_id = ses1.cards[2].id.clone();

    // Its work started the generated card (no route moves a card).
    let store = daemon.state().workspaces.open(&project_a_dir).await?;
    support::set_card_column(&store, &ses1.id, &started_card_id, BoardColumn::InProgress).await?;

    // 7. POST /api/sessions/{id}/spec/revise:
    //    - creates v2 on the spec,
    //    - records note in contract-matched spec turn conversation,
    //    - updates .prometheon/sessions/<id>/docs/product-spec.md,
    //    - preserves manual + started cards and replaces unstarted generated Backlog card.
    let (rev_st, revised): (_, ReviseSessionSpecResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/spec/revise", ses1.id),
        Some(serde_json::to_value(ReviseSessionSpecRequest {
            markdown_body: Some("# Alpha Spec v2\nRevised requirements.\n".to_owned()),
            reset_cards: Some(true),
            note: Some("Add rate limiting to login endpoint".to_owned()),
            ..ReviseSessionSpecRequest::default()
        })?),
    )
    .await?;
    assert_eq!(rev_st, StatusCode::OK);
    assert_eq!(revised.spec_version, Some(2));
    assert_eq!(revised.session.spec_version, Some(2));
    assert_eq!(revised.reset_turn_id.as_ref(), Some(&ses1.turns[0].id));
    assert_eq!(revised.replaced_card_ids, vec![unstarted_card_id.clone()]);
    assert_eq!(
        revised.preserved_card_ids,
        vec![manual_card_id.clone(), started_card_id.clone()]
    );
    assert_eq!(revised.session.cards.len(), 2);
    assert!(
        revised.session.cards.iter().any(|c| c.id == manual_card_id)
            && revised
                .session
                .cards
                .iter()
                .any(|c| c.id == started_card_id)
    );
    assert_eq!(
        revised.session.turns[0]
            .conversation
            .last()
            .map(|c| c.text.as_str()),
        Some("Add rate limiting to login endpoint")
    );
    assert_eq!(
        tokio::fs::read_to_string(ses1_docs_dir.join("product-spec.md")).await?,
        "# Alpha Spec v2\nRevised requirements.\n"
    );

    let (spec_v2_st, spec_v2): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/specs/{}", single_spec.spec.id),
        None,
    )
    .await?;
    assert_eq!(spec_v2_st, StatusCode::OK);
    assert_eq!(spec_v2.spec.current_version, 2);
    assert_eq!(spec_v2.versions.len(), 2);
    assert!(!project_a_dir.join("docs").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn session_folder_validation_handles_unborn_reftable_detached_app_branches_and_moved_store()
-> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_spec003_daemon(&tmp.path().join("data")).await?;

    // 1. Unborn Git repo (0 commits): target_branch: null succeeds, explicit target_branch yields
    //    actionable `unborn_head` error instead of misleading `unknown_target_branch`.
    let unborn_dir = tmp.path().join("unborn-repo");
    tokio::fs::create_dir_all(&unborn_dir).await?;
    run_git(&unborn_dir, &["init", "-b", "main"]).await?;
    let (st, unborn_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "Unborn",
            "description": "",
            "root_path": unborn_dir
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let unborn_fid = unborn_project.linked_folders[0].id.clone();

    let (ok_st, unborn_ses): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": unborn_project.id,
            "title": "Unborn Null Target",
            "brief": "Allow unset target branch",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": unborn_fid, "target_branch": null }]
        })),
    )
    .await?;
    assert_eq!(ok_st, StatusCode::CREATED);
    assert_eq!(
        unborn_ses.folder_bindings,
        Some(vec![SessionFolderBinding {
            folder_id: unborn_fid.clone(),
            target_branch: None,
            session_branch: None,
        }])
    );

    let (err_st, unborn_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": unborn_project.id,
            "title": "Unborn Explicit Target",
            "brief": "Should explain no commits yet",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": unborn_fid, "target_branch": "main" }]
        })),
    )
    .await?;
    assert_eq!(err_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(unborn_err.fields.len(), 1);
    assert_eq!(unborn_err.fields[0].code, "unborn_head");
    assert!(
        unborn_err.fields[0].message.contains("no commits yet"),
        "expected actionable unborn_head message, got: {}",
        unborn_err.fields[0].message
    );

    let (ftb_err_st, unborn_ftb_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": unborn_project.id,
            "title": "Unborn Folder Target Map",
            "brief": "folder_target_branches should also report unborn_head",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": unborn_fid, "target_branch": null }],
            "folder_target_branches": { unborn_fid.clone(): "main" }
        })),
    )
    .await?;
    assert_eq!(ftb_err_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(unborn_ftb_err.fields.len(), 1);
    assert_eq!(unborn_ftb_err.fields[0].code, "unborn_head");

    // 2. Repo with `prometheon/*` branch checked out, then detached HEAD:
    //    GET /api/folders/{id}/branches excludes `prometheon/*`, and POST /api/sessions with
    //    `target_branch: null` succeeds in both states.
    let app_branch_dir = tmp.path().join("app-branch-repo");
    init_git_repo(&app_branch_dir, "main").await?;
    run_git(
        &app_branch_dir,
        &["checkout", "-b", "prometheon/session-demo"],
    )
    .await?;
    let (st, app_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "AppBranch",
            "description": "",
            "root_path": app_branch_dir
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let app_fid = app_project.linked_folders[0].id.clone();

    let (br_st, branches): (_, Vec<String>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/folders/{app_fid}/branches"),
        None,
    )
    .await?;
    assert_eq!(br_st, StatusCode::OK);
    assert_eq!(branches, vec!["main".to_owned()]);

    let (st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": app_project.id,
            "title": "App Branch Null Target",
            "brief": "Allow unset target branch",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": app_fid, "target_branch": null }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    run_git(&app_branch_dir, &["checkout", "--detach", "HEAD"]).await?;
    assert_eq!(flow_daemon::detect_git_branch(&app_branch_dir).await, None);
    let (st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": app_project.id,
            "title": "Detached Head Null Target",
            "brief": "Allow unset target branch on detached HEAD",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": app_fid, "target_branch": null }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    // 3. Reftable Git repo: POST /api/sessions with `target_branch: "main"` succeeds (201).
    let reftable_dir = tmp.path().join("reftable-repo");
    tokio::fs::create_dir_all(&reftable_dir).await?;
    let mut rt_init = Command::new("git");
    rt_init
        .arg("-C")
        .arg(&reftable_dir)
        .args(["init", "--ref-format=reftable", "-b", "main"])
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        rt_init.env_remove(key);
    }
    if rt_init.output().await?.status.success() {
        tokio::fs::write(reftable_dir.join("README.md"), "# Reftable\n").await?;
        run_git(&reftable_dir, &["add", "-A"]).await?;
        run_git(
            &reftable_dir,
            &[
                "-c",
                "user.name=Prometheon Test",
                "-c",
                "user.email=test@prometheon.local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "-m",
                "init",
            ],
        )
        .await?;
        let (st, rt_project): (_, Project) = send_json(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(json!({
                "name": "Reftable",
                "description": "",
                "root_path": reftable_dir
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let rt_fid = rt_project.linked_folders[0].id.clone();

        let (st, rt_ses): (_, Session) = send_json(
            &daemon,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": rt_project.id,
                "title": "Reftable Main Target",
                "brief": "Validate main branch on reftable repo",
                "yolo_enabled": false,
                "turns": [],
                "folder_bindings": [{ "folder_id": rt_fid, "target_branch": "main" }]
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            rt_ses.folder_bindings,
            Some(vec![SessionFolderBinding {
                folder_id: rt_fid.clone(),
                target_branch: Some("main".to_owned()),
                session_branch: None,
            }])
        );

        let (st, rt_null_ses): (_, Session) = send_json(
            &daemon,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": rt_project.id,
                "title": "Reftable Null Target",
                "brief": "Allow unset target branch on reftable repo",
                "yolo_enabled": false,
                "turns": [],
                "folder_bindings": [{ "folder_id": rt_fid, "target_branch": null }]
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            rt_null_ses.folder_bindings,
            Some(vec![SessionFolderBinding {
                folder_id: rt_fid,
                target_branch: None,
                session_branch: None,
            }])
        );
    }

    // 4. Moved folder with pre-existing `.prometheon/store.db`: POST /api/projects reconciles
    //    the stale primary linked folder path so POST /api/sessions succeeds (201).
    let old_dir = tmp.path().join("moved-origin");
    let new_dir = tmp.path().join("moved-dest");
    init_git_repo(&old_dir, "main").await?;
    let (st, orig_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "MovedOrigin",
            "description": "",
            "root_path": old_dir
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let (del_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/projects/{}", orig_project.id),
        None,
    )
    .await?;
    assert_eq!(del_st, StatusCode::NO_CONTENT);

    tokio::fs::rename(&old_dir, &new_dir).await?;
    let canonical_new = tokio::fs::canonicalize(&new_dir).await?;
    let (st, moved_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "MovedDest",
            "description": "",
            "root_path": new_dir
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(moved_project.linked_folders[0].path, canonical_new);
    assert_eq!(
        moved_project.linked_folders[0].link_status,
        Some(FolderLinkStatus::Ready)
    );
    let moved_fid = moved_project.linked_folders[0].id.clone();

    let (st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": moved_project.id,
            "title": "Moved Project Default Bindings",
            "brief": "Should not fail with folder_not_found",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": moved_project.id,
            "title": "Moved Project Explicit Target",
            "brief": "Should resolve main at moved canonical path",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": moved_fid, "target_branch": "main" }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    // 5. Copied folder with pre-existing `.prometheon/store.db` while the original still exists:
    //    POST /api/projects reconciles primary linked folder path to the copy's canonical path.
    let copy_src = tmp.path().join("copy-origin");
    let copy_dir = tmp.path().join("copied-dest");
    init_git_repo(&copy_src, "main").await?;
    let (st, src_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "CopyOrigin",
            "description": "",
            "root_path": copy_src
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let (del_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/projects/{}", src_project.id),
        None,
    )
    .await?;
    assert_eq!(del_st, StatusCode::NO_CONTENT);

    init_git_repo(&copy_dir, "main").await?;
    tokio::fs::create_dir_all(copy_dir.join(".prometheon")).await?;
    tokio::fs::copy(
        copy_src.join(".prometheon/store.db"),
        copy_dir.join(".prometheon/store.db"),
    )
    .await?;
    let canonical_copy = tokio::fs::canonicalize(&copy_dir).await?;
    let (st, copied_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "CopiedDest",
            "description": "",
            "root_path": copy_dir
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(copied_project.linked_folders[0].path, canonical_copy);
    assert_eq!(
        copied_project.linked_folders[0].link_status,
        Some(FolderLinkStatus::Ready)
    );
    let copied_fid = copied_project.linked_folders[0].id.clone();

    let (st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": copied_project.id,
            "title": "Copied Project Explicit Target",
            "brief": "Should resolve main at copied canonical path",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": copied_fid, "target_branch": "main" }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn auto_git_init_on_mkdir_and_create_project_handles_empty_unborn_nested_and_no_identity()
-> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_spec003_daemon(&tmp.path().join("data-with-id")).await?;

    // 1. POST /api/fs/mkdir with `init_git: true` initializes a valid Git repo on `main`
    //    with an initial commit and `.prometheon/` excluded; omitted `init_git` stays plain.
    let parent = tmp.path().join("projects-root");
    tokio::fs::create_dir_all(&parent).await?;

    let (st, plain_browse): (_, BrowseDirectoryResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/mkdir",
        Some(serde_json::to_value(CreateDirectoryRequest {
            parent_path: parent.clone(),
            name: "plain-dir".to_owned(),
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(plain_browse.git_branch, None);
    assert!(!parent.join("plain-dir/.git").exists());

    let (st, git_browse): (_, BrowseDirectoryResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/mkdir",
        Some(serde_json::to_value(CreateDirectoryRequest {
            parent_path: parent.clone(),
            name: "fresh-app".to_owned(),
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(git_browse.git_branch.as_deref(), Some("main"));
    let fresh_app = parent.join("fresh-app");
    assert!(fresh_app.join(".git").is_dir());
    assert!(!fresh_app.join(".gitignore").exists());
    assert_eq!(
        flow_daemon::folder_probe::list_branches_for_write(&fresh_app).await,
        vec!["main"]
    );
    assert!(!flow_daemon::folder_probe::is_unborn_git_head_for_write(&fresh_app).await);

    // 2. POST /api/fs/mkdir with `init_git: true` INSIDE an existing Git repo never nests `.git`.
    let (st, nested_browse): (_, BrowseDirectoryResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/mkdir",
        Some(serde_json::to_value(CreateDirectoryRequest {
            parent_path: fresh_app.clone(),
            name: "nested-sub".to_owned(),
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(nested_browse.git_branch.as_deref(), Some("main"));
    assert!(!fresh_app.join("nested-sub/.git").exists());

    // 3. POST /api/projects with `init_git: true` on an empty folder (e.g. native OS "New Folder")
    //    initializes Git on `main` with an initial commit so sessions work immediately.
    let empty_proj_dir = tmp.path().join("native-new-folder");
    tokio::fs::create_dir_all(&empty_proj_dir).await?;
    let (st, empty_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Native New".to_owned(),
            description: String::new(),
            root_path: empty_proj_dir.clone(),
            asset_output_subdir: None,
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let empty_root = &empty_project.linked_folders[0];
    assert_eq!(empty_root.is_git_repo, Some(true));
    assert_eq!(empty_root.git_branch.as_deref(), Some("main"));
    assert_eq!(empty_root.link_status, Some(FolderLinkStatus::Ready));
    assert!(empty_proj_dir.join(".git").is_dir());
    assert!(!empty_proj_dir.join(".gitignore").exists());

    let (ses_st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": empty_project.id,
            "title": "Immediate Main Session",
            "brief": "Worktrees ready right away",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": empty_root.id, "target_branch": "main" }]
        })),
    )
    .await?;
    assert_eq!(ses_st, StatusCode::CREATED);

    // 4. POST /api/projects with `init_git: true` on an unborn Git repo seeds an empty initial
    //    commit without staging/committing working-tree or staged files.
    let unborn_dir = tmp.path().join("unborn-opt-in");
    tokio::fs::create_dir_all(&unborn_dir).await?;
    run_git(&unborn_dir, &["init", "-b", "main"]).await?;
    tokio::fs::write(unborn_dir.join("draft.txt"), "untracked\n").await?;
    tokio::fs::write(unborn_dir.join("staged.txt"), "staged\n").await?;
    run_git(&unborn_dir, &["add", "staged.txt"]).await?;
    let (st, unborn_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Unborn Seeded".to_owned(),
            description: String::new(),
            root_path: unborn_dir.clone(),
            asset_output_subdir: None,
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let unborn_root = &unborn_project.linked_folders[0];
    assert_eq!(unborn_root.is_git_repo, Some(true));
    assert_eq!(unborn_root.git_branch.as_deref(), Some("main"));
    assert_eq!(unborn_root.link_status, Some(FolderLinkStatus::Ready));
    assert!(!flow_daemon::folder_probe::is_unborn_git_head_for_write(&unborn_dir).await);

    let (ses_st, _): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": unborn_project.id,
            "title": "Seeded Unborn Session",
            "brief": "Now has main branch",
            "yolo_enabled": false,
            "turns": [],
            "folder_bindings": [{ "folder_id": unborn_root.id, "target_branch": "main" }]
        })),
    )
    .await?;
    assert_eq!(ses_st, StatusCode::CREATED);

    // 5. POST /api/projects with `init_git: true` on a subfolder inside an existing Git repo
    //    never nests `.git`, and on a non-empty non-Git folder leaves it untouched as NonGit.
    let nested_proj_dir = fresh_app.join("nested-sub");
    let (st, nested_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Nested Sub".to_owned(),
            description: String::new(),
            root_path: nested_proj_dir.clone(),
            asset_output_subdir: None,
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert!(!nested_proj_dir.join(".git").exists());
    assert_eq!(nested_project.linked_folders[0].is_git_repo, Some(true));

    let non_empty_dir = tmp.path().join("existing-assets");
    tokio::fs::create_dir_all(&non_empty_dir).await?;
    tokio::fs::write(non_empty_dir.join("notes.txt"), "keep\n").await?;
    let (st, non_empty_project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Existing Assets".to_owned(),
            description: String::new(),
            root_path: non_empty_dir.clone(),
            asset_output_subdir: None,
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert!(!non_empty_dir.join(".git").exists());
    assert_eq!(non_empty_project.linked_folders[0].is_git_repo, Some(false));
    assert_eq!(
        non_empty_project.linked_folders[0].link_status,
        Some(FolderLinkStatus::NonGit)
    );

    daemon.shutdown().await;

    // 6. Missing Git identity (D-069): both mkdir(init_git: true) and projects(init_git: true)
    //    gracefully fall back to 201 without creating a broken `.git` or mutating an unborn repo.
    let empty_gitconfig = tmp.path().join("empty-gitconfig");
    tokio::fs::write(&empty_gitconfig, "").await?;
    let no_id_daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: tmp.path().join("data-no-id"),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: Some(empty_gitconfig),
        }),
        Arc::new(StubCliProviderDetector),
    )
    .await?;

    let no_id_parent = tmp.path().join("no-id-root");
    tokio::fs::create_dir_all(&no_id_parent).await?;
    let (st, no_id_browse): (_, BrowseDirectoryResponse) = send_json(
        &no_id_daemon,
        Method::POST,
        "/api/fs/mkdir",
        Some(serde_json::to_value(CreateDirectoryRequest {
            parent_path: no_id_parent.clone(),
            name: "graceful-dir".to_owned(),
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(no_id_browse.git_branch, None);
    assert!(!no_id_parent.join("graceful-dir/.git").exists());

    let (st, no_id_project): (_, Project) = send_json(
        &no_id_daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "No Identity Project".to_owned(),
            description: String::new(),
            root_path: no_id_parent.join("graceful-dir"),
            asset_output_subdir: None,
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert!(!no_id_parent.join("graceful-dir/.git").exists());
    assert_eq!(no_id_project.linked_folders[0].is_git_repo, Some(false));
    assert_eq!(
        no_id_project.linked_folders[0].link_status,
        Some(FolderLinkStatus::NonGit)
    );

    let no_id_unborn = tmp.path().join("no-id-unborn");
    tokio::fs::create_dir_all(&no_id_unborn).await?;
    run_git(&no_id_unborn, &["init", "-b", "main"]).await?;
    let (st, _): (_, Project) = send_json(
        &no_id_daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "No Identity Unborn".to_owned(),
            description: String::new(),
            root_path: no_id_unborn.clone(),
            asset_output_subdir: None,
            init_git: Some(true),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert!(flow_daemon::folder_probe::is_unborn_git_head_for_write(&no_id_unborn).await);

    no_id_daemon.shutdown().await;
    Ok(())
}
