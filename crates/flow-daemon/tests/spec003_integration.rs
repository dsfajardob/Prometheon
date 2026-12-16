#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
    AttentionItem, AttentionKind, BoardColumn, BrowseDirectoryResponse, CardSize,
    CheckDirectoryRequest, CheckDirectoryResponse, CliProviderDetector, CreateAgentProfileRequest,
    CreateDirectoryRequest, CreateProjectRequest, CreateSessionCardRequest, CreateSessionRequest,
    CreateSessionTurnInput, EffortId, HarnessDetection, HarnessId, HarnessRegistry,
    InvocationBudgets, LoginState, OutputContract, OutputKind, PlanQuotaWindow, Project,
    ProjectSpecDetail, Session, SessionStatus, ToolPermissions, TurnConversationItem,
    TurnOutputRecord, TurnOutputRequirement, TurnOutputSpec, TurnStatus, UpdateAgentProfileRequest,
    UpdateSessionCardRequest, UpdateSessionRequest, UpdateSessionTurnRequest, WorkspacePaths,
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
            })
            .collect()
    }
}

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}

async fn start_spec003_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let daemon = start_daemon_with_detector(
        DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            max_concurrency: 4,
            static_dir: None,
            allowed_origins: Vec::new(),
        },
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
        brain_write: true,
        stop_on_repeat: true,
        fallback_models: vec!["claude-haiku-5-5".to_owned()],
        fallback_when_judging: false,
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
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: vec!["claude-opus-4-6".to_owned()],
        fallback_when_judging: true,
        quota_windows: vec![],
        backing_kind: None,
        harness_class: None,
        config_file_path: None,
        capabilities: None,
        context_mode: None,
        env_names: None,
        sort_index: None,
        avatar_file: None,
    };

    let update_req = UpdateAgentProfileRequest {
        name: created.name.clone(),
        role: "Lead QA".to_owned(),
        avatar_cas_hash: None,
        runtime: created.runtime.clone(),
        output_contract: created.output_contract.clone(),
        budgets: created.budgets.clone(),
        ui_meta: Some(updated_meta.clone()),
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

    let (att_status, attention_items): (_, Vec<AttentionItem>) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    assert_eq!(att_status, StatusCode::OK);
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

    // 5. Add a Blocked card -> generates code "C-1", triggers NeedsYou & BlockedCard attention.
    let (card_status, s_with_card): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(serde_json::to_value(CreateSessionCardRequest {
            code: None,
            title: "Verify Windows job object".to_owned(),
            brief: "Needs Windows runner check".to_owned(),
            acceptance_criteria: None,
            column: BoardColumn::Blocked,
            group_name: Some("Platform".to_owned()),
            folder_id: None,
            group_id: None,
            tags: vec!["windows".to_owned()],
            depends_on_codes: vec![],
            assigned_agent_name: Some("Coder".to_owned()),
            author_name: None,
            round: None,
            size: Some(CardSize::S),
        })?),
    )
    .await?;
    assert_eq!(card_status, StatusCode::CREATED);
    assert_eq!(s_with_card.cards.len(), 1);
    assert_eq!(s_with_card.cards[0].code, "C-1");
    assert_eq!(s_with_card.status, SessionStatus::NeedsYou);

    let card_id = s_with_card.cards[0].id.clone();

    let (_, attention_card): (_, Vec<AttentionItem>) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    assert_eq!(attention_card.len(), 1);
    assert_eq!(attention_card[0].kind, AttentionKind::BlockedCard);
    assert_eq!(attention_card[0].action_label, "Inspect");
    assert_eq!(attention_card[0].card_code.as_deref(), Some("C-1"));

    // Move card to Done -> clears attention and restores SessionStatus::Completed.
    let (move_status, s_resolved): (_, Session) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}/cards/{}", session.id, card_id),
        Some(serde_json::to_value(UpdateSessionCardRequest {
            title: None,
            brief: None,
            acceptance_criteria: None,
            column: Some(BoardColumn::Done),
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: None,
            depends_on_codes: None,
            assigned_agent_name: None,
            size: None,
        })?),
    )
    .await?;
    assert_eq!(move_status, StatusCode::OK);
    assert_eq!(s_resolved.status, SessionStatus::Completed);

    let (_, attention_cleared): (_, Vec<AttentionItem>) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
    assert!(attention_cleared.is_empty());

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
        })?),
    )
    .await?;
    assert_eq!(patch_session_status, StatusCode::OK);
    assert_eq!(s_patched.title, "Shipped SPEC-003 Backend");
    assert!(s_patched.yolo_enabled);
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
    let (a_st, merged_a): (_, Vec<AttentionItem>) =
        send_json(&daemon, Method::GET, "/api/attention", None).await?;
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
    let (a_st, part_a): (_, Vec<AttentionItem>) =
        send_json(&restarted, Method::GET, "/api/attention", None).await?;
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
    let (_, rebuilt_a): (_, Vec<AttentionItem>) =
        send_json(&fresh, Method::GET, "/api/attention", None).await?;
    assert_eq!((rebuilt_s.len(), rebuilt_a.len()), (2, 2));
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

    // 3. Missing folder.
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

    daemon.shutdown().await;
    Ok(())
}
