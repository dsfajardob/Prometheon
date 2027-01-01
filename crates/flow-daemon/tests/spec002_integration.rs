#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentOverride, AgentProfile, AgentRuntimeConfig, ApiErrorEnvelope, BoardColumn, CardId,
    CardSize, CommitAuthorMode, CopySpecToProjectRequest, CopySpecToProjectResponse,
    CreateAgentProfileRequest, CreateProjectRequest, CreateProjectSpecRequest,
    CreateSessionRequest, DEFAULT_CORE_INSTRUCTION, DeliveryPolicy, DiffFileStatus,
    DisabledNodeRef, EffortId, FlowEdge, FlowGraph, FlowId, FlowNode, FlowTemplate,
    FolderAccessMode, FolderLinkStatus, FolderPreflightReport, FolderPreflightStatus,
    GitInitPreview, HarnessId, HarnessOverview, ImportProjectSpecRequest, InvocationBudgets,
    LinkedFolder, LinkedFolderInput, NodeId, NodeKind, NodePosition, NodeRunStatus, OutputContract,
    OutputKind, Project, ProjectAgentOverride, ProjectFlowView, ProjectId, ProjectSettings,
    ProjectSettingsFile, ProjectSpecDetail, ProjectSpecStatus, ProjectSpecSummary,
    RunDetailsResponse, RunProjectFlowRequest, RunStatus, Session, SessionCard, SessionId,
    SessionStatus, SpecDocument, SpecProgressReport, SpecVersionDiff, StartRunResponse,
    ToolPermissions, UpdateAgentProfileRequest, UpdateFlowBindingRequest, UpdateProjectRequest,
    UpdateProjectSpecRequest, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_harnesses::HostCliProviderDetector;
use serde::de::DeserializeOwned;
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

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}

fn fake_cli_provider_script() -> TestResult<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script = manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs");
    Ok(std::fs::canonicalize(script)?)
}

fn install_fake_cli_shim(
    bin_dir: &Path,
    binary_name: &str,
    extra_args: &[&str],
) -> TestResult<PathBuf> {
    let fixture = fake_cli_provider_script()?;
    let fixture_str = fixture.to_string_lossy();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let shim_path = bin_dir.join(binary_name);
        let quoted_extra = extra_args
            .iter()
            .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        let script = if quoted_extra.is_empty() {
            format!(
                "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{binary_name}' \"$@\"\n"
            )
        } else {
            format!(
                "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{binary_name}' {quoted_extra} \"$@\"\n"
            )
        };
        std::fs::write(&shim_path, script)?;
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
        Ok(shim_path)
    }

    #[cfg(windows)]
    {
        let shim_path = bin_dir.join(format!("{binary_name}.cmd"));
        let joined_extra = extra_args.join(" ");
        let script = if joined_extra.is_empty() {
            format!("@node \"{fixture_str}\" --provider {binary_name} %*\r\n")
        } else {
            format!("@node \"{fixture_str}\" --provider {binary_name} {joined_extra} %*\r\n")
        };
        std::fs::write(&shim_path, script)?;
        Ok(shim_path)
    }
}

async fn start_spec002_daemon(data_dir: &Path, bin_dir: &Path) -> TestResult<RunningDaemon> {
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin_dir.to_path_buf()]),
        Duration::from_millis(1_500),
    ));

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
        detector,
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

async fn run_git_stdout(cwd: &Path, args: &[&str]) -> TestResult<String> {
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
    Ok(String::from_utf8(output.stdout)?)
}

async fn run_git(cwd: &Path, args: &[&str]) -> TestResult {
    run_git_stdout(cwd, args).await.map(|_| ())
}

async fn init_git_repo(dir: &Path, branch: &str) -> TestResult {
    tokio::fs::create_dir_all(dir).await?;
    run_git(dir, &["init"]).await?;
    run_git(dir, &["checkout", "-B", branch]).await?;
    tokio::fs::write(dir.join("README.md"), "# Spec 002 Repo\n").await?;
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

fn dir_entry_names(dir: &Path) -> TestResult<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

fn default_tools() -> ToolPermissions {
    ToolPermissions {
        read: true,
        edit: true,
        shell: true,
        web: false,
        library_item_ids: Vec::new(),
    }
}

struct AgentDraft<'a> {
    project_id: Option<ProjectId>,
    name: &'a str,
    role: &'a str,
    provider: &'a str,
    model: &'a str,
    effort: Option<&'a str>,
    system_prompt: &'a str,
    main_prompt: &'a str,
    output_contract: OutputContract,
}

impl AgentDraft<'_> {
    fn into_request(self) -> CreateAgentProfileRequest {
        CreateAgentProfileRequest {
            project_id: self.project_id,
            name: self.name.to_owned(),
            role: self.role.to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new(self.provider),
                model: self.model.to_owned(),
                effort: self.effort.map(EffortId::new),
                system_prompt: self.system_prompt.to_owned(),
                main_prompt: self.main_prompt.to_owned(),
                tools: default_tools(),
                asset_worker: None,
            },
            output_contract: self.output_contract,
            budgets: InvocationBudgets {
                timeout_secs: nz(300),
                max_turns: Some(nz(6)),
                max_consults: Some(2),
            },
            ui_meta: None,
            loop_guard: None,
        }
    }
}

async fn poll_run_until_terminal(
    daemon: &RunningDaemon,
    run_id: &str,
    timeout: Duration,
) -> TestResult<RunDetailsResponse> {
    let started = Instant::now();
    loop {
        let (status, details): (StatusCode, RunDetailsResponse) =
            send_json(daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
        assert_eq!(status, StatusCode::OK);
        match details.summary.status {
            RunStatus::Succeeded
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::Interrupted => return Ok(details),
            RunStatus::Queued | RunStatus::Running => {
                if started.elapsed() > timeout {
                    return Err(format!(
                        "timed out waiting for run '{run_id}' to finish (last status: {:?})",
                        details.summary.status
                    )
                    .into());
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        }
    }
}

#[tokio::test]
async fn ac1_folder_backed_project_git_non_git_readonly_guard_and_clean_delete() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    tokio::fs::create_dir_all(&bin_dir).await?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    // 1. Writable Git repo project
    let git_dir = tmp.path().join("git-project");
    init_git_repo(&git_dir, "feat/ac1-branch").await?;

    let (status, git_project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Git Workspace".to_owned(),
            description: "Backed by a git repo".to_owned(),
            root_path: git_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    assert_eq!(status, StatusCode::CREATED);
    assert!(git_project.id.as_str().starts_with("prj_"));
    assert_eq!(
        git_project.root_path,
        tokio::fs::canonicalize(&git_dir).await?
    );
    assert_eq!(git_project.asset_output_subdir, ".");
    assert_eq!(git_project.core_instruction, DEFAULT_CORE_INSTRUCTION);
    assert!(git_project.core_instruction.contains("## Global rules"));
    assert!(
        git_project
            .core_instruction
            .contains("## Architecture guidelines")
    );
    assert!(
        git_project
            .core_instruction
            .contains("## Working with the folders")
    );
    assert_eq!(git_project.linked_folders.len(), 1);
    let primary = git_project
        .linked_folders
        .first()
        .ok_or("expected primary linked folder")?;
    assert!(primary.is_primary_output);
    assert_eq!(primary.access, FolderAccessMode::ReadWrite);
    assert!(primary.is_writable_on_disk);
    assert_eq!(primary.label, "Project Root");
    assert_eq!(primary.git_branch.as_deref(), Some("feat/ac1-branch"));

    // Project store lives under `.prometheon/` (excluded via `.git/info/exclude`), zero tracked clutter
    assert_eq!(
        dir_entry_names(&git_dir)?,
        vec![".git", ".prometheon", "README.md"]
    );

    // Flow definitions appear for the project in sort_index order
    let (flows_status, flows): (StatusCode, Vec<ProjectFlowView>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/flows", git_project.id),
        None,
    )
    .await?;
    assert_eq!(flows_status, StatusCode::OK);
    assert_eq!(flows.len(), 20);
    assert_eq!(flows[0].template.id.as_str(), "tpl_software_factory");
    assert!(
        flows
            .iter()
            .any(|f| f.template.id.as_str() == "flw_single_agent")
    );

    // Duplicate root_path -> 409 Conflict on root_path
    let (dup_status, dup_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Duplicate Git Workspace".to_owned(),
            description: String::new(),
            root_path: git_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(dup_status, StatusCode::CONFLICT);
    assert_eq!(dup_err.status, 409);
    assert!(
        dup_err
            .fields
            .iter()
            .any(|f| f.field == "root_path" && f.code == "duplicate_root_path"),
        "expected duplicate_root_path error, got {dup_err:?}"
    );

    // 2. Non-Git writable asset directory -> git_branch == None, zero clutter
    let non_git_dir = tmp.path().join("asset-studio");
    tokio::fs::create_dir_all(&non_git_dir).await?;
    let (ng_status, non_git_project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Asset Studio".to_owned(),
            description: "Non-git folder".to_owned(),
            root_path: non_git_dir.clone(),
            asset_output_subdir: Some("outputs".to_owned()),
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(ng_status, StatusCode::CREATED);
    assert_eq!(non_git_project.asset_output_subdir, "outputs");
    let ng_primary = non_git_project
        .linked_folders
        .first()
        .ok_or("expected non-git primary folder")?;
    assert!(ng_primary.is_writable_on_disk);
    assert_eq!(ng_primary.git_branch, None);
    assert_eq!(
        dir_entry_names(&non_git_dir)?,
        vec![".prometheon"],
        "non-git project root must contain only .prometheon"
    );

    // 3. Invalid directory & unsafe asset_output_subdir -> 422
    let (bad_status, bad_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Broken".to_owned(),
            description: String::new(),
            root_path: tmp.path().join("missing-dir"),
            asset_output_subdir: Some("../escape".to_owned()),
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(bad_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_err
            .fields
            .iter()
            .any(|f| f.field == "root_path" && f.code == "invalid_directory")
    );
    assert!(
        bad_err
            .fields
            .iter()
            .any(|f| f.field == "asset_output_subdir" && f.code == "invalid_relative_path")
    );

    // 4. Read-only directory (0o555 on Unix) -> 422 mapped to root_path (folder_not_writable)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let ro_dir = tmp.path().join("readonly-root");
        tokio::fs::create_dir_all(&ro_dir).await?;
        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555))?;

        let ro_res: TestResult<(StatusCode, ApiErrorEnvelope)> = send_json(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(serde_json::to_value(CreateProjectRequest {
                name: "Locked Repo".to_owned(),
                description: String::new(),
                root_path: ro_dir.clone(),
                asset_output_subdir: None,
                init_git: None,
            })?),
        )
        .await;

        // Also test PATCH linking read-only folder as ReadOnly (allowed) vs ReadWrite (rejected)
        let patch_ro_ok: TestResult<(StatusCode, Project)> = send_json(
            &daemon,
            Method::PATCH,
            &format!("/api/projects/{}", git_project.id),
            Some(serde_json::to_value(UpdateProjectRequest {
                name: Some("Git Workspace Renamed".to_owned()),
                description: None,
                asset_output_subdir: None,
                core_instruction: None,
                linked_folders: Some(vec![
                    LinkedFolderInput {
                        id: Some(primary.id.clone()),
                        path: git_dir.clone(),
                        label: "Project Root".to_owned(),
                        is_primary_output: true,
                        access: FolderAccessMode::ReadWrite,
                        description: "Primary".to_owned(),
                        default_target_branch: None,
                        check_command: None,
                        junit_report_path: None,
                        preview_command: None,
                        preview_path: None,
                        proposed_preview_command: None,
                        preview_command_read_at_utc_ms: None,
                        preview_first_start_warned_at_utc_ms: None,
                        hooks_enabled: None,
                        allow_submodule_commits: None,
                        ignored_files_to_copy: None,
                        is_git_repo: None,
                        link_status: None,
                        confirm_git_init: None,
                        asset_rules: None,
                    },
                    LinkedFolderInput {
                        id: None,
                        path: ro_dir.clone(),
                        label: "Read-Only Reference".to_owned(),
                        is_primary_output: false,
                        access: FolderAccessMode::ReadOnly,
                        description: "Design assets".to_owned(),
                        default_target_branch: None,
                        check_command: None,
                        junit_report_path: None,
                        preview_command: None,
                        preview_path: None,
                        proposed_preview_command: None,
                        preview_command_read_at_utc_ms: None,
                        preview_first_start_warned_at_utc_ms: None,
                        hooks_enabled: None,
                        allow_submodule_commits: None,
                        ignored_files_to_copy: None,
                        is_git_repo: None,
                        link_status: None,
                        confirm_git_init: None,
                        asset_rules: None,
                    },
                ]),
                settings: None,
            })?),
        )
        .await;

        let patch_ro_rw_err: TestResult<(StatusCode, ApiErrorEnvelope)> = send_json(
            &daemon,
            Method::PATCH,
            &format!("/api/projects/{}", git_project.id),
            Some(serde_json::to_value(UpdateProjectRequest {
                name: None,
                description: None,
                asset_output_subdir: None,
                core_instruction: None,
                linked_folders: Some(vec![
                    LinkedFolderInput {
                        id: Some(primary.id.clone()),
                        path: git_dir.clone(),
                        label: "Project Root".to_owned(),
                        is_primary_output: true,
                        access: FolderAccessMode::ReadWrite,
                        description: String::new(),
                        default_target_branch: None,
                        check_command: None,
                        junit_report_path: None,
                        preview_command: None,
                        preview_path: None,
                        proposed_preview_command: None,
                        preview_command_read_at_utc_ms: None,
                        preview_first_start_warned_at_utc_ms: None,
                        hooks_enabled: None,
                        allow_submodule_commits: None,
                        ignored_files_to_copy: None,
                        is_git_repo: None,
                        link_status: None,
                        confirm_git_init: None,
                        asset_rules: None,
                    },
                    LinkedFolderInput {
                        id: None,
                        path: ro_dir.clone(),
                        label: "Should Reject".to_owned(),
                        is_primary_output: false,
                        access: FolderAccessMode::ReadWrite,
                        description: String::new(),
                        default_target_branch: None,
                        check_command: None,
                        junit_report_path: None,
                        preview_command: None,
                        preview_path: None,
                        proposed_preview_command: None,
                        preview_command_read_at_utc_ms: None,
                        preview_first_start_warned_at_utc_ms: None,
                        hooks_enabled: None,
                        allow_submodule_commits: None,
                        ignored_files_to_copy: None,
                        is_git_repo: None,
                        link_status: None,
                        confirm_git_init: None,
                        asset_rules: None,
                    },
                ]),
                settings: None,
            })?),
        )
        .await;

        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755))?;

        let (ro_status, ro_err) = ro_res?;
        assert_eq!(ro_status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(ro_err.status, 422);
        assert!(
            ro_err
                .fields
                .iter()
                .any(|f| f.field == "root_path" && f.code == "folder_not_writable"),
            "expected folder_not_writable on root_path, got {ro_err:?}"
        );
        assert!(dir_entry_names(&ro_dir)?.is_empty());

        let (ok_status, patched_proj) = patch_ro_ok?;
        assert_eq!(ok_status, StatusCode::OK);
        assert_eq!(patched_proj.name, "Git Workspace Renamed");
        assert_eq!(patched_proj.linked_folders.len(), 2);
        assert!(!patched_proj.linked_folders[1].is_writable_on_disk);
        assert_eq!(
            patched_proj.linked_folders[1].access,
            FolderAccessMode::ReadOnly
        );

        let (rw_err_status, rw_err) = patch_ro_rw_err?;
        assert_eq!(rw_err_status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            rw_err
                .fields
                .iter()
                .any(|f| f.code == "folder_not_writable"),
            "expected folder_not_writable when linking RO dir as ReadWrite, got {rw_err:?}"
        );
    }

    // 5. GET /api/projects returns both projects with refreshed folder status
    let (list_status, projects): (StatusCode, Vec<Project>) =
        send_json(&daemon, Method::GET, "/api/projects", None).await?;
    assert_eq!(list_status, StatusCode::OK);
    assert_eq!(projects.len(), 2);

    // 6. DELETE /api/projects/{id} deletes DB row ONLY and never touches user files on disk
    let (del_status, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/projects/{}", git_project.id),
        None,
    )
    .await?;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    assert!(
        git_dir.join("README.md").is_file(),
        "deleting project metadata must never delete user files on disk"
    );

    let (missing_status, missing_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}", git_project.id),
        None,
    )
    .await?;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
    assert_eq!(missing_err.status, 404);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ac2_spec_versioning_copy_to_project_and_archived_guard() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("spec-project");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    let (proj_status, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Spec Demo".to_owned(),
            description: String::new(),
            root_path: project_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(proj_status, StatusCode::CREATED);

    // Create v1 spec
    let (create_status, created): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Product Spec".to_owned(),
            markdown_body: "# Product Spec v1\nInitial requirements.\n".to_owned(),
            author_label: None,
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(create_status, StatusCode::CREATED);
    assert!(created.spec.id.as_str().starts_with("spc_"));
    assert_eq!(created.spec.status, ProjectSpecStatus::Draft);
    assert_eq!(created.spec.current_version, 1);
    assert_eq!(created.versions.len(), 1);
    assert_eq!(created.versions[0].author_label, "user");

    // Zero deliverable files written outside `.prometheon/` before clicking "Copy to project"
    assert_eq!(
        dir_entry_names(&project_dir)?,
        vec![".prometheon"],
        "creating a spec must only write inside .prometheon"
    );

    // Edit markdown appends v2 while keeping v1 intact
    let (patch_status, updated): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/specs/{}", created.spec.id),
        Some(serde_json::to_value(UpdateProjectSpecRequest {
            title: Some("Product Spec Revised".to_owned()),
            status: Some(ProjectSpecStatus::InProgress),
            markdown_body: Some("# Product Spec v2\nExpanded technical details.\n".to_owned()),
            author_label: Some("reviewer".to_owned()),
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(patch_status, StatusCode::OK);
    assert_eq!(updated.spec.current_version, 2);
    assert_eq!(updated.spec.status, ProjectSpecStatus::InProgress);
    assert_eq!(updated.versions.len(), 2);
    assert_eq!(
        updated.versions[0].markdown_body,
        "# Product Spec v1\nInitial requirements.\n"
    );
    assert_eq!(
        updated.versions[1].markdown_body,
        "# Product Spec v2\nExpanded technical details.\n"
    );
    assert_eq!(updated.versions[1].author_label, "reviewer");
    assert_eq!(
        dir_entry_names(&project_dir)?,
        vec![".prometheon"],
        "editing a spec must only write inside .prometheon"
    );

    // Copy latest version (v2) to project -> {root_path}/docs/product-spec.md
    let (copy_status, copied): (StatusCode, CopySpecToProjectResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/specs/{}/copy-to-project", created.spec.id),
        Some(serde_json::json!({})),
    )
    .await?;
    assert_eq!(copy_status, StatusCode::OK);
    assert_eq!(copied.version, 2);
    let expected_path = project.root_path.join("docs").join("product-spec.md");
    assert_eq!(copied.written_path, expected_path);
    assert_eq!(
        tokio::fs::read_to_string(&expected_path).await?,
        "# Product Spec v2\nExpanded technical details.\n"
    );
    assert_eq!(
        copied.bytes_written,
        u64::try_from("# Product Spec v2\nExpanded technical details.\n".len())?
    );

    // Copy explicit v1 version -> replaces atomically with v1 markdown
    let (copy_v1_status, copied_v1): (StatusCode, CopySpecToProjectResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/specs/{}/copy-to-project", created.spec.id),
        Some(serde_json::to_value(CopySpecToProjectRequest {
            version: Some(1),
            folder_id: None,
        })?),
    )
    .await?;
    assert_eq!(copy_v1_status, StatusCode::OK);
    assert_eq!(copied_v1.version, 1);
    assert_eq!(
        tokio::fs::read_to_string(&expected_path).await?,
        "# Product Spec v1\nInitial requirements.\n"
    );

    // Copy with empty HTTP body (no JSON payload) defaults to latest version (v2)
    let (copy_empty_status, copied_empty): (StatusCode, CopySpecToProjectResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/specs/{}/copy-to-project", created.spec.id),
        None,
    )
    .await?;
    assert_eq!(copy_empty_status, StatusCode::OK);
    assert_eq!(copied_empty.version, 2);
    assert_eq!(
        tokio::fs::read_to_string(&expected_path).await?,
        "# Product Spec v2\nExpanded technical details.\n"
    );

    // Archive spec -> excluded by default, included with ?include_archived=true, rejected on run launch
    let (arch_status, archived): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/specs/{}", created.spec.id),
        Some(serde_json::to_value(UpdateProjectSpecRequest {
            title: None,
            status: Some(ProjectSpecStatus::Archived),
            markdown_body: None,
            author_label: None,
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(arch_status, StatusCode::OK);
    assert_eq!(archived.spec.status, ProjectSpecStatus::Archived);
    assert_eq!(archived.spec.current_version, 2);

    let (active_status, active_specs): (StatusCode, Vec<ProjectSpecSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/specs", project.id),
        None,
    )
    .await?;
    assert_eq!(active_status, StatusCode::OK);
    assert!(active_specs.is_empty());

    let (all_status, all_specs): (StatusCode, Vec<ProjectSpecSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/specs?include_archived=true", project.id),
        None,
    )
    .await?;
    assert_eq!(all_status, StatusCode::OK);
    assert_eq!(all_specs.len(), 1);
    assert_eq!(all_specs[0].id, created.spec.id);

    let (run_arch_status, run_arch_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Implement archived spec".to_owned(),
            spec_id: Some(created.spec.id.clone()),
        })?),
    )
    .await?;
    assert_eq!(run_arch_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        run_arch_err
            .fields
            .iter()
            .any(|f| f.field == "spec_id" && f.code == "archived_spec"),
        "expected archived_spec rejection, got {run_arch_err:?}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ac3_single_agent_flow_prompt_composition_and_root_path_execution() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("code-project");
    let asset_project_dir = tmp.path().join("asset-project");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;
    tokio::fs::create_dir_all(&asset_project_dir).await?;

    install_fake_cli_shim(
        &bin_dir,
        "claude",
        &[
            "--deliverable",
            "agent-output.md",
            "--tokens-in",
            "210",
            "--tokens-out",
            "75",
        ],
    )?;

    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    // Verify GET /api/harnesses is populated from daemon boot warm-up without any POST
    let (harnesses_status, harnesses): (StatusCode, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(harnesses_status, StatusCode::OK);
    assert_eq!(harnesses.len(), 6);
    let claude_harness = harnesses
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "ClaudeCode")
        .ok_or("missing ClaudeCode harness")?;
    assert!(claude_harness.detection.installed);
    assert_eq!(
        claude_harness.detection.version.as_deref(),
        Some("claude 2.1.0-fake")
    );

    // Create project with custom core_instruction prose
    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Prometheon Core".to_owned(),
            description: "Primary code workspace".to_owned(),
            root_path: project_dir.clone(),
            asset_output_subdir: Some("outputs".to_owned()),
            init_git: None,
        })?),
    )
    .await?;

    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: None,
            asset_output_subdir: None,
            core_instruction: Some(
                "## Global rules\nAlways keep types strictly verified.\n".to_owned(),
            ),
            linked_folders: None,
            settings: None,
        })?),
    )
    .await?;

    // Create Code worker agent
    let (agent_status, worker): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Code Builder",
                role: "Senior Engineer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("high"),
                system_prompt: "You are a disciplined Rust engineer.",
                main_prompt: "Workspace {{project.name}} task: {{brief}}",
                output_contract: OutputContract::Code {
                    check_command: Some("cargo test".to_owned()),
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(agent_status, StatusCode::CREATED);

    // Bind worker to Single Agent Flow definition
    let mut slots = HashMap::new();
    slots.insert("worker".to_owned(), worker.id.clone());
    let (bind_status, bound_view): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_single_agent", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: slots,
        })?),
    )
    .await?;
    assert_eq!(bind_status, StatusCode::OK);
    assert!(bound_view.ready_to_run);

    // Run Single Agent Flow into project root_path
    let (run_status, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Implement folder inspector".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);

    let details =
        poll_run_until_terminal(&daemon, started.run_id.as_str(), Duration::from_secs(15)).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);
    assert_eq!(details.summary.total_tokens.input_tokens, 210);
    assert_eq!(details.summary.total_tokens.output_tokens, 75);

    // Deliverable materialized inside project.root_path alongside `.prometheon/` workspace store!
    assert_eq!(
        dir_entry_names(&project_dir)?,
        vec![".prometheon", "agent-output.md"]
    );
    let deliverable = tokio::fs::read_to_string(project_dir.join("agent-output.md")).await?;
    assert!(deliverable.contains("- Model: claude-sonnet-4-6"));
    assert!(deliverable.contains("- Effort: high"));
    assert!(
        deliverable.contains("Workspace Prometheon Core task: Implement folder inspector"),
        "expected rendered main prompt in deliverable:\n{deliverable}"
    );

    // Verify exact 3-layer system prompt composition order:
    // [agent.system_prompt, project.core_instruction, generated_folders_block]
    let pos_agent = deliverable
        .find("You are a disciplined Rust engineer.")
        .ok_or("missing layer 1 (agent_system)")?;
    let pos_project_instruction = deliverable
        .find("Always keep types strictly verified.")
        .ok_or("missing layer 2 (project_instruction)")?;
    let pos_folders = deliverable
        .find("## Project Folders")
        .ok_or("missing layer 3 (project_folders)")?;
    assert!(
        pos_agent < pos_project_instruction && pos_project_instruction < pos_folders,
        "system prompt layers must appear in exact 3-layer order:\n{deliverable}"
    );

    // Also launch with an active spec_id and confirm spec body flows into the CLI prompt!
    let (active_spec_status, active_spec): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Inspector Spec".to_owned(),
            markdown_body: "Requirement: zero orchestrator metadata in root_path.".to_owned(),
            author_label: None,
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(active_spec_status, StatusCode::CREATED);

    let (spec_run_status, spec_started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Execute spec".to_owned(),
            spec_id: Some(active_spec.spec.id),
        })?),
    )
    .await?;
    assert_eq!(spec_run_status, StatusCode::ACCEPTED);
    let spec_run_details = poll_run_until_terminal(
        &daemon,
        spec_started.run_id.as_str(),
        Duration::from_secs(15),
    )
    .await?;
    assert_eq!(spec_run_details.summary.status, RunStatus::Succeeded);
    let spec_deliverable = tokio::fs::read_to_string(project_dir.join("agent-output.md")).await?;
    assert!(spec_deliverable.contains("Requirement: zero orchestrator metadata in root_path."));

    // Second run: empty default core_instruction headings must omit project_instruction,
    // and OutputKind::Asset writes into asset_output_subdir!
    let (_, asset_project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Media Lab".to_owned(),
            description: String::new(),
            root_path: asset_project_dir.clone(),
            asset_output_subdir: Some("generated-assets".to_owned()),
            init_git: None,
        })?),
    )
    .await?;

    let (_, asset_worker): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Asset Maker",
                role: "3D Artist",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: None,
                system_prompt: "Produce clean standalone assets.",
                main_prompt: "Generate {{brief}}",
                output_contract: OutputContract::Asset {
                    accepted_mimes: vec!["image/png".to_owned()],
                },
            }
            .into_request(),
        )?),
    )
    .await?;

    let mut asset_slots = HashMap::new();
    asset_slots.insert("worker".to_owned(), asset_worker.id.clone());
    let (asset_bind_status, _): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_single_agent", asset_project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: asset_slots,
        })?),
    )
    .await?;
    assert_eq!(asset_bind_status, StatusCode::OK);

    let (asset_run_status, asset_started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/projects/{}/flows/flw_single_agent/runs",
            asset_project.id
        ),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "hero banner".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(asset_run_status, StatusCode::ACCEPTED);

    let asset_details = poll_run_until_terminal(
        &daemon,
        asset_started.run_id.as_str(),
        Duration::from_secs(15),
    )
    .await?;
    assert_eq!(asset_details.summary.status, RunStatus::Succeeded);

    assert_eq!(
        dir_entry_names(&asset_project_dir)?,
        vec![".prometheon", "generated-assets"]
    );
    let asset_output_path = asset_project_dir
        .join("generated-assets")
        .join("agent-output.md");
    let asset_deliverable = tokio::fs::read_to_string(&asset_output_path).await?;
    assert!(asset_deliverable.contains("Produce clean standalone assets."));
    assert!(asset_deliverable.contains("## Project Folders"));
    assert!(
        !asset_deliverable.contains("## Global rules"),
        "default empty headings must be omitted from composed system prompt:\n{asset_deliverable}"
    );

    // Add fake codex binary on disk: GET /api/harnesses returns cached list; POST /api/harnesses/refresh observes it
    install_fake_cli_shim(&bin_dir, "codex", &[])?;
    let (_, still_cached): (StatusCode, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    let codex_cached = still_cached
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Codex")
        .ok_or("missing Codex harness in cache")?;
    assert!(!codex_cached.detection.installed);

    let (_, refreshed): (StatusCode, Vec<HarnessOverview>) =
        send_json(&daemon, Method::POST, "/api/harnesses/refresh", None).await?;
    let codex = refreshed
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Codex")
        .ok_or("missing Codex harness")?;
    assert!(codex.detection.installed);
    assert_eq!(
        codex.detection.version.as_deref(),
        Some("codex 0.114.0-fake")
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ac4_agent_validation_uninstalled_cli_uniqueness_effort_and_path_traversal() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("agent-scope-proj");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;

    // Only `claude` is installed; `codex` and others are missing.
    // Seed a catalog model whose efforts omit "max" so effort validation is exercised without
    // relying on hardcoded shipped model lists.
    tokio::fs::create_dir_all(data_dir.join("harnesses")).await?;
    tokio::fs::write(
        data_dir.join("harnesses").join("ClaudeCode.json"),
        r#"{
          "models": [
            {
              "id": "claude-sonnet-4-6",
              "label": "Claude Sonnet 4.6",
              "efforts": ["low", "medium", "high"]
            },
            {
              "id": "claude-opus-4-6",
              "label": "Claude Opus 4.6",
              "efforts": ["low", "medium", "high", "max"]
            }
          ]
        }"#,
    )
    .await?;
    install_fake_cli_shim(&bin_dir, "claude", &[])?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    // 1. Uninstalled CLI provider rejected with 422 on runtime.provider
    let (uninst_status, uninst_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Codex Worker",
                role: "Engineer",
                provider: "Codex",
                model: "gpt-5.4",
                effort: Some("high"),
                system_prompt: "System",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Code {
                    check_command: None,
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(uninst_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        uninst_err
            .fields
            .iter()
            .any(|f| f.field == "runtime.provider" && f.code == "provider_not_installed"),
        "expected provider_not_installed, got {uninst_err:?}"
    );

    // 2. Catalog model without "max" (`claude-sonnet-4-6`) rejects effort "max" with 422 on runtime.effort
    let (effort_status, effort_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Overpowered Sonnet",
                role: "Engineer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("max"),
                system_prompt: "System",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Code {
                    check_command: None,
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(effort_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        effort_err
            .fields
            .iter()
            .any(|f| f.field == "runtime.effort" && f.code == "unsupported_effort"),
        "expected unsupported_effort, got {effort_err:?}"
    );

    // 3. Custom free-text model allows effort "max"
    let (custom_status, custom_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Custom Model Agent",
                role: "Researcher",
                provider: "ClaudeCode",
                model: "claude-experimental-preview-2026",
                effort: Some("max"),
                system_prompt: "System",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: vec!["docs/report.md".to_owned()],
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(custom_status, StatusCode::CREATED);
    assert!(custom_agent.id.as_str().starts_with("agt_"));

    // 4. Path traversal in expected_files rejected with 422
    let (trav_status, trav_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Unsafe Writer",
                role: "Writer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("medium"),
                system_prompt: "System",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: vec!["../outside.md".to_owned()],
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(trav_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        trav_err
            .fields
            .iter()
            .any(|f| f.field == "output_contract.expected_files"
                && f.code == "invalid_relative_path"),
        "expected invalid_relative_path, got {trav_err:?}"
    );

    // 5. Case-insensitive name uniqueness ("System Architect" vs "system architect") -> 409 on name
    let (arch_status, architect): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: " System Architect ",
                role: " Principal Architect ",
                provider: "ClaudeCode",
                model: "claude-opus-4-6",
                effort: Some("max"),
                system_prompt: "Design cleanly.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: Vec::new(),
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(arch_status, StatusCode::CREATED);
    assert_eq!(architect.name, "System Architect");
    assert_eq!(architect.role, "Principal Architect");

    let (dup_status, dup_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "system architect",
                role: "Duplicate Role",
                provider: "ClaudeCode",
                model: "claude-opus-4-6",
                effort: Some("high"),
                system_prompt: "Design cleanly.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: Vec::new(),
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(dup_status, StatusCode::CONFLICT);
    assert_eq!(dup_err.status, 409);
    assert!(
        dup_err
            .fields
            .iter()
            .any(|f| f.field == "name" && f.code == "duplicate_name"),
        "expected duplicate_name on name, got {dup_err:?}"
    );

    // PUT renaming custom_agent to collide with "System Architect" returns 409 on name
    let (upd_dup_status, upd_dup_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", custom_agent.id),
        Some(serde_json::to_value(UpdateAgentProfileRequest {
            name: "SYSTEM ARCHITECT".to_owned(),
            role: "Researcher".to_owned(),
            avatar_cas_hash: None,
            runtime: custom_agent.runtime.clone(),
            output_contract: custom_agent.output_contract.clone(),
            budgets: custom_agent.budgets.clone(),
            ui_meta: None,
            loop_guard: None,
            origin: None,
        })?),
    )
    .await?;
    assert_eq!(upd_dup_status, StatusCode::CONFLICT);
    assert!(
        upd_dup_err
            .fields
            .iter()
            .any(|f| f.field == "name" && f.code == "duplicate_name")
    );

    // Project-scoped agent visibility via GET /api/agents?project_id=...
    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Scoped Proj".to_owned(),
            description: String::new(),
            root_path: project_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    let (proj_agent_status, proj_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: Some(project.id.clone()),
                name: "Local Helper",
                role: "Helper",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("low"),
                system_prompt: "Help",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Data {
                    json_schema: None,
                    fields: None,
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(proj_agent_status, StatusCode::CREATED);

    let (_, globals_only): (StatusCode, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    assert!(globals_only.iter().any(|a| a.id == custom_agent.id));
    assert!(globals_only.iter().any(|a| a.id == architect.id));
    assert!(!globals_only.iter().any(|a| a.id == proj_agent.id));

    let (_, with_project): (StatusCode, Vec<AgentProfile>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents?project_id={}", project.id),
        None,
    )
    .await?;
    assert_eq!(with_project.len(), globals_only.len() + 1);
    assert!(with_project.iter().any(|a| a.id == proj_agent.id));

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ac5_base_flows_output_contract_compatibility_and_delete_protection() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("team-project");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;

    install_fake_cli_shim(&bin_dir, "claude", &[])?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    // 1. Flow templates catalog returns all 7 JSON flow definitions in sort_index order
    let (tpl_status, templates): (StatusCode, Vec<FlowTemplate>) =
        send_json(&daemon, Method::GET, "/api/flow-templates", None).await?;
    assert_eq!(tpl_status, StatusCode::OK);
    let template_ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        template_ids,
        vec![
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
            "tpl_calculator_tdd",
            "tpl_release_notes_git",
            "tpl_pokemon_team",
            "tpl_plain_words",
            "tpl_picture_page",
            "tpl_converter_board",
            "tpl_blender_scene",
        ]
    );
    let software_factory = templates
        .iter()
        .find(|t| t.id.as_str() == "tpl_software_factory")
        .ok_or("missing tpl_software_factory template")?;
    let pm_spec_slot = software_factory
        .role_slots
        .iter()
        .find(|slot| slot.slot_key == "agent-pm-spec")
        .ok_or("missing agent-pm-spec slot")?;
    assert_eq!(pm_spec_slot.required_output, Some(OutputKind::Text));

    let code_qa_loop = templates
        .iter()
        .find(|t| t.id.as_str() == "tpl_code_qa_loop")
        .ok_or("missing tpl_code_qa_loop template")?;
    let qa_slot = code_qa_loop
        .role_slots
        .iter()
        .find(|slot| slot.slot_key == "agent-qa")
        .ok_or("missing agent-qa slot")?;
    let worker_slot = code_qa_loop
        .role_slots
        .iter()
        .find(|slot| slot.slot_key == "agent-backend-dev")
        .ok_or("missing agent-backend-dev slot")?;
    assert_eq!(qa_slot.required_output, Some(OutputKind::Verdict));
    assert_eq!(worker_slot.required_output, Some(OutputKind::Code));

    // 2. Create project and verify all 7 flow definitions appear
    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Apollo Engineering".to_owned(),
            description: String::new(),
            root_path: project_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    let (_, initial_flows): (StatusCode, Vec<ProjectFlowView>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/flows", project.id),
        None,
    )
    .await?;
    assert_eq!(initial_flows.len(), 20);
    // A flow made of flow steps only has no agent slot to bind.
    let with_slots = initial_flows
        .iter()
        .filter(|f| !f.slot_readiness.is_empty());
    assert!(with_slots.clone().all(|f| !f.ready_to_run));
    assert_eq!(with_slots.count(), 18);

    // Create a Text agent and a Code agent
    let (_, text_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Spec Author",
                role: "Technical Writer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("medium"),
                system_prompt: "Write specs.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: vec!["docs/spec.md".to_owned()],
                },
            }
            .into_request(),
        )?),
    )
    .await?;

    let (_, code_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Rust Developer",
                role: "Systems Engineer",
                provider: "ClaudeCode",
                model: "claude-opus-4-6",
                effort: Some("high"),
                system_prompt: "Write Rust.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Code {
                    check_command: Some("cargo test".to_owned()),
                },
            }
            .into_request(),
        )?),
    )
    .await?;

    // 3. Assigning Text agent to Software Factory's `agent-backend-dev` slot (requires Code) fails with 422
    let mut invalid_slots = HashMap::new();
    invalid_slots.insert("agent-backend-dev".to_owned(), text_agent.id.clone());
    let (bad_bind_status, bad_bind_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_software_factory", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: invalid_slots,
        })?),
    )
    .await?;
    assert_eq!(bad_bind_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_bind_err.fields.iter().any(|f| {
            f.field == "slot_assignments.agent-backend-dev"
                && f.code == "incompatible_output_contract"
        }),
        "expected incompatible_output_contract on agent-backend-dev slot, got {bad_bind_err:?}"
    );

    // 4. Assigning valid Code agent to `agent-backend-dev` slot succeeds; partial binding blocks run on unassigned_slot
    let mut valid_slots = HashMap::new();
    valid_slots.insert("agent-backend-dev".to_owned(), code_agent.id.clone());
    let (ok_bind_status, updated_view): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_software_factory", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: valid_slots,
        })?),
    )
    .await?;
    assert_eq!(ok_bind_status, StatusCode::OK);
    assert_eq!(
        updated_view
            .binding
            .slot_assignments
            .get("agent-backend-dev"),
        Some(&code_agent.id)
    );
    assert!(!updated_view.ready_to_run);

    let (partial_run_status, partial_run_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/projects/{}/flows/tpl_software_factory/runs",
            project.id
        ),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Run software factory with missing slots".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(partial_run_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        partial_run_err
            .fields
            .iter()
            .any(|f| f.code == "unassigned_slot"),
        "expected unassigned_slot rather than hardcoded flow_not_runnable: {partial_run_err:?}"
    );

    // 4b. Bind and run a multi-slot flow definition (`tpl_parallel_fanout`) end-to-end via run_project_flow
    let mut fanout_slots = HashMap::new();
    fanout_slots.insert("harness-branch-a".to_owned(), code_agent.id.clone());
    fanout_slots.insert("harness-branch-b".to_owned(), code_agent.id.clone());
    let (fanout_bind_status, fanout_view): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_parallel_fanout", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: fanout_slots,
        })?),
    )
    .await?;
    assert_eq!(fanout_bind_status, StatusCode::OK);
    assert!(fanout_view.ready_to_run);

    let (fanout_run_status, fanout_started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/projects/{}/flows/tpl_parallel_fanout/runs",
            project.id
        ),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Execute parallel definition branches".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(fanout_run_status, StatusCode::ACCEPTED);
    let fanout_details = poll_run_until_terminal(
        &daemon,
        fanout_started.run_id.as_str(),
        Duration::from_secs(15),
    )
    .await?;
    assert_eq!(fanout_details.summary.status, RunStatus::Succeeded);
    for expected_branch in ["harness-branch-a", "harness-branch-b"] {
        let snap = fanout_details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == expected_branch)
            .ok_or_else(|| format!("missing branch snapshot '{expected_branch}'"))?;
        assert_eq!(snap.status, NodeRunStatus::Succeeded);
    }
    let fanout_deliverable =
        tokio::fs::read_to_string(project.root_path.join("agent-output.md")).await?;
    assert!(
        fanout_deliverable.contains("Execute parallel definition branches"),
        "expected project run brief delivered to fake CLI even when template step task has no placeholder:\n{fanout_deliverable}"
    );

    let (unbind_fanout_status, _): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_parallel_fanout", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: HashMap::new(),
        })?),
    )
    .await?;
    assert_eq!(unbind_fanout_status, StatusCode::OK);

    // 5. Deleting assigned agent fails with 409 (agent_in_use) naming project, flow template & slot
    let (del_blocked_status, del_blocked_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", code_agent.id),
        None,
    )
    .await?;
    assert_eq!(del_blocked_status, StatusCode::CONFLICT);
    assert_eq!(del_blocked_err.status, 409);
    let usage_field = del_blocked_err
        .fields
        .iter()
        .find(|f| f.field == "id" && f.code == "agent_in_use")
        .ok_or("expected agent_in_use field error")?;
    assert!(
        usage_field.message.contains("Apollo Engineering"),
        "error message must name affected project: {}",
        usage_field.message
    );
    assert!(
        usage_field.message.contains("tpl_software_factory"),
        "error message must name affected flow template: {}",
        usage_field.message
    );
    assert!(
        usage_field.message.contains("agent-backend-dev"),
        "error message must name affected slot: {}",
        usage_field.message
    );

    // 6. Unassign agent, then delete succeeds with 204 No Content
    let (unbind_status, _): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_software_factory", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: HashMap::new(),
        })?),
    )
    .await?;
    assert_eq!(unbind_status, StatusCode::OK);

    let (del_ok_status, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", code_agent.id),
        None,
    )
    .await?;
    assert_eq!(del_ok_status, StatusCode::NO_CONTENT);

    let (get_deleted_status, _): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}", code_agent.id),
        None,
    )
    .await?;
    assert_eq!(get_deleted_status, StatusCode::NOT_FOUND);

    // 7. If an assigned agent's CLI is later uninstalled, GET /flows stays inspectable (200)
    //    with `provider_not_installed` warning and run launch is blocked with 422.
    let mut single_slots = HashMap::new();
    single_slots.insert("worker".to_owned(), text_agent.id.clone());
    let (bind_single_status, bound_single): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_single_agent", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: single_slots,
        })?),
    )
    .await?;
    assert_eq!(bind_single_status, StatusCode::OK);
    assert!(bound_single.ready_to_run);

    // Uninstall fake `claude` binary and force provider refresh
    let claude_bin = if cfg!(windows) {
        bin_dir.join("claude.cmd")
    } else {
        bin_dir.join("claude")
    };
    tokio::fs::remove_file(&claude_bin).await?;
    let (_, refreshed_harnesses): (StatusCode, Vec<HarnessOverview>) =
        send_json(&daemon, Method::POST, "/api/harnesses/refresh", None).await?;
    assert!(
        refreshed_harnesses
            .iter()
            .all(|harness| !harness.detection.installed)
    );

    let (flows_after_status, flows_after): (StatusCode, Vec<ProjectFlowView>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/flows", project.id),
        None,
    )
    .await?;
    assert_eq!(flows_after_status, StatusCode::OK);
    let single_after = flows_after
        .iter()
        .find(|f| f.template.id.as_str() == "flw_single_agent")
        .ok_or("missing Single Agent Flow view")?;
    assert!(!single_after.ready_to_run);
    assert!(
        single_after
            .slot_readiness
            .iter()
            .flat_map(|s| s.issues.iter())
            .any(|issue| issue.code == "provider_not_installed"),
        "expected provider_not_installed in slot_readiness: {:?}",
        single_after.slot_readiness
    );

    let (blocked_run_status, blocked_run_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Should be blocked because CLI is missing".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(blocked_run_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        blocked_run_err
            .fields
            .iter()
            .any(|f| f.code == "provider_not_installed"),
        "expected provider_not_installed blocking run launch: {blocked_run_err:?}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn run_project_flow_executes_arbitrary_disk_flow_definition() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("custom-flow-project");
    tokio::fs::create_dir_all(data_dir.join("flows")).await?;
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;

    install_fake_cli_shim(
        &bin_dir,
        "claude",
        &["--tokens-in", "40", "--tokens-out", "20"],
    )?;
    let custom_def = serde_json::json!({
        "schema_version": 1,
        "flow_id": "flw_custom_two_step",
        "sort_index": 80,
        "name": "Custom Two-Step Definition",
        "description": "Arbitrary disk definition with custom slot names.",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20, "y": 160 } },
        "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 860, "y": 160 } },
        "rounds": [],
        "turns": [
            { "id": "turn_draft", "order_index": 1, "title": "1 Draft", "description": "Draft", "output_name": "draft", "output_kind": "Text" },
            { "id": "turn_publish", "order_index": 2, "title": "2 Publish", "description": "Publish", "output_name": "published", "output_kind": "Text" }
        ],
        "inputs": [
            { "node_id": "input-brief", "label": "Brief", "media_kind": "Text", "value": { "Text": "Initial" }, "position": { "x": 160, "y": 160 } }
        ],
        "agents": [
            {
                "node_id": "draft_slot",
                "label": "Drafter",
                "agent_name": "Drafter",
                "agent_role": "Writer",
                "cli_bin": "claude",
                "args_template": ["--prompt", "{{prompt}}"],
                "prompt_template": "Draft output.",
                "output_kind": "Text",
                "turn_id": "turn_draft",
                "position": { "x": 380, "y": 160 }
            },
            {
                "node_id": "publish_slot",
                "label": "Publisher",
                "agent_name": "Publisher",
                "agent_role": "Editor",
                "cli_bin": "claude",
                "args_template": ["--prompt", "{{prompt}}"],
                "prompt_template": "Publish output.",
                "output_kind": "Text",
                "turn_id": "turn_publish",
                "position": { "x": 620, "y": 160 }
            }
        ],
        "loops": [],
        "connections": [
            { "id": "e1", "from_node": "node-start", "from_port": "out", "to_node": "draft_slot", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" },
            { "id": "e2", "from_node": "input-brief", "from_port": "out", "to_node": "draft_slot", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" },
            { "id": "e3", "from_node": "draft_slot", "from_port": "text", "to_node": "publish_slot", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" }
        ]
    });
    tokio::fs::write(
        data_dir.join("flows/flw_custom_two_step.json"),
        serde_json::to_vec_pretty(&custom_def)?,
    )
    .await?;

    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;
    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Custom Flow Proj".to_owned(),
            description: String::new(),
            root_path: project_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    let (_, writer): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Step Writer",
                role: "Author",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("low"),
                system_prompt: "Write concise steps.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: Vec::new(),
                },
            }
            .into_request(),
        )?),
    )
    .await?;

    let (_, listed): (StatusCode, Vec<ProjectFlowView>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/flows", project.id),
        None,
    )
    .await?;
    assert!(
        listed
            .iter()
            .any(|f| f.template.id.as_str() == "flw_custom_two_step")
    );

    let mut slots = HashMap::new();
    slots.insert("draft_slot".to_owned(), writer.id.clone());
    slots.insert("publish_slot".to_owned(), writer.id.clone());
    let (bind_status, view): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_custom_two_step", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: slots,
        })?),
    )
    .await?;
    assert_eq!(bind_status, StatusCode::OK);
    assert!(view.ready_to_run);

    let (run_status, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/projects/{}/flows/flw_custom_two_step/runs",
            project.id
        ),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Run custom definition".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);
    let details =
        poll_run_until_terminal(&daemon, started.run_id.as_str(), Duration::from_secs(15)).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);
    for slot in ["draft_slot", "publish_slot"] {
        let snap = details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == slot)
            .ok_or_else(|| format!("missing snapshot '{slot}'"))?;
        assert_eq!(snap.status, NodeRunStatus::Succeeded);
    }

    daemon.shutdown().await;
    Ok(())
}

async fn setup_binding_fixture_daemon(
    tmp: &TempDir,
    agent_name: &'static str,
) -> TestResult<(RunningDaemon, Project, AgentProfile)> {
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("proj");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&project_dir).await?;
    install_fake_cli_shim(&bin_dir, "claude", &[])?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;
    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Binding Fixture".to_owned(),
            description: String::new(),
            root_path: project_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    let (_, agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: agent_name,
                role: "Engineer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: None,
                system_prompt: "Work.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Any,
            }
            .into_request(),
        )?),
    )
    .await?;
    Ok((daemon, project, agent))
}

#[tokio::test]
async fn single_agent_definition_preserves_existing_flw_single_agent_bindings() -> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, project, agent) = setup_binding_fixture_daemon(&tmp, "Saved Worker").await?;
    daemon
        .state()
        .workspaces
        .open(&project.root_path)
        .await?
        .db()
        .upsert_project_flow_binding(&flow_contracts::ProjectFlowBinding {
            project_id: project.id.clone(),
            flow_template_id: flow_contracts::FlowTemplateId::new("flw_single_agent"),
            slot_assignments: HashMap::from([("worker".to_owned(), agent.id.clone())]),
            updated_at_utc_ms: 1_700_000_000_000,
        })
        .await?;

    let (status, views): (StatusCode, Vec<ProjectFlowView>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/flows", project.id),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let single = views
        .iter()
        .find(|v| v.template.id.as_str() == "flw_single_agent")
        .ok_or("missing flw_single_agent view")?;
    assert!(single.ready_to_run);
    assert_eq!(
        single.binding.slot_assignments.get("worker"),
        Some(&agent.id)
    );
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn delete_agent_ignores_bindings_for_unloaded_flow_definitions() -> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, project, agent) = setup_binding_fixture_daemon(&tmp, "Orphaned Agent").await?;
    daemon
        .state()
        .workspaces
        .open(&project.root_path)
        .await?
        .db()
        .upsert_project_flow_binding(&flow_contracts::ProjectFlowBinding {
            project_id: project.id.clone(),
            flow_template_id: flow_contracts::FlowTemplateId::new("flw_removed_definition"),
            slot_assignments: HashMap::from([("legacy_slot".to_owned(), agent.id.clone())]),
            updated_at_utc_ms: 1_700_000_000_000,
        })
        .await?;

    let (del_status, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", agent.id),
        None,
    )
    .await?;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn project_agent_stays_only_in_its_project_after_restart() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, bin_dir, ws_a, ws_b) = (
        tmp.path().join("flow-data"),
        tmp.path().join("fake-bin"),
        tmp.path().join("proj-a"),
        tmp.path().join("proj-b"),
    );
    for dir in [&bin_dir, &ws_a, &ws_b] {
        tokio::fs::create_dir_all(dir).await?;
    }
    install_fake_cli_shim(&bin_dir, "claude", &[])?;

    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;
    let mut proj_ids = Vec::new();
    for (name, root) in [("Project A", ws_a), ("Project B", ws_b)] {
        let (_, p): (StatusCode, Project) = send_json(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(serde_json::to_value(CreateProjectRequest {
                name: name.to_owned(),
                description: String::new(),
                root_path: root,
                asset_output_subdir: None,
                init_git: None,
            })?),
        )
        .await?;
        proj_ids.push(p.id);
    }
    let (create_st, scoped): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: Some(proj_ids[0].clone()),
                name: "Scoped Only",
                role: "Reviewer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: None,
                system_prompt: "Scoped.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Any,
            }
            .into_request(),
        )?),
    )
    .await?;
    assert_eq!(create_st, StatusCode::CREATED);
    assert!(!flow_daemon::agent_configs::agent_config_path(&data_dir, &scoped.id).exists());
    daemon.shutdown().await;

    let restarted = start_spec002_daemon(&data_dir, &bin_dir).await?;
    for uri in [
        "/api/agents".to_owned(),
        format!("/api/agents?project_id={}", proj_ids[1]),
    ] {
        let (_, agents): (StatusCode, Vec<AgentProfile>) =
            send_json(&restarted, Method::GET, &uri, None).await?;
        assert!(agents.iter().all(|a| a.id != scoped.id), "{uri}");
    }
    let (_, proj_a_agents): (StatusCode, Vec<AgentProfile>) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/agents?project_id={}", proj_ids[0]),
        None,
    )
    .await?;
    assert!(
        proj_a_agents
            .iter()
            .any(|a| a.id == scoped.id && a.project_id == Some(proj_ids[0].clone()))
    );

    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn project_run_of_tpl_code_qa_loop_delivers_brief_to_qa_step_without_unrendered_placeholders()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("code-qa-repo");
    tokio::fs::create_dir_all(&bin_dir).await?;
    init_git_repo(&project_dir, "main").await?;

    install_fake_cli_shim(&bin_dir, "claude", &[])?;
    install_fake_cli_shim(&bin_dir, "codex", &["--deliverable", "qa-deliverable.md"])?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Apollo Verification".to_owned(),
            description: String::new(),
            root_path: project_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    let (_, text_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Loop Architect",
                role: "Architect",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("medium"),
                system_prompt: "Design.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Text {
                    expected_files: vec!["agent-output.md".to_owned()],
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    let (_, code_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Loop Backend Dev",
                role: "Backend Engineer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("medium"),
                system_prompt: "Code.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Code {
                    check_command: None,
                },
            }
            .into_request(),
        )?),
    )
    .await?;
    let (_, qa_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Loop QA",
                role: "Quality Assurance",
                provider: "Codex",
                model: "gpt-5.4",
                effort: Some("high"),
                system_prompt: "Verify round of {{max_iterations}} for {{project.name}}.",
                main_prompt: "Audit iteration {{iteration}} of {{max_iterations}} against:\n\n{{brief}}",
                output_contract: OutputContract::Verdict,
            }
            .into_request(),
        )?),
    )
    .await?;

    let slots = HashMap::from([
        ("agent-architect".to_owned(), text_agent.id.clone()),
        ("agent-backend-dev".to_owned(), code_agent.id.clone()),
        ("agent-qa".to_owned(), qa_agent.id.clone()),
        ("agent-writer".to_owned(), text_agent.id.clone()),
    ]);
    let (bind_status, view): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_code_qa_loop", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: slots,
        })?),
    )
    .await?;
    assert_eq!(bind_status, StatusCode::OK);
    assert!(view.ready_to_run);

    let brief = "Enforce strict loop break invariants on token exhaustion";
    let (run_status, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/tpl_code_qa_loop/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: brief.to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);

    let details =
        poll_run_until_terminal(&daemon, started.run_id.as_str(), Duration::from_secs(30)).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);
    let qa_snap = details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "agent-qa")
        .ok_or("missing agent-qa execution snapshot")?;
    assert_eq!(qa_snap.status, NodeRunStatus::Succeeded);

    assert!(
        !project.root_path.join("qa-deliverable.md").exists(),
        "Git project run must work in its node worktree, never writing into the user's checkout"
    );
    let qa_ref = format!(
        "refs/flows/{}/agent-qa/iter_1:qa-deliverable.md",
        started.run_id
    );
    let qa_deliverable = run_git_stdout(&project.root_path, &["show", &qa_ref]).await?;
    assert!(
        qa_deliverable.contains(brief),
        "expected QA step fake CLI to receive run brief, got:\n{qa_deliverable}"
    );
    assert!(
        !qa_deliverable.contains("{{"),
        "expected zero unrendered '{{{{' placeholders in QA fake CLI invocation, got:\n{qa_deliverable}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn project_run_of_tpl_software_factory_executes_all_steps_to_completion() -> TestResult {
    let tmp = TempDir::new()?;
    let stream_fixture = tmp.path().join("pass-result.jsonl");
    tokio::fs::write(
        &stream_fixture,
        "{\"type\":\"result\",\"result\":\"ok\",\"tests_passed\":true,\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}\n",
    )
    .await?;
    let bin_dir = tmp.path().join("fake-bin");
    tokio::fs::create_dir_all(&bin_dir).await?;
    install_fake_cli_shim(
        &bin_dir,
        "codex",
        &[
            "--deliverable",
            "frontend-output.md",
            "--stream-fixture",
            &stream_fixture.to_string_lossy(),
        ],
    )?;
    let (daemon, project, universal_agent) =
        setup_binding_fixture_daemon(&tmp, "Factory Worker").await?;
    init_git_repo(&project.root_path, "main").await?;
    install_fake_cli_shim(
        &bin_dir,
        "claude",
        &["--stream-fixture", &stream_fixture.to_string_lossy()],
    )?;
    let (_, frontend_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: None,
                name: "Frontend Factory Worker",
                role: "Frontend Engineer",
                provider: "Codex",
                model: "gpt-5.4",
                effort: None,
                system_prompt: "Work UI.",
                main_prompt: "{{brief}}",
                output_contract: OutputContract::Any,
            }
            .into_request(),
        )?),
    )
    .await?;

    let slot_keys = [
        "agent-pm-spec",
        "agent-pm",
        "agent-backend-dev",
        "agent-frontend-dev",
        "agent-breaker",
        "agent-qa",
    ];
    let slots = slot_keys
        .into_iter()
        .map(|slot| {
            let chosen = if slot == "agent-frontend-dev" {
                frontend_agent.id.clone()
            } else {
                universal_agent.id.clone()
            };
            (slot.to_owned(), chosen)
        })
        .collect();
    let (bind_status, view): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/tpl_software_factory", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: slots,
        })?),
    )
    .await?;
    assert_eq!(bind_status, StatusCode::OK);
    assert!(view.ready_to_run);

    let (run_status, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/projects/{}/flows/tpl_software_factory/runs",
            project.id
        ),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "Ship full-stack feature through QA and release docs".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);

    let details =
        poll_run_until_terminal(&daemon, started.run_id.as_str(), Duration::from_secs(30)).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);
    for slot in slot_keys {
        let found = details.nodes.iter().find(|n| n.node_id.as_str() == slot);
        // The Breaker is off in the template: the run goes around it and it never runs.
        if slot == "agent-breaker" {
            assert!(found.is_none(), "{found:?}");
            continue;
        }
        let snap = found.ok_or_else(|| format!("missing execution snapshot for '{slot}'"))?;
        assert_eq!(snap.status, NodeRunStatus::Succeeded, "slot '{slot}'");
    }
    // The PM's answer carries no owner tag, so the card router takes only its default `backend`
    // route. In a whole-flow run the Frontend Dev still works (above): a node is skipped only
    // when every input is, and the PM's workspace and the loop's rounds also reach it.
    let router = details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "impl-router")
        .ok_or("missing execution snapshot for 'impl-router'")?;
    let route = |port: &str| router.outputs.get(&flow_contracts::PortId::from(port));
    assert!(route("backend").is_some_and(|v| !v.is_skip()), "{router:?}");
    assert!(
        route("frontend").is_none_or(flow_contracts::FlowValue::is_skip),
        "{router:?}"
    );
    // The run ends in Implementation's QA, the one node with no node after it, which carries all
    // the work.
    let published = details
        .result_branches
        .as_ref()
        .ok_or("expected published result branch on software factory run")?;
    let ends: Vec<&str> = published.iter().map(|b| b.node_id.as_str()).collect();
    assert_eq!(ends, ["agent-qa"]);
    let last = published
        .iter()
        .find(|b| b.node_id.as_str() == "agent-qa")
        .ok_or("no branch of the last node")?;
    let last_output = run_git_stdout(
        &project.root_path,
        &["show", &format!("{}:agent-output.md", last.branch)],
    )
    .await?;
    let expected_last_wt = WorkspacePaths::of(&tokio::fs::canonicalize(&project.root_path).await?)
        .run_worktree(&started.run_id, &NodeId::from("agent-qa"))
        .ok_or("last node wt")?;
    assert!(
        last_output.contains(&format!("Root path: `{}`", expected_last_wt.display())),
        "system prompt Root path must name the node's worktree rather than checkout:\n{last_output}"
    );
    let frontend_merged = run_git_stdout(
        &project.root_path,
        &["show", &format!("{}:frontend-output.md", last.branch)],
    )
    .await?;
    assert!(frontend_merged.contains("Fake CLI Deliverable (codex)"));
    assert!(!project.root_path.join("agent-output.md").exists());
    assert!(!project.root_path.join("frontend-output.md").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn direct_run_in_project_workspace_applies_project_agent_slots_and_project_system_prompt()
-> TestResult {
    use flow_contracts::{
        EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, FlowValue, GitSnapshot, NodeId, NodeKind,
        NodePosition, PortId, StartRunRequest, default_ports_for_kind, ports,
    };

    let tmp = TempDir::new()?;
    let (data_dir, bin_dir, project_dir) = (
        tmp.path().join("flow-data"),
        tmp.path().join("fake-bin"),
        tmp.path().join("direct-proj-ws"),
    );
    for dir in [&bin_dir, &project_dir] {
        tokio::fs::create_dir_all(dir).await?;
    }
    install_fake_cli_shim(&bin_dir, "claude", &["--deliverable", "agent-output.md"])?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Direct Run Project".to_owned(),
            description: String::new(),
            root_path: project_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: None,
            asset_output_subdir: None,
            core_instruction: Some("## Global rules\nDIRECT_RUN_PROJECT_RULE\n".to_owned()),
            linked_folders: None,
            settings: None,
        })?),
    )
    .await?;

    let (_, scoped_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(
            AgentDraft {
                project_id: Some(project.id.clone()),
                name: "Scoped Direct Worker",
                role: "Engineer",
                provider: "ClaudeCode",
                model: "claude-sonnet-4-6",
                effort: Some("medium"),
                system_prompt: "SCOPED_AGENT_SYSTEM_PROMPT",
                main_prompt: "proj={{project.name}} brief={{brief}}",
                output_contract: OutputContract::Code {
                    check_command: None,
                },
            }
            .into_request(),
        )?),
    )
    .await?;

    let mk_node = |id: &str, kind: NodeKind| {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    };
    let flow = FlowGraph {
        id: FlowId::from("flw_direct_proj"),
        name: "Direct Project Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            mk_node("node_start", NodeKind::Start {}),
            mk_node(
                "in_ws",
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: project.root_path.clone(),
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
            ),
            mk_node(
                "in_brief",
                NodeKind::Input {
                    value: FlowValue::Text("DIRECT_BRIEF_PAYLOAD".to_owned()),
                },
            ),
            mk_node(
                "slot_worker",
                NodeKind::Agent {
                    agent_id: None,
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
            mk_node("node_end", NodeKind::End {}),
        ],
        edges: vec![FlowEdge {
            id: "e1".to_owned(),
            source_node: NodeId::from("node_start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from("slot_worker"),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: None,
    };
    let (put_st, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_direct_proj",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);

    // Assign the project-scoped agent to `slot_worker` on the project, and add an uncached CLI binary
    // to confirm run start reads `detection_cache` rather than re-probing host CLIs.
    let (bind_st, _): (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_direct_proj", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: HashMap::from([("slot_worker".to_owned(), scoped_agent.id.clone())]),
        })?),
    )
    .await?;
    assert_eq!(bind_st, StatusCode::OK);

    // Verify cached detection shows Codex uninstalled, then install codex on disk:
    // starting runs on either route must NOT re-probe codex into the detection cache.
    let (_, before_harnesses): (StatusCode, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert!(
        before_harnesses
            .iter()
            .any(|h| h.descriptor.harness_id.as_str() == "Codex" && !h.detection.installed)
    );
    install_fake_cli_shim(&bin_dir, "codex", &[])?;

    let (run_st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_direct_proj/runs",
        Some(serde_json::to_value(StartRunRequest {
            workspace_root: Some(project.root_path.clone()),
            project_id: None,
        })?),
    )
    .await?;
    assert_eq!(run_st, StatusCode::ACCEPTED);
    let details =
        poll_run_until_terminal(&daemon, started.run_id.as_str(), Duration::from_secs(15)).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);

    let (_, after_harnesses): (StatusCode, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert!(
        after_harnesses
            .iter()
            .any(|h| h.descriptor.harness_id.as_str() == "Codex" && !h.detection.installed),
        "starting a run must use detection_cache without re-probing CLIs"
    );

    let deliverable = tokio::fs::read_to_string(project.root_path.join("agent-output.md")).await?;
    assert!(
        deliverable.contains("SCOPED_AGENT_SYSTEM_PROMPT"),
        "{deliverable}"
    );
    assert!(
        deliverable.contains("DIRECT_RUN_PROJECT_RULE"),
        "{deliverable}"
    );
    assert!(deliverable.contains("## Project Folders"), "{deliverable}");
    assert!(
        deliverable.contains("proj=Direct Run Project brief=DIRECT_BRIEF_PAYLOAD"),
        "{deliverable}"
    );

    // Project run route restores `root_path` field errors (`folder_not_writable`, `invalid_directory`).
    let _: (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_single_agent", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: HashMap::from([("worker".to_owned(), scoped_agent.id)]),
        })?),
    )
    .await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&project.root_path, std::fs::Permissions::from_mode(0o555))?;
        let (ro_st, ro_err): (StatusCode, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
            Some(serde_json::to_value(RunProjectFlowRequest {
                brief: "readonly test".to_owned(),
                spec_id: None,
            })?),
        )
        .await?;
        std::fs::set_permissions(&project.root_path, std::fs::Permissions::from_mode(0o755))?;
        assert_eq!(ro_st, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            ro_err
                .fields
                .iter()
                .any(|f| f.field == "root_path" && f.code == "folder_not_writable"),
            "expected folder_not_writable on root_path, got: {ro_err:?}"
        );
    }

    sqlx::query("UPDATE workspaces SET root_path = 'relative/not-abs' WHERE id = ?1")
        .bind(project.id.as_str())
        .execute(daemon.state().db.pool())
        .await?;
    let (rel_st, rel_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "relative root test".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(rel_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        rel_err
            .fields
            .iter()
            .any(|f| f.field == "root_path" && f.code == "invalid_directory"),
        "expected invalid_directory on root_path, got: {rel_err:?}"
    );

    daemon.shutdown().await;
    Ok(())
}

/// A hand-written turn keeps these folder checks off the flow launch preflight, which would
/// refuse the templates first because their CLIs are not installed here.
fn hand_turn() -> TestResult<flow_contracts::CreateSessionTurnInput> {
    Ok(serde_json::from_value(serde_json::json!({
        "title": "Work", "round": 1, "requires": "", "human_gate": false, "agent_names": [],
        "output_spec": { "requirement": "Optional", "expected_kind": "Text", "description": "" }
    }))?)
}

#[tokio::test]
async fn epc003_project_settings_sync_folderless_sessions_and_clean_delete() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let ws_dir = tmp.path().join("settings-ws");
    tokio::fs::create_dir_all(&bin_dir).await?;
    tokio::fs::create_dir_all(&ws_dir).await?;
    tokio::fs::write(ws_dir.join("user-notes.md"), "# Keep me\n").await?;

    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    let (proj_st, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Settings Workspace".to_owned(),
            description: "EPC-003 verification".to_owned(),
            root_path: ws_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(proj_st, StatusCode::CREATED);
    assert_eq!(project.settings, None);

    // Epic ruling: no retrieval-strategy endpoint.
    let (rag_st, _) = send_raw(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/rag-strategies", project.id),
        None,
    )
    .await?;
    assert_eq!(rag_st, StatusCode::NOT_FOUND);

    // 1. 422 validation & secret rejection on PATCH /api/projects/{id}.
    let invalid_cases = [
        (
            "traversal documents_folder",
            ProjectSettings {
                documents_folder: Some("../escape".to_owned()),
                ..ProjectSettings::default()
            },
            "documents_folder",
            "invalid_relative_path",
        ),
        (
            "zero note_limit",
            ProjectSettings {
                note_limit: Some(0),
                ..ProjectSettings::default()
            },
            "note_limit",
            "invalid_note_limit",
        ),
        (
            "KEY=VALUE in env_names",
            ProjectSettings {
                env_names: Some(vec![
                    "OPENAI_API_KEY=sk-proj-12345678901234567890".to_owned(),
                ]),
                ..ProjectSettings::default()
            },
            "env_names[0]",
            "invalid_env_name",
        ),
        (
            "secret in git_name",
            ProjectSettings {
                git_name: Some("sk-ant-api03-12345678901234567890".to_owned()),
                ..ProjectSettings::default()
            },
            "git_name",
            "forbidden_secret",
        ),
        (
            "secret in rag_strategy",
            ProjectSettings {
                rag_strategy: Some("sk-proj-12345678901234567890".to_owned()),
                ..ProjectSettings::default()
            },
            "rag_strategy",
            "forbidden_secret",
        ),
    ];

    for (label, bad_settings, expected_field, expected_code) in invalid_cases {
        let (st, err): (StatusCode, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::PATCH,
            &format!("/api/projects/{}", project.id),
            Some(serde_json::to_value(UpdateProjectRequest {
                settings: Some(bad_settings),
                ..UpdateProjectRequest::default()
            })?),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{label}: {err:?}");
        assert!(
            err.fields
                .iter()
                .any(|f| f.field == expected_field && f.code == expected_code),
            "{label}: expected ({expected_field}, {expected_code}), got {err:?}"
        );
    }

    let ws_paths = WorkspacePaths::of(&project.root_path);
    assert!(
        !ws_paths.settings_file.exists(),
        "failed validation must not create settings.json"
    );

    // 2. Seed existing overrides/disabled_nodes/plugins in settings.json and verify merge sync.
    let seeded_file = ProjectSettingsFile {
        schema_version: Some(1),
        agent_overrides: Some(vec![ProjectAgentOverride {
            agent_id: flow_contracts::AgentId::from("__all__"),
            changes: AgentOverride {
                env_names: Some(vec!["RUST_LOG".to_owned()]),
                ..AgentOverride::default()
            },
        }]),
        disabled_nodes: Some(vec![DisabledNodeRef {
            flow_id: FlowId::from("flw_custom_keep"),
            node_id: NodeId::from("node_keep"),
        }]),
        documents_of_record: Some(true),
        enabled_plugins: vec!["plg_keep".to_owned()],
        ..ProjectSettingsFile::default()
    };
    tokio::fs::write(
        &ws_paths.settings_file,
        serde_json::to_string_pretty(&seeded_file)?,
    )
    .await?;

    let valid_settings = ProjectSettings {
        include_specs_as_context: None,
        documents_folder_id: None,
        documents_of_record: None,
        rag_strategy: Some("fts".to_owned()),
        git_name: None,
        git_email: None,
        yolo_defaults: Some(false),
        yolo: None,
        delivery_policy: Some(DeliveryPolicy::Manual),
        commit_author_mode: Some(CommitAuthorMode::UseGitConfig),
        card_commits: Some(true),
        tidy_up: Some(true),
        clean_code_patterns: Some(vec!["target/**".to_owned()]),
        note_limit: Some(500),
        documents_folder: Some("docs/notes".to_owned()),
        env_names: Some(vec!["CARGO_HOME".to_owned(), "OPENAI_API_KEY".to_owned()]),
        disabled_node_ids: None,
        preferences: None,
    };

    // A Git name or address sent in is dropped: commits use the repository's identity (D-069).
    let (patch_st, patched): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            settings: Some(ProjectSettings {
                git_name: Some("Ada Lovelace".to_owned()),
                git_email: Some("ada@prometheon.local".to_owned()),
                ..valid_settings.clone()
            }),
            ..UpdateProjectRequest::default()
        })?),
    )
    .await?;
    assert_eq!(patch_st, StatusCode::OK);
    assert_eq!(patched.settings.as_ref(), Some(&valid_settings));

    // Read-only GETs return persisted ProjectSettings and never write to data_dir/projects.
    let (get_st, fetched): (StatusCode, Project) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}", project.id),
        None,
    )
    .await?;
    assert_eq!(get_st, StatusCode::OK);
    assert_eq!(fetched.settings.as_ref(), Some(&valid_settings));
    assert!(!data_dir.join("projects").exists());

    // Unrelated PATCH (settings: None) preserves existing ProjectSettings.
    let (desc_st, desc_patched): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            description: Some("Updated description".to_owned()),
            ..UpdateProjectRequest::default()
        })?),
    )
    .await?;
    assert_eq!(desc_st, StatusCode::OK);
    assert_eq!(desc_patched.settings.as_ref(), Some(&valid_settings));

    // Verify <workspace>/.prometheon/settings.json sync preserved overrides & disabled_nodes.
    let synced_raw = tokio::fs::read_to_string(&ws_paths.settings_file).await?;
    let synced: ProjectSettingsFile = serde_json::from_str(&synced_raw)?;
    assert_eq!(synced.delivery_policy, Some(DeliveryPolicy::Manual));
    assert_eq!(
        synced.commit_author_mode,
        Some(CommitAuthorMode::UseGitConfig)
    );
    assert_eq!(synced.documents_folder.as_deref(), Some("docs/notes"));
    assert_eq!(
        synced.env_names.as_ref(),
        Some(&vec!["CARGO_HOME".to_owned(), "OPENAI_API_KEY".to_owned()])
    );
    assert_eq!(synced.agent_overrides, seeded_file.agent_overrides);
    assert_eq!(synced.disabled_nodes, seeded_file.disabled_nodes);
    assert_eq!(synced.documents_of_record, Some(true));
    assert_eq!(synced.enabled_plugins, vec!["plg_keep".to_owned()]);

    // Reopen workspace store after closing to verify idempotent schema migration.
    daemon.state().workspaces.close_all().await;
    let reopened = daemon.state().workspaces.open(&project.root_path).await?;
    let stored_record = reopened
        .db()
        .get_workspace_project()
        .await?
        .ok_or("expected workspace_project row after reopen")?;
    assert_eq!(stored_record.settings.as_ref(), Some(&valid_settings));

    // 3. Folderless sessions: clear linked_folders -> non-code flow succeeds (201), code flow -> 422.
    let (clear_st, folderless_proj): (StatusCode, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", project.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            linked_folders: Some(Vec::new()),
            ..UpdateProjectRequest::default()
        })?),
    )
    .await?;
    assert_eq!(clear_st, StatusCode::OK);
    assert!(folderless_proj.linked_folders.is_empty());

    let (non_code_st, non_code_ses): (StatusCode, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project.id.clone()),
            flow_id: Some(FlowId::from("tpl_research_report")),
            project_name: None,
            title: "Folderless Research".to_owned(),
            brief: "Produce research summary without repo folder".to_owned(),
            yolo_enabled: false,
            turns: vec![hand_turn()?],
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
    assert_eq!(non_code_st, StatusCode::CREATED);
    assert_eq!(
        non_code_ses.flow_id,
        Some(FlowId::from("tpl_research_report"))
    );

    let (code_st, code_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project.id.clone()),
            flow_id: Some(FlowId::from("tpl_software_factory")),
            project_name: None,
            title: "Folderless Code Blocked".to_owned(),
            brief: "Should fail without linked folders".to_owned(),
            yolo_enabled: false,
            turns: vec![hand_turn()?],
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
    assert_eq!(code_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        code_err
            .fields
            .iter()
            .any(|f| f.field == "flow_id" && f.code == "folder_required_for_code_flow"),
        "expected folder_required_for_code_flow error, got: {code_err:?}"
    );

    // Custom flow with disabled code node succeeds folderless when code node is disabled.
    let (in_ports_i, in_ports_o) = default_ports_for_kind(&NodeKind::Input {
        value: flow_contracts::FlowValue::Text("brief".to_owned()),
    });
    let (start_i, start_o) = default_ports_for_kind(&NodeKind::Start {});
    let code_kind = NodeKind::Code {
        language: flow_contracts::CodeLanguage::Python,
        script: "print('hi')".to_owned(),
        output_kind: OutputKind::Code,
        writes_code: true,
        timeout_secs: 60,
        env_names: Vec::new(),
        reviewed: true,
        data_fields: None,
        program: None,
    };
    let (code_i, code_o) = default_ports_for_kind(&code_kind);
    let custom_code_flow = FlowGraph {
        id: FlowId::from("flw_epc003_code_node"),
        name: "Custom Code Flow".to_owned(),
        description: "Tests disabled code node folderless rule".to_owned(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("node_start"),
                label: "Start".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::Start {},
                inputs: start_i,
                outputs: start_o,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("in_1"),
                label: "Input".to_owned(),
                position: NodePosition { x: 120.0, y: 0.0 },
                kind: NodeKind::Input {
                    value: flow_contracts::FlowValue::Text("brief".to_owned()),
                },
                inputs: in_ports_i,
                outputs: in_ports_o,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("code_1"),
                label: "Code Step".to_owned(),
                position: NodePosition { x: 240.0, y: 0.0 },
                kind: code_kind,
                inputs: code_i,
                outputs: code_o,
                ui_meta: None,
            },
        ],
        edges: vec![FlowEdge {
            id: "e1".to_owned(),
            source_node: NodeId::from("in_1"),
            source_port: flow_contracts::PortId::from(ports::INPUT_OUT),
            target_node: NodeId::from("code_1"),
            target_port: flow_contracts::PortId::from(ports::HARNESS_IN_PROMPT),
            kind: flow_contracts::EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: None,
    };
    let (flw_st, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&custom_code_flow)?),
    )
    .await?;
    assert_eq!(flw_st, StatusCode::CREATED);

    let (disabled_ok_st, _): (StatusCode, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(project.id.clone()),
            flow_id: Some(custom_code_flow.id),
            project_name: None,
            title: "Folderless With Disabled Code".to_owned(),
            brief: "Code node disabled".to_owned(),
            yolo_enabled: false,
            turns: vec![hand_turn()?],
            delivery_policy: None,
            commit_author_mode: None,
            disabled_node_ids: Some(vec![NodeId::from("code_1")]),
            spec_id: None,
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: None,
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(disabled_ok_st, StatusCode::CREATED);

    // 4. Metadata-only project delete keeps user files and settings.json intact on disk.
    let (del_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/projects/{}", project.id),
        None,
    )
    .await?;
    assert_eq!(del_st, StatusCode::NO_CONTENT);
    assert!(ws_dir.join("user-notes.md").is_file());
    assert!(ws_paths.settings_file.is_file());

    let (after_del_st, _): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}", project.id),
        None,
    )
    .await?;
    assert_eq!(after_del_st, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn folder_links_crud_git_init_branches_preflight_and_missing_dirs() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, bin_dir) = (tmp.path().join("flow-data"), tmp.path().join("fake-bin"));
    tokio::fs::create_dir_all(&bin_dir).await?;
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    let root_dir = tmp.path().join("main-repo");
    init_git_repo(&root_dir, "main").await?;
    run_git(&root_dir, &["branch", "feat/alpha"]).await?;
    let (_, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Multi Folder".to_owned(),
            description: String::new(),
            root_path: root_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    // Verify WorkspaceDb migration columns & session_folders table
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let session_folders_tbl: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'session_folders'",
    )
    .fetch_one(store.db().pool())
    .await?;
    assert_eq!(session_folders_tbl, 1);

    // 1. Direct linking of non-Git output folder
    let assets_dir = tmp.path().join("assets-out");
    tokio::fs::create_dir_all(&assets_dir).await?;
    let (ng_st, ng_folder): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(serde_json::json!({
            "path": assets_dir,
            "label": "Assets",
            "is_primary_output": false,
            "access": "ReadWrite",
            "description": "Rendered assets"
        })),
    )
    .await?;
    assert_eq!(ng_st, StatusCode::CREATED);
    assert_eq!(ng_folder.is_git_repo, Some(false));
    assert_eq!(ng_folder.link_status, Some(FolderLinkStatus::NonGit));

    // 2. Validation rejections (empty label, duplicate label, unsafe ignored_files_to_copy, secret)
    let scratch_dir = tmp.path().join("scratch-validation");
    tokio::fs::create_dir_all(&scratch_dir).await?;
    for (payload, expected_code) in [
        (
            serde_json::json!({ "path": scratch_dir, "label": "  ", "is_primary_output": false, "access": "ReadWrite", "description": "" }),
            "required",
        ),
        (
            serde_json::json!({ "path": scratch_dir, "label": "assets", "is_primary_output": false, "access": "ReadWrite", "description": "" }),
            "duplicate_label",
        ),
        (
            serde_json::json!({ "path": scratch_dir, "label": "BadPaths", "is_primary_output": false, "access": "ReadWrite", "description": "", "ignored_files_to_copy": ["../escape.env", ".git/config"] }),
            "invalid_relative_path",
        ),
        (
            serde_json::json!({ "path": scratch_dir, "label": "SecretCmd", "is_primary_output": false, "access": "ReadWrite", "description": "", "check_command": "KEY=sk-ant-a1a1a1a1a1a1a1a1a1a1a1a1" }),
            "forbidden_secret",
        ),
    ] {
        let (st, err): (StatusCode, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/projects/{}/folders", project.id),
            Some(payload),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.fields.iter().any(|f| f.code == expected_code),
            "expected {expected_code}, got {err:?}"
        );
    }

    // 3. GitInitPreview -> confirmed git init
    let init_dir = tmp.path().join("new-service");
    tokio::fs::create_dir_all(&init_dir).await?;
    tokio::fs::write(init_dir.join("main.rs"), "fn main() {}\n").await?;

    let (prev_st, preview): (StatusCode, GitInitPreview) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(serde_json::json!({
            "path": init_dir,
            "label": "Service",
            "is_primary_output": false,
            "access": "ReadWrite",
            "description": "Backend service",
            "init_git": true
        })),
    )
    .await?;
    assert_eq!(prev_st, StatusCode::OK);
    assert_eq!(preview.proposed_branch, "main");
    assert_eq!(preview.file_count, 1);
    assert!(
        !init_dir.join(".git").exists(),
        "preview must not create .git"
    );

    // The confirmed init itself needs a Git identity, so it is tested hermetically in
    // git_init_integration.rs; here the folder becomes a repository with a test-only identity.
    init_git_repo(&init_dir, "main").await?;
    let (init_st, git_folder): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(serde_json::json!({
            "path": init_dir,
            "label": "Service",
            "is_primary_output": false,
            "access": "ReadWrite",
            "description": "Backend service",
            "ignored_files_to_copy": ["./.env.local"]
        })),
    )
    .await?;
    assert_eq!(init_st, StatusCode::CREATED);
    assert_eq!(git_folder.is_git_repo, Some(true));
    assert_eq!(git_folder.link_status, Some(FolderLinkStatus::Ready));
    assert_eq!(git_folder.git_branch.as_deref(), Some("main"));
    assert_eq!(
        git_folder.ignored_files_to_copy,
        Some(vec![".env.local".to_owned()])
    );

    // 4. Branches & preflight (pure read-only GETs)
    let root_id = &project.linked_folders[0].id;
    let (br_st, branches): (StatusCode, Vec<String>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/folders/{root_id}/branches"),
        None,
    )
    .await?;
    assert_eq!(br_st, StatusCode::OK);
    assert_eq!(branches, vec!["feat/alpha".to_owned(), "main".to_owned()]);

    let (ng_br_st, ng_branches): (StatusCode, Vec<String>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/folders/{}/branches", ng_folder.id),
        None,
    )
    .await?;
    assert_eq!(ng_br_st, StatusCode::OK);
    assert!(ng_branches.is_empty());

    let (pf_st, pf_report): (StatusCode, FolderPreflightReport) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/folders/{root_id}/preflight"),
        None,
    )
    .await?;
    assert_eq!(pf_st, StatusCode::OK);
    assert!(pf_report.is_git_repo);
    assert_eq!(pf_report.overall_status, FolderPreflightStatus::Pass);

    let (ng_pf_st, ng_pf): (StatusCode, FolderPreflightReport) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/folders/{}/preflight", ng_folder.id),
        None,
    )
    .await?;
    assert_eq!(ng_pf_st, StatusCode::OK);
    assert!(!ng_pf.is_git_repo);
    assert_eq!(ng_pf.overall_status, FolderPreflightStatus::Warn);

    // 5. PUT /api/folders/{id} & backward-compatible PUT /api/projects/{id}/folders/{fid}
    let (upd_st, updated): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", git_folder.id),
        Some(serde_json::json!({
            "path": init_dir,
            "label": "Service API",
            "is_primary_output": false,
            "access": "ReadWrite",
            "description": "Updated",
            "default_target_branch": "main",
            "check_command": "cargo test",
            "hooks_enabled": true,
            "allow_submodule_commits": false,
            "ignored_files_to_copy": ["config\\dev.json"]
        })),
    )
    .await?;
    assert_eq!(upd_st, StatusCode::OK);
    assert_eq!(updated.label, "Service API");
    assert_eq!(updated.default_target_branch.as_deref(), Some("main"));
    assert_eq!(updated.check_command.as_deref(), Some("cargo test"));
    assert_eq!(updated.hooks_enabled, Some(true));
    assert_eq!(updated.allow_submodule_commits, Some(false));
    assert_eq!(
        updated.ignored_files_to_copy,
        Some(vec!["config/dev.json".to_owned()])
    );

    let (compat_upd_st, compat_upd): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/folders/{}", project.id, ng_folder.id),
        Some(serde_json::json!({
            "path": assets_dir,
            "label": "Rendered Assets",
            "is_primary_output": false,
            "access": "ReadOnly",
            "description": "RO assets"
        })),
    )
    .await?;
    assert_eq!(compat_upd_st, StatusCode::OK);
    assert_eq!(compat_upd.access, FolderAccessMode::ReadOnly);

    // 6. Missing directory on disk surfaces NotFound on GET /projects/{id} & /folders
    tokio::fs::remove_dir_all(&assets_dir).await?;
    let (get_p_st, fetched_proj): (StatusCode, Project) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}", project.id),
        None,
    )
    .await?;
    assert_eq!(get_p_st, StatusCode::OK);
    let missing_on_proj = fetched_proj
        .linked_folders
        .iter()
        .find(|f| f.id == ng_folder.id)
        .ok_or("missing ng_folder on project")?;
    assert_eq!(
        missing_on_proj.link_status,
        Some(FolderLinkStatus::NotFound)
    );

    let (list_f_st, listed_folders): (StatusCode, Vec<LinkedFolder>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/folders", project.id),
        None,
    )
    .await?;
    assert_eq!(list_f_st, StatusCode::OK);
    assert_eq!(listed_folders.len(), 3);
    assert_eq!(
        listed_folders
            .iter()
            .find(|f| f.id == ng_folder.id)
            .and_then(|f| f.link_status),
        Some(FolderLinkStatus::NotFound)
    );

    let (miss_pf_st, miss_pf): (StatusCode, FolderPreflightReport) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/folders/{}/preflight", ng_folder.id),
        None,
    )
    .await?;
    assert_eq!(miss_pf_st, StatusCode::OK);
    assert_eq!(miss_pf.overall_status, FolderPreflightStatus::Fail);

    // 7. DELETE /api/folders/{id} & backward-compatible DELETE /api/projects/{id}/folders/{fid}
    let (del1_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/folders/{}", git_folder.id),
        None,
    )
    .await?;
    assert_eq!(del1_st, StatusCode::NO_CONTENT);
    assert!(
        init_dir.join("main.rs").is_file(),
        "DELETE must not delete user files"
    );

    let (del2_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/projects/{}/folders/{}", project.id, ng_folder.id),
        None,
    )
    .await?;
    assert_eq!(del2_st, StatusCode::NO_CONTENT);

    let (_, after_del): (StatusCode, Vec<LinkedFolder>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/folders", project.id),
        None,
    )
    .await?;
    assert_eq!(after_del.len(), 1);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ac_spec02_multidoc_import_diff_progress_and_folder_copy() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("flow-data");
    let bin_dir = tmp.path().join("fake-bin");
    let project_dir = tmp.path().join("main-project");
    let rw_folder_dir = tmp.path().join("rw-docs-repo");
    let ro_folder_dir = tmp.path().join("ro-ref-repo");
    let other_project_dir = tmp.path().join("other-project");
    let other_folder_dir = tmp.path().join("other-linked");
    for dir in [
        &bin_dir,
        &project_dir,
        &rw_folder_dir,
        &ro_folder_dir,
        &other_project_dir,
        &other_folder_dir,
    ] {
        tokio::fs::create_dir_all(dir).await?;
    }
    let daemon = start_spec002_daemon(&data_dir, &bin_dir).await?;

    let (p_st, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "MultiDoc Spec Demo".to_owned(),
            description: String::new(),
            root_path: project_dir.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(p_st, StatusCode::CREATED);

    let (op_st, other_project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Other Project".to_owned(),
            description: String::new(),
            root_path: other_project_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(op_st, StatusCode::CREATED);

    // Link ReadWrite, ReadOnly, and other-project folders
    let (rw_st, rw_folder): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(serde_json::to_value(LinkedFolderInput {
            id: None,
            path: rw_folder_dir.clone(),
            label: "Docs Target".to_owned(),
            is_primary_output: false,
            access: FolderAccessMode::ReadWrite,
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: None,
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: None,
            preview_first_start_warned_at_utc_ms: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: None,
            link_status: None,
            confirm_git_init: None,
            asset_rules: None,
        })?),
    )
    .await?;
    assert_eq!(rw_st, StatusCode::CREATED);

    let (ro_st, ro_folder): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        Some(serde_json::to_value(LinkedFolderInput {
            id: None,
            path: ro_folder_dir.clone(),
            label: "ReadOnly Ref".to_owned(),
            is_primary_output: false,
            access: FolderAccessMode::ReadOnly,
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: None,
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: None,
            preview_first_start_warned_at_utc_ms: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: None,
            link_status: None,
            confirm_git_init: None,
            asset_rules: None,
        })?),
    )
    .await?;
    assert_eq!(ro_st, StatusCode::CREATED);

    let (of_st, other_folder): (StatusCode, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", other_project.id),
        Some(serde_json::to_value(LinkedFolderInput {
            id: None,
            path: other_folder_dir,
            label: "Foreign Folder".to_owned(),
            is_primary_output: false,
            access: FolderAccessMode::ReadWrite,
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: None,
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: None,
            preview_first_start_warned_at_utc_ms: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: None,
            link_status: None,
            confirm_git_init: None,
            asset_rules: None,
        })?),
    )
    .await?;
    assert_eq!(of_st, StatusCode::CREATED);

    // 1. Legacy single-doc create still populates fallback documents = [product-spec.md] on GET
    let (leg_st, legacy): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Legacy Single".to_owned(),
            markdown_body: "# Legacy Body\n".to_owned(),
            author_label: None,
            documents: None,
        })?),
    )
    .await?;
    assert_eq!(leg_st, StatusCode::CREATED);
    assert_eq!(
        legacy.versions[0].documents,
        Some(vec![SpecDocument {
            path: "product-spec.md".to_owned(),
            content: "# Legacy Body\n".to_owned(),
        }])
    );

    // 2. Import validation: reject unsafe paths, bad extension, and secret patterns with 422
    for (label, docs) in [
        (
            "traversal",
            vec![SpecDocument {
                path: "../escape.md".to_owned(),
                content: "# bad".to_owned(),
            }],
        ),
        (
            "extension",
            vec![SpecDocument {
                path: "notes.exe".to_owned(),
                content: "# bad".to_owned(),
            }],
        ),
        (
            "secret",
            vec![SpecDocument {
                path: "overview.md".to_owned(),
                content: "OPENAI_API_KEY=sk-proj-1234567890abcdefghijklmnop\n".to_owned(),
            }],
        ),
    ] {
        let (bad_st, bad_err): (StatusCode, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/projects/{}/specs/import", project.id),
            Some(serde_json::to_value(ImportProjectSpecRequest {
                title: format!("Bad {label}"),
                status: None,
                markdown_body: None,
                documents: Some(docs),
                author_label: None,
            })?),
        )
        .await?;
        assert_eq!(
            bad_st,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label}: {bad_err:?}"
        );
        assert!(
            !bad_err.fields.is_empty(),
            "{label} should report field errors"
        );
    }

    // 3. Valid multi-doc import creates v1 Draft and writes nothing outside .prometheon/
    let v1_docs = vec![
        SpecDocument {
            path: "overview.md".to_owned(),
            content: "# Overview\nLine A\nLine B\n".to_owned(),
        },
        SpecDocument {
            path: "api/endpoints.markdown".to_owned(),
            content: "# Endpoints\nGET /health\n".to_owned(),
        },
        SpecDocument {
            path: "notes.txt".to_owned(),
            content: "Legacy notes\n".to_owned(),
        },
    ];
    let (imp_st, imported): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs/import", project.id),
        Some(serde_json::to_value(ImportProjectSpecRequest {
            title: "Imported Multi Spec".to_owned(),
            status: None,
            markdown_body: None,
            documents: Some(v1_docs.clone()),
            author_label: Some("importer".to_owned()),
        })?),
    )
    .await?;
    assert_eq!(imp_st, StatusCode::CREATED);
    assert_eq!(imported.spec.status, ProjectSpecStatus::Draft);
    assert_eq!(imported.spec.current_version, 1);
    assert_eq!(imported.versions[0].author_label, "importer");
    assert_eq!(imported.versions[0].documents.as_ref(), Some(&v1_docs));
    assert_eq!(dir_entry_names(&project_dir)?, vec![".prometheon"]);

    let (get_st, fetched): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/specs/{}", imported.spec.id),
        None,
    )
    .await?;
    assert_eq!(get_st, StatusCode::OK);
    assert_eq!(fetched.versions[0].documents.as_ref(), Some(&v1_docs));

    // 4. PATCH creates v2 with modified, deleted, and added documents
    let v2_docs = vec![
        SpecDocument {
            path: "overview.md".to_owned(),
            content: "# Overview\nLine A\nLine B updated\n".to_owned(),
        },
        SpecDocument {
            path: "api/endpoints.markdown".to_owned(),
            content: "# Endpoints\nGET /health\n".to_owned(),
        },
        SpecDocument {
            path: "design/schema.md".to_owned(),
            content: "# Schema\nTable specs\n".to_owned(),
        },
    ];
    let (upd_st, updated): (StatusCode, ProjectSpecDetail) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/specs/{}", imported.spec.id),
        Some(serde_json::to_value(UpdateProjectSpecRequest {
            title: None,
            status: Some(ProjectSpecStatus::InProgress),
            markdown_body: None,
            author_label: Some("editor".to_owned()),
            documents: Some(v2_docs.clone()),
        })?),
    )
    .await?;
    assert_eq!(upd_st, StatusCode::OK);
    assert_eq!(updated.spec.current_version, 2);
    assert_eq!(updated.versions.len(), 2);
    assert_eq!(updated.versions[1].documents.as_ref(), Some(&v2_docs));

    // 5. GET /api/specs/{id}/versions/{a}/diff/{b}
    let (diff_st, diff): (StatusCode, SpecVersionDiff) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/specs/{}/versions/1/diff/2", imported.spec.id),
        None,
    )
    .await?;
    assert_eq!(diff_st, StatusCode::OK);
    assert_eq!(diff.from_version, 1);
    assert_eq!(diff.to_version, 2);
    assert_eq!(diff.documents.len(), 3);
    assert_eq!(
        diff.documents
            .iter()
            .find(|d| d.path == "design/schema.md")
            .map(|d| d.status),
        Some(DiffFileStatus::Added)
    );
    assert_eq!(
        diff.documents
            .iter()
            .find(|d| d.path == "notes.txt")
            .map(|d| d.status),
        Some(DiffFileStatus::Deleted)
    );
    assert_eq!(
        diff.documents
            .iter()
            .find(|d| d.path == "overview.md")
            .map(|d| d.status),
        Some(DiffFileStatus::Modified)
    );
    assert_eq!(
        send_raw(
            &daemon,
            Method::GET,
            &format!("/api/specs/{}/versions/1/diff/99", imported.spec.id),
            None,
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );

    // 6. GET /api/specs/{id}/progress (suggest_done false -> true)
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let sid = SessionId::generate();
    let card_id = CardId::generate();
    let mut session = Session {
        child_of: None,
        round_team: None,
        first_estimate: None,
        current_estimate: None,
        appetite: None,
        resolved_appetite: None,
        appetite_warned_at_utc_ms: None,
        repeat_state: None,
        stop: None,
        first_version_at_utc_ms: None,
        blocked_by: None,
        breakpoints: None,
        step_mode: None,
        trigger_attribution: None,
        after_restart: None,
        max_parallel_cards: None,
        yolo: None,
        launch_yolo: None,
        id: sid.clone(),
        project_id: Some(project.id.clone()),
        flow_id: None,
        project_name: project.name.clone(),
        title: "Implement Imported Spec".to_owned(),
        brief: "Work on spec".to_owned(),
        status: SessionStatus::Running,
        yolo_enabled: false,
        delivered_round: 0,
        current_round: 1,
        delivery_policy: DeliveryPolicy::AfterEachRoundIntegration,
        commit_author_mode: CommitAuthorMode::KeepAgentName,
        active_turn_id: None,
        linked_run_id: None,
        spec_id: Some(imported.spec.id.clone()),
        spec_version: Some(2),
        skip_spec_turn: None,
        skip_optional_steps: None,
        folder_bindings: None,
        launch_snapshot: None,
        settings_snapshot: None,
        pause_reason: None,
        paused_at_utc_ms: None,
        work_stopped_at_utc_ms: None,
        finishing_runs_count: None,
        finished_by_user_at_utc_ms: None,
        guard_limits: None,
        turns: Vec::new(),
        cards: vec![SessionCard {
            owner_tag: None,
            column_entered_at_utc_ms: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: None,
            preselected: None,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            id: card_id,
            session_id: sid.clone(),
            code: "C-1".to_owned(),
            title: "Build endpoint".to_owned(),
            brief: String::new(),
            acceptance_criteria: None,
            column: BoardColumn::InProgress,
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            author_name: "user".to_owned(),
            round: 1,
            iteration: 1,
            max_iterations: 3,
            size: CardSize::M,
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: 1000,
            stopped_by: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: None,
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
            retest: None,
            asks_read_hash: None,
            asks_changed: None,
        }],
        timeline: Vec::new(),
        assets: Vec::new(),
        created_at_utc_ms: 1000,
        updated_at_utc_ms: 1000,
        protected_documents: None,
        spec_unchecked: None,
        active_nodes: None,
        card_failures: None,
        check_offers: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };
    store.db().create_session(&session).await?;
    sqlx::query("UPDATE sessions SET spec_id = ?1, spec_version = 2 WHERE id = ?2")
        .bind(imported.spec.id.as_str())
        .bind(sid.as_str())
        .execute(store.db().pool())
        .await?;

    let (prog1_st, prog1): (StatusCode, SpecProgressReport) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/specs/{}/progress", imported.spec.id),
        None,
    )
    .await?;
    assert_eq!(prog1_st, StatusCode::OK);
    assert_eq!(prog1.linked_sessions.len(), 1);
    assert_eq!(prog1.card_counts.in_progress, 1);
    assert!(!prog1.all_sessions_completed);
    assert!(!prog1.suggest_done);

    session.status = SessionStatus::Completed;
    session.cards[0].column = BoardColumn::Done;
    session.updated_at_utc_ms = 2000;
    store.db().update_session(&session, 1000).await?;

    let (prog2_st, prog2): (StatusCode, SpecProgressReport) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/specs/{}/progress", imported.spec.id),
        None,
    )
    .await?;
    assert_eq!(prog2_st, StatusCode::OK);
    assert_eq!(prog2.card_counts.done, 1);
    assert_eq!(prog2.non_done_cards, 0);
    assert!(prog2.all_sessions_completed);
    assert!(prog2.suggest_done);

    // 7. POST /api/specs/{id}/copy-to-project targeting writable vs ReadOnly vs foreign/missing folders
    let (ro_copy_st, ro_copy_err): (StatusCode, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/specs/{}/copy-to-project", imported.spec.id),
        Some(serde_json::to_value(CopySpecToProjectRequest {
            version: None,
            folder_id: Some(ro_folder.id.clone()),
        })?),
    )
    .await?;
    assert_eq!(ro_copy_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        ro_copy_err
            .fields
            .iter()
            .any(|f| f.field == "folder_id" && f.code == "folder_read_only"),
        "expected folder_read_only, got {ro_copy_err:?}"
    );
    assert!(!ro_folder_dir.join("docs").exists());

    for bad_fid in ["fld_nonexistent", other_folder.id.as_str()] {
        let (bad_copy_st, bad_copy_err): (StatusCode, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/specs/{}/copy-to-project", imported.spec.id),
            Some(serde_json::to_value(CopySpecToProjectRequest {
                version: None,
                folder_id: Some(bad_fid.to_owned()),
            })?),
        )
        .await?;
        assert_eq!(bad_copy_st, StatusCode::UNPROCESSABLE_ENTITY, "{bad_fid}");
        assert!(
            bad_copy_err.fields.iter().any(|f| f.field == "folder_id"),
            "{bad_fid}: {bad_copy_err:?}"
        );
    }

    let (rw_copy_st, rw_copied): (StatusCode, CopySpecToProjectResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/specs/{}/copy-to-project", imported.spec.id),
        Some(serde_json::to_value(CopySpecToProjectRequest {
            version: Some(2),
            folder_id: Some(rw_folder.id.clone()),
        })?),
    )
    .await?;
    assert_eq!(rw_copy_st, StatusCode::OK);
    assert_eq!(rw_copied.version, 2);
    assert_eq!(rw_copied.written_path, rw_folder.path.join("docs"));
    assert_eq!(
        tokio::fs::read_to_string(rw_folder.path.join("docs/overview.md")).await?,
        "# Overview\nLine A\nLine B updated\n"
    );
    assert_eq!(
        tokio::fs::read_to_string(rw_folder.path.join("docs/api/endpoints.markdown")).await?,
        "# Endpoints\nGET /health\n"
    );
    assert_eq!(
        tokio::fs::read_to_string(rw_folder.path.join("docs/design/schema.md")).await?,
        "# Schema\nTable specs\n"
    );
    let expected_total_bytes: u64 = v2_docs
        .iter()
        .map(|d| u64::try_from(d.content.len()).unwrap_or(0))
        .sum();
    assert_eq!(rw_copied.bytes_written, expected_total_bytes);

    daemon.shutdown().await;
    Ok(())
}
