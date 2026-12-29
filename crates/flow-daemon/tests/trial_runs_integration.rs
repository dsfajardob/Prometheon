#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentNotRunnableReason, AgentProfile, AgentRuntimeConfig, ApiErrorEnvelope,
    CliProviderDetector, FlowGraph, FlowId, FlowNode, FlowValue, GitSnapshot, HarnessDetection,
    HarnessId, InvocationBudgets, LoginState, NodeId, NodeKind, NodePosition, OutputContract,
    RunDetailsResponse, RunId, RunStatus, StartRunResponse, ToolPermissions, TrialRunSummary,
    TrialRunView, ValidationError, WORKSPACE_DIR_NAME, WorkspacePaths, default_ports_for_kind,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::{
    TRIAL_AGENT_NODE_ID, bind_flow_graph, trial_flow, validate_authored_flow, validate_flow,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tokio::process::Command;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct TrialFakeDetector {
    claude_bin: PathBuf,
    codex_bin: PathBuf,
}

#[async_trait]
impl CliProviderDetector for TrialFakeDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let mk = |id: &str, bin: Option<PathBuf>| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: bin.is_some(),
            version: bin.as_ref().map(|_| "1.0.0-fake".to_owned()),
            resolved_path: bin,
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        vec![
            mk("ClaudeCode", Some(self.claude_bin.clone())),
            mk("Codex", Some(self.codex_bin.clone())),
            mk("Pi", None),
        ]
    }
}

fn write_exec(path: &Path, body: &str) -> TestResult {
    std::fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

async fn boot_trial_daemon(data_dir: &Path) -> TestResult<(RunningDaemon, TempDir)> {
    let bin_dir = TempDir::new()?;
    let fixture = std::fs::canonicalize(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let fx = fixture.to_string_lossy();
    let claude_bin = bin_dir.path().join("claude");
    write_exec(
        &claude_bin,
        &format!("#!/usr/bin/env sh\nexec node '{fx}' --provider claude \"$@\"\n"),
    )?;
    let codex_bin = bin_dir.path().join("codex");
    write_exec(
        &codex_bin,
        &format!(
            "#!/usr/bin/env sh\nset -e\nout=\"$(node '{fx}' --provider codex \"$@\")\"\ngit add -A\ngit commit -q -m 'agent trial commit'\nprintf '%s\\n' \"$out\"\n"
        ),
    )?;
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(TrialFakeDetector {
            claude_bin,
            codex_bin,
        }),
    )
    .await?;
    Ok((daemon, bin_dir))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    payload: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let body = match payload {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&v)?)
        }
        None => Body::empty(),
    };
    let resp = daemon.router().oneshot(builder.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?;
    Ok((status, serde_json::from_slice(&bytes)?))
}

async fn run_git(cwd: &Path, args: &[&str]) -> TestResult<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(key);
    }
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await??;
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

async fn create_agent(
    daemon: &RunningDaemon,
    name: &str,
    provider: &str,
    model: &str,
    contract: OutputContract,
) -> TestResult<AgentProfile> {
    let (st, profile) = send_json(
        daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": name,
            "role": "Engineer",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": provider,
                "model": model,
                "system_prompt": "Trial system",
                "main_prompt": "Default main",
                "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] }
            },
            "output_contract": contract,
            "budgets": { "timeout_secs": 30 }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok(profile)
}

async fn wait_for_trial(daemon: &RunningDaemon, run_id: &RunId) -> TestResult<TrialRunView> {
    for _ in 0..150 {
        let (st, view): (_, TrialRunView) =
            send_json(daemon, Method::GET, &format!("/api/trials/{run_id}"), None).await?;
        assert_eq!(st, StatusCode::OK);
        if matches!(
            view.run.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            return Ok(view);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(format!("trial '{run_id}' timed out").into())
}

fn list_user_files(root: &Path) -> TestResult<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != ".git" && name != WORKSPACE_DIR_NAME {
            out.push((name, std::fs::read(entry.path())?));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn list_data_files(base: &Path, dir: &Path, acc: &mut BTreeSet<String>) -> TestResult {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            list_data_files(base, &path, acc)?;
        } else {
            let rel = path
                .strip_prefix(base)?
                .to_string_lossy()
                .replace('\\', "/");
            if !rel.starts_with("state.db") {
                acc.insert(rel);
            }
        }
    }
    Ok(())
}

async fn state_db_snapshot(daemon: &RunningDaemon) -> TestResult<(BTreeSet<String>, Vec<String>)> {
    let tables = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(daemon.state().db.pool())
    .await?
    .into_iter()
    .map(|r| r.try_get::<String, _>("name"))
    .collect::<Result<BTreeSet<_>, _>>()?;
    let ws: Vec<String> =
        sqlx::query_scalar("SELECT root_path FROM workspaces ORDER BY root_path ASC")
            .fetch_all(daemon.state().db.pool())
            .await?;
    Ok((tables, ws))
}

#[tokio::test]
async fn launch_isolation_contracts_and_hc8_in_git_and_plain_workspaces() -> TestResult {
    let (data_tmp, git_ws, plain_ws) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (daemon, _bins) = boot_trial_daemon(data_tmp.path()).await?;

    for args in [
        &["init"][..],
        &["config", "--local", "user.name", "Alice"],
        &["config", "--local", "user.email", "alice@example.com"],
        &["config", "--local", "commit.gpgsign", "false"],
    ] {
        run_git(git_ws.path(), args).await?;
    }
    std::fs::write(git_ws.path().join("README.md"), "# User Repo\n")?;
    run_git(git_ws.path(), &["add", "README.md"]).await?;
    run_git(git_ws.path(), &["commit", "-m", "user init"]).await?;
    std::fs::write(git_ws.path().join("draft.txt"), "keep untouched")?;
    std::fs::write(plain_ws.path().join("notes.txt"), "plain folder file")?;

    let code_contract = OutputContract::Code {
        check_command: None,
    };
    let pass_code = create_agent(
        &daemon,
        "Committer",
        "Codex",
        "gpt-5.4",
        code_contract.clone(),
    )
    .await?;
    let fail_code = create_agent(
        &daemon,
        "Dirty",
        "ClaudeCode",
        "claude-sonnet-4-6",
        code_contract,
    )
    .await?;

    let (tables_before, ws_before) = state_db_snapshot(&daemon).await?;
    let mut data_before = BTreeSet::new();
    list_data_files(data_tmp.path(), data_tmp.path(), &mut data_before)?;
    assert!(!tables_before.contains("trial_runs"));

    let git_snap_before = (
        run_git(git_ws.path(), &["rev-parse", "HEAD"]).await?,
        run_git(git_ws.path(), &["for-each-ref"]).await?,
        run_git(git_ws.path(), &["status", "--porcelain"]).await?,
        list_user_files(git_ws.path())?,
    );
    let plain_files_before = list_user_files(plain_ws.path())?;

    let (st, started_pass): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/test", pass_code.id),
        Some(json!({ "workspace_root": git_ws.path(), "brief": "Implement feature X" })),
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);
    let pass_view = wait_for_trial(&daemon, &started_pass.run_id).await?;
    assert_eq!(
        (&pass_view.agent_id, pass_view.brief.as_str()),
        (&pass_code.id, "Implement feature X")
    );
    assert_eq!(
        (pass_view.run.summary.status, pass_view.run.result_branches),
        (RunStatus::Succeeded, None)
    );
    assert!(
        pass_view
            .output_check
            .as_ref()
            .is_some_and(flow_contracts::OutputCheckResult::passed)
    );
    // A test run spends real tokens: its usage is recorded, marked as a trial (FTR-USAGE).
    let store = daemon.state().workspaces.open(git_ws.path()).await?;
    let sources: Vec<String> =
        sqlx::query_scalar("SELECT source FROM usage_records WHERE run_id = ?1")
            .bind(started_pass.run_id.as_str())
            .fetch_all(store.db().pool())
            .await?;
    assert!(
        !sources.is_empty() && sources.iter().all(|s| s == "trial"),
        "{sources:?}"
    );
    assert!(
        pass_view
            .run
            .nodes
            .iter()
            .any(|n| n.node_id.as_str() == "trial_agent" && n.log_asset.is_some())
    );

    let scratch = WorkspacePaths::of(git_ws.path())
        .trial_repo(&started_pass.run_id)
        .ok_or("repo")?;
    assert_eq!(
        run_git(&scratch, &["config", "--local", "user.email"]).await?,
        "trial@prometheon.local"
    );

    let (st_fail, started_fail): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/agents/{}/test", fail_code.id),
        Some(json!({ "workspace_root": plain_ws.path(), "brief": "Leave dirty tree" })),
    )
    .await?;
    assert_eq!(st_fail, StatusCode::ACCEPTED);
    let fail_check = wait_for_trial(&daemon, &started_fail.run_id)
        .await?
        .output_check
        .ok_or("check")?;
    assert!(!fail_check.passed() && fail_check.findings.len() == 2);

    assert_eq!(
        (
            run_git(git_ws.path(), &["rev-parse", "HEAD"]).await?,
            run_git(git_ws.path(), &["for-each-ref"]).await?,
            run_git(git_ws.path(), &["status", "--porcelain"]).await?,
            list_user_files(git_ws.path())?,
        ),
        git_snap_before
    );
    assert_eq!(list_user_files(plain_ws.path())?, plain_files_before);
    assert!(!WorkspacePaths::of(git_ws.path()).worktrees.exists());

    let mut data_after = BTreeSet::new();
    list_data_files(data_tmp.path(), data_tmp.path(), &mut data_after)?;
    assert_eq!(
        state_db_snapshot(&daemon).await?,
        (tables_before, ws_before)
    );
    assert_eq!(data_after, data_before);
    Ok(())
}

#[tokio::test]
async fn validation_errors_404_422_and_non_trial_run_404() -> TestResult {
    let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
    let (daemon, _bins) = boot_trial_daemon(data_tmp.path()).await?;

    let ready = create_agent(
        &daemon,
        "Ready",
        "ClaudeCode",
        "claude-sonnet-4-6",
        OutputContract::Any,
    )
    .await?;
    let mut uninstalled = ready.clone();
    uninstalled.id = AgentId::from("agt_uninstalled_pi");
    uninstalled.name = "PiTrial".to_owned();
    if let AgentRuntimeConfig::CliHarness {
        ref mut provider, ..
    } = uninstalled.runtime
    {
        *provider = HarnessId::new("Pi");
    }
    daemon
        .state()
        .db
        .create_agent_with_hash(&uninstalled, "seed")
        .await?;
    let mut local = ready.clone();
    local.id = AgentId::from("agt_local_model");
    local.name = "LocalTrial".to_owned();
    if let AgentRuntimeConfig::CliHarness { ref mut model, .. } = local.runtime {
        "local/qwen3-coder".clone_into(model);
    }
    daemon
        .state()
        .db
        .create_agent_with_hash(&local, "seed")
        .await?;

    let missing_ws = ws_tmp.path().join("missing-dir");
    for (aid, body, exp_status, exp_code) in [
        (
            "agt_unknown",
            json!({ "workspace_root": ws_tmp.path(), "brief": "hi" }),
            StatusCode::NOT_FOUND,
            None,
        ),
        (
            ready.id.as_str(),
            json!({ "workspace_root": ws_tmp.path(), "brief": " \n " }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("required"),
        ),
        (
            ready.id.as_str(),
            json!({ "workspace_root": missing_ws, "brief": "hi" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("invalid_directory"),
        ),
        (
            ready.id.as_str(),
            json!({ "workspace_root": "rel/path", "brief": "hi" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("invalid_directory"),
        ),
        (
            uninstalled.id.as_str(),
            json!({ "workspace_root": ws_tmp.path(), "brief": "hi" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("provider_not_installed"),
        ),
        (
            local.id.as_str(),
            json!({ "workspace_root": ws_tmp.path(), "brief": "hi" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("local_server_not_configured"),
        ),
    ] {
        let (st, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/agents/{aid}/test"),
            Some(body),
        )
        .await?;
        assert_eq!(st, exp_status);
        if let Some(code) = exp_code {
            assert!(err.fields.iter().any(|f| f.code == code), "{err:?}");
        }
    }

    let kind = NodeKind::Input {
        value: FlowValue::Workspace(GitSnapshot {
            repo_root: ws_tmp.path().to_path_buf(),
            commit_sha: String::new(),
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        }),
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let flow = FlowGraph {
        id: FlowId::from("flw_plain"),
        name: "Plain".to_owned(),
        description: String::new(),
        nodes: vec![FlowNode {
            id: NodeId::from("in_ws"),
            label: "WS".to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }],
        edges: Vec::new(),
        ui_meta: None,
    };
    let (st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_plain",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, run): (_, StartRunResponse) =
        send_json(&daemon, Method::POST, "/api/flows/flw_plain/runs", None).await?;
    let (run_st, _): (_, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run.run_id),
        None,
    )
    .await?;
    assert_eq!(run_st, StatusCode::OK);
    let (trial_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/trials/{}", run.run_id),
        None,
    )
    .await?;
    assert_eq!(trial_st, StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test]
async fn list_newest_first_and_retention_prunes_beyond_ten_scratch_repos() -> TestResult {
    let (data_tmp, ws_tmp) = (TempDir::new()?, TempDir::new()?);
    let (daemon, _bins) = boot_trial_daemon(data_tmp.path()).await?;

    let pass_agent = create_agent(
        &daemon,
        "TextPass",
        "ClaudeCode",
        "claude-sonnet-4-6",
        OutputContract::Text {
            expected_files: vec!["agent-output.md".to_owned()],
        },
    )
    .await?;
    let fail_agent = create_agent(
        &daemon,
        "TextFail",
        "ClaudeCode",
        "claude-sonnet-4-6",
        OutputContract::Text {
            expected_files: vec!["missing.md".to_owned()],
        },
    )
    .await?;

    let mut ids = Vec::with_capacity(11);
    for idx in 0..11 {
        let target = if idx == 0 { &fail_agent } else { &pass_agent };
        let (st, started): (_, StartRunResponse) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/agents/{}/test", target.id),
            Some(json!({ "workspace_root": ws_tmp.path(), "brief": format!("Trial #{idx}") })),
        )
        .await?;
        assert_eq!(st, StatusCode::ACCEPTED);
        wait_for_trial(&daemon, &started.run_id).await?;
        ids.push(started.run_id);
    }

    let ws_paths = WorkspacePaths::of(ws_tmp.path());
    assert!(!ws_paths.trial_repo(&ids[0]).ok_or("r0")?.exists());
    for recent in &ids[1..] {
        assert!(ws_paths.trial_repo(recent).ok_or("r")?.exists());
    }
    assert_eq!(std::fs::read_dir(ws_paths.root.join("trials"))?.count(), 10);

    let ws_q = ws_tmp.path().to_string_lossy().replace('/', "%2F");
    let (_, fail_rows): (_, Vec<TrialRunSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/trials?workspace_root={ws_q}", fail_agent.id),
        None,
    )
    .await?;
    assert_eq!(fail_rows.len(), 1);
    assert_eq!(
        (&fail_rows[0].run_id, fail_rows[0].passed),
        (&ids[0], Some(false))
    );

    let (_, pass_rows): (_, Vec<TrialRunSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/trials?workspace_root={ws_q}", pass_agent.id),
        None,
    )
    .await?;
    let expected: Vec<RunId> = ids[1..].iter().rev().cloned().collect();
    assert_eq!(
        pass_rows
            .iter()
            .map(|r| r.run_id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(pass_rows.iter().all(|r| r.passed == Some(true)));
    Ok(())
}

#[test]
fn trial_flow_validates_binds_brief_and_reports_typed_binder_errors() {
    let aid = AgentId::from("agt_trial_unit");
    let brief = "Check edge cases in parser";
    let authored = trial_flow(&aid, brief);
    assert!(validate_authored_flow(&authored).is_ok());

    let profile = AgentProfile {
        id: aid.clone(),
        project_id: None,
        name: "Reviewer".to_owned(),
        role: "Review".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: None,
            system_prompt: "Be concise.".to_owned(),
            main_prompt: "Replaced by trial brief".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: std::num::NonZeroU32::MIN,
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        created_at_utc_ms: 0,
        updated_at_utc_ms: 0,
        loop_guard: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };
    let agents = std::collections::BTreeMap::from([(aid.clone(), profile)]);
    let installed = vec![HarnessDetection {
        harness_id: HarnessId::new("ClaudeCode"),
        installed: true,
        version: Some("1.0".to_owned()),
        resolved_path: Some("/bin/claude".into()),
        login: LoginState::SignedIn,
        checked_versions: None,
        checked_version_notice: None,
    }];
    let reg = DefaultHarnessRegistry::default();

    let bound = bind_flow_graph(
        authored.clone(),
        Path::new("/ws"),
        None,
        None,
        &agents,
        &installed,
        &reg,
        None,
        flow_engine::RunAgentChanges::default(),
    );
    assert!(bound.as_ref().is_ok_and(|g| {
        validate_flow(g).is_ok()
            && g.nodes.iter().any(|n| {
                matches!(
                    &n.kind,
                    NodeKind::Harness { prompt_template, agent_id: Some(id), .. }
                        if prompt_template == brief && id == &aid
                )
            })
    }));
    assert_eq!(
        bind_flow_graph(
            authored.clone(),
            Path::new("/ws"),
            None,
            None,
            &std::collections::BTreeMap::new(),
            &installed,
            &reg,
            None,
            flow_engine::RunAgentChanges::default(),
        ),
        Err(vec![ValidationError::UnknownAgent {
            node_id: NodeId::from(TRIAL_AGENT_NODE_ID),
            agent_id: aid.clone(),
        }]),
    );
    assert_eq!(
        bind_flow_graph(
            authored,
            Path::new("/ws"),
            None,
            None,
            &agents,
            &[],
            &reg,
            None,
            flow_engine::RunAgentChanges::default(),
        ),
        Err(vec![ValidationError::AgentNotRunnable {
            node_id: NodeId::from(TRIAL_AGENT_NODE_ID),
            agent_id: aid,
            reason: AgentNotRunnableReason::HarnessNotInstalled {
                harness_id: HarnessId::new("ClaudeCode"),
            },
        }]),
    );
}
