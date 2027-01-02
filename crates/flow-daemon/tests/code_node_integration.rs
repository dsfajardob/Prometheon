#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::BTreeMap,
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
    AssetKind, AssetStore, Blake3Hash, CliProviderDetector, CodeLanguage, CodeNodeTestRunRequest,
    CodeNodeTestRunResponse, ContractError, EdgeInteraction, EdgeKind, EntityVersionSummary,
    FlowCodeBindingDef, FlowConfigFile, FlowEdge, FlowEndpointNodeDef, FlowGraph, FlowGraphUiMeta,
    FlowId, FlowInputBindingDef, FlowInputMediaKind, FlowNode, FlowNodeUiMeta, FlowRoundDef,
    FlowTurnDef, FlowValue, GitSnapshot, HarnessAdapter, HarnessDetection, HarnessOutcome,
    HarnessRequest, ImportFlowResponse, NodeExecutionRequest, NodeExecutor, NodeId, NodeKind,
    NodePosition, NodeRunStatus, OutputKind, PortId, RawLogChunk, RunDetailsResponse, RunEvent,
    RunEventSink, RunId, RunStatus, StartRunResponse, StepId, WorkspacePaths, WorktreeDriver,
    default_ports_for_kind, ports,
};
use flow_daemon::{CodeExecutor, DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, RunExecutionReport,
    executors::{LeaseTrackingWorktreeDriver, NodeKindKey},
};
use flow_git_cas::{FsAssetStore, GitWorktreeDriver};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tempfile::TempDir;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct EmptyDetector;

#[async_trait]
impl CliProviderDetector for EmptyDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

struct UnusedHarnessAdapter;

#[async_trait]
impl HarnessAdapter for UnusedHarnessAdapter {
    async fn execute(
        &self,
        _req: HarnessRequest,
        _log_tx: tokio::sync::mpsc::Sender<RawLogChunk>,
        _cancel: CancellationToken,
    ) -> flow_contracts::ContractResult<HarnessOutcome> {
        Err(ContractError::Harness(
            "UnusedHarnessAdapter must never be called for Code nodes".to_owned(),
        ))
    }
}

#[derive(Default)]
struct RecordingEventSink {
    events: Mutex<Vec<RunEvent>>,
}

#[async_trait]
impl RunEventSink for RecordingEventSink {
    async fn emit(&self, event: RunEvent) {
        self.events.lock().await.push(event);
    }
}

impl RecordingEventSink {
    async fn events(&self) -> Vec<RunEvent> {
        self.events.lock().await.clone()
    }
}

fn install_fake_uv_shim(bin_dir: &Path) -> TestResult<PathBuf> {
    std::fs::create_dir_all(bin_dir)?;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-uv.mjs");
    let fixture_str = fixture.to_string_lossy();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shim = bin_dir.join("uv");
        let escaped = fixture_str.replace('\'', "'\\''");
        std::fs::write(
            &shim,
            format!("#!/usr/bin/env sh\nexec node '{escaped}' \"$@\"\n"),
        )?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        Ok(shim)
    }
    #[cfg(windows)]
    {
        let shim = bin_dir.join("uv.cmd");
        std::fs::write(&shim, format!("@node \"{fixture_str}\" %*\r\n"))?;
        Ok(shim)
    }
}

async fn run_git_checked(cwd: &Path, args: &[&str]) -> TestResult<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C").arg(cwd).args(args).stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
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
    let out = cmd.output().await?;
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

async fn init_git_repo(repo_dir: &Path) -> TestResult<String> {
    std::fs::create_dir_all(repo_dir)?;
    run_git_checked(repo_dir, &["init", "-b", "main"]).await?;
    std::fs::write(repo_dir.join("tracked.txt"), "initial-content\n")?;
    run_git_checked(repo_dir, &["add", "-A"]).await?;
    run_git_checked(
        repo_dir,
        &[
            "-c",
            "user.name=User",
            "-c",
            "user.email=user@local",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial commit",
        ],
    )
    .await?;
    run_git_checked(repo_dir, &["rev-parse", "HEAD"]).await
}

async fn make_git_driver(
    db_path: &Path,
    asset_store: Arc<dyn AssetStore>,
) -> TestResult<Arc<LeaseTrackingWorktreeDriver>> {
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(db_path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await?;
    let raw = Arc::new(GitWorktreeDriver::new(pool, asset_store));
    raw.init_schema().await?;
    Ok(Arc::new(LeaseTrackingWorktreeDriver::new(raw)))
}

#[allow(clippy::too_many_arguments)]
fn make_code_node(
    id: &str,
    label: &str,
    language: CodeLanguage,
    script: &str,
    output_kind: OutputKind,
    writes_code: bool,
    timeout_secs: u32,
    env_names: Vec<&str>,
    reviewed: bool,
) -> FlowNode {
    let kind = NodeKind::Code {
        language,
        script: script.to_owned(),
        output_kind,
        writes_code,
        timeout_secs,
        env_names: env_names.into_iter().map(str::to_owned).collect(),
        reviewed,
        data_fields: None,
        program: None,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn make_start_node(id: &str) -> FlowNode {
    let kind = NodeKind::Start {};
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: "Start".to_owned(),
        kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn make_edge(id: &str, src: &str, src_port: &str, dst: &str, dst_port: &str) -> FlowEdge {
    FlowEdge {
        id: id.to_owned(),
        source_node: NodeId::from(src),
        source_port: PortId::from(src_port),
        target_node: NodeId::from(dst),
        target_port: PortId::from(dst_port),
        kind: EdgeKind::Forward,
        when: None,
        interaction: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?.to_vec();
    let parsed: T = serde_json::from_slice(&bytes)?;
    Ok((status, parsed))
}

#[tokio::test]
async fn python_and_shell_execution_with_env_isolation_and_daemon_run() -> TestResult {
    if std::env::var_os("PROMETHEON_CODE_EXEC_CHILD").is_none() {
        let shim_tmp = TempDir::new()?;
        let uv_shim = install_fake_uv_shim(shim_tmp.path())?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "python_and_shell_execution_with_env_isolation_and_daemon_run",
                "--nocapture",
            ])
            .env("PROMETHEON_CODE_EXEC_CHILD", "1")
            .env("FLOW_UV_BIN", &uv_shim)
            .env("PROMETHEON_CODE_ALLOWED", "allowed-value")
            .env("PROMETHEON_CODE_UNLISTED_VAR", "must-not-inherit")
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "child failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        return Ok(());
    }

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_root = tmp.path().join("workspace");
    let head_sha = init_git_repo(&ws_root).await?;

    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir,
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(EmptyDetector),
    )
    .await?;

    let py_node = make_code_node(
        "py_check",
        "Python Analyzer",
        CodeLanguage::Python,
        "# fake-uv: check-env=PROMETHEON_CODE_ALLOWED,PROMETHEON_CODE_UNLISTED_VAR\n# fake-uv: stderr-chunk=py-stderr-line\n",
        OutputKind::Data,
        false,
        30,
        vec!["PROMETHEON_CODE_ALLOWED"],
        true,
    );

    #[cfg(unix)]
    let sh_script = r#"
cat >/dev/null
printf 'shell-stderr-line\n' >&2
if [ -n "${PROMETHEON_CODE_UNLISTED_VAR:-}" ]; then
  echo '{"verdict":"fail","brief":"leaked"}'
  exit 1
fi
printf '{"verdict":"pass","allowed":"%s","brief":"shell ok"}\n' "${PROMETHEON_CODE_ALLOWED:-}"
"#;
    #[cfg(windows)]
    let sh_script = "@echo off\r\n>&2 echo shell-stderr-line\r\nif defined PROMETHEON_CODE_UNLISTED_VAR (exit /b 1)\r\necho {\"verdict\":\"pass\",\"allowed\":\"%PROMETHEON_CODE_ALLOWED%\",\"brief\":\"shell ok\"}\r\n";

    let sh_node = make_code_node(
        "sh_check",
        "Shell Verifier",
        CodeLanguage::Shell,
        sh_script,
        OutputKind::Verdict,
        false,
        30,
        vec!["PROMETHEON_CODE_ALLOWED"],
        true,
    );

    let flow = FlowGraph {
        id: FlowId::from("code-env-flow"),
        name: "Code Env Flow".to_owned(),
        description: String::new(),
        nodes: vec![make_start_node("start"), py_node, sh_node],
        edges: vec![
            make_edge(
                "e1",
                "start",
                ports::START_OUT,
                "py_check",
                ports::HARNESS_IN_PROMPT,
            ),
            make_edge(
                "e2",
                "py_check",
                ports::HARNESS_OUT_RESULT,
                "sh_check",
                ports::HARNESS_IN_FEEDBACK,
            ),
        ],
        ui_meta: None,
    };

    let (create_st, created_flow): (StatusCode, Value) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(
        create_st,
        StatusCode::CREATED,
        "create_flow: {created_flow}"
    );

    let (st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/flows/{}/runs", flow.id),
        Some(json!({
            "workspace_root": ws_root,
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);

    let mut run_view: Option<Value> = None;
    let mut last_body: Option<Value> = None;
    for _ in 0..200 {
        let (gst, body): (StatusCode, Value) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        assert_eq!(gst, StatusCode::OK);
        let status = body.pointer("/summary/status").and_then(Value::as_str);
        if matches!(status, Some("Succeeded" | "Failed" | "Cancelled")) {
            run_view = Some(body);
            break;
        }
        last_body = Some(body);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let view = run_view.ok_or_else(|| format!("daemon run timed out: {last_body:?}"))?;
    assert_eq!(
        view.pointer("/summary/status").and_then(Value::as_str),
        Some("Succeeded")
    );
    assert_eq!(
        view.pointer("/summary/total_tokens/input_tokens")
            .and_then(Value::as_u64),
        Some(0)
    );
    assert_eq!(
        view.pointer("/summary/total_tokens/output_tokens")
            .and_then(Value::as_u64),
        Some(0)
    );

    let nodes = view
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("missing nodes")?;
    let py_snap = nodes
        .iter()
        .find(|n| n.get("node_id").and_then(Value::as_str) == Some("py_check"))
        .ok_or("missing py_check node")?;
    assert_eq!(
        py_snap
            .pointer("/outputs/result/Json/output/env_present/PROMETHEON_CODE_ALLOWED")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        py_snap
            .pointer("/outputs/result/Json/output/env_present/PROMETHEON_CODE_UNLISTED_VAR")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        py_snap
            .pointer("/outputs/result/Json/output/echo_stdin/node_id")
            .and_then(Value::as_str),
        Some("py_check")
    );
    let py_log_hash = py_snap
        .pointer("/log_asset/hash")
        .and_then(Value::as_str)
        .ok_or("py_check missing sealed stderr log_asset")?;
    let log_path = FsAssetStore::new(&WorkspacePaths::of(&ws_root).assets)
        .blob_path(&Blake3Hash::new(py_log_hash.to_owned()))?;
    let log_bytes = tokio::fs::read(log_path).await?;
    assert!(String::from_utf8_lossy(&log_bytes).contains("py-stderr-line"));

    let sh_snap = nodes
        .iter()
        .find(|n| n.get("node_id").and_then(Value::as_str) == Some("sh_check"))
        .ok_or("missing sh_check node")?;
    assert_eq!(
        sh_snap
            .pointer("/outputs/result/Json/verdict")
            .and_then(Value::as_str),
        Some("pass")
    );
    assert_eq!(
        sh_snap
            .pointer("/outputs/result/Json/allowed")
            .and_then(Value::as_str),
        Some("allowed-value")
    );
    assert_eq!(
        run_git_checked(&ws_root, &["rev-parse", "HEAD"]).await?,
        head_sha
    );
    Ok(())
}

#[tokio::test]
async fn immediate_failure_without_retry_on_exit_invalid_stdout_and_timeout() -> TestResult {
    let tmp = TempDir::new()?;
    let uv_shim = install_fake_uv_shim(&tmp.path().join("bin"))?;
    let ws_root = tmp.path().join("ws");
    let ws_paths = WorkspacePaths::of(&ws_root);
    let asset_store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
    let lease_tracker =
        make_git_driver(&tmp.path().join("leases.db"), Arc::clone(&asset_store)).await?;
    let sink = Arc::new(RecordingEventSink::default());

    let exec = CodeExecutor::new(
        Arc::clone(&lease_tracker),
        Arc::clone(&asset_store),
        Arc::clone(&sink) as Arc<dyn RunEventSink>,
        false,
        None,
    )
    .with_uv_bin(&uv_shim)
    .with_grace_period_ms(100);

    // 1. Non-zero exit runs exactly once (no retry) and seals stderr.
    let counter_file = tmp.path().join("run_count.txt");
    #[cfg(unix)]
    let fail_script = format!(
        "printf 'x' >> '{}'\nprintf 'boom-stderr\\n' >&2\nexit 7\n",
        counter_file.display()
    );
    #[cfg(windows)]
    let fail_script = format!(
        "<nul set /p =x>>\"{}\"\r\n>&2 echo boom-stderr\r\nexit /b 7\r\n",
        counter_file.display()
    );
    let fail_node = make_code_node(
        "fail_once",
        "Fail Once",
        CodeLanguage::Shell,
        &fail_script,
        OutputKind::Data,
        false,
        10,
        vec![],
        true,
    );
    let res = exec
        .execute(NodeExecutionRequest::new(
            RunId::from("run-fail"),
            ws_paths.clone(),
            fail_node,
            1,
            BTreeMap::new(),
            CancellationToken::new(),
            None,
        ))
        .await?;
    assert!(res.failure.is_some());
    assert_eq!(std::fs::read_to_string(&counter_file)?, "x");
    let log_handle = res
        .log_asset
        .ok_or("expected stderr log_asset on failure")?;
    assert_eq!(log_handle.kind, AssetKind::Log);
    assert!(
        tokio::fs::read_to_string(asset_store.blob_path(&log_handle.hash)?)
            .await?
            .contains("boom-stderr")
    );

    // 2. Invalid stdout JSON fails immediately without retry.
    let invalid_node = make_code_node(
        "bad_json",
        "Bad JSON",
        CodeLanguage::Python,
        "# fake-uv: write-marker=bad_json_ran.txt\n# fake-uv: raw-stdout=not-json\n",
        OutputKind::Verdict,
        true,
        10,
        vec![],
        true,
    );
    let bad_res = exec
        .execute(NodeExecutionRequest::new(
            RunId::from("run-bad-json"),
            ws_paths.clone(),
            invalid_node,
            1,
            BTreeMap::new(),
            CancellationToken::new(),
            None,
        ))
        .await?;
    assert!(bad_res.failure.is_some());
    assert!(bad_res.log_asset.is_some());

    // 3. Timeout kills the entire process tree (including SIGTERM-ignoring child + grandchild).
    let pid_file = tmp.path().join("pids.json");
    let timeout_script = format!(
        "# fake-uv: ignore-sigterm\n# fake-uv: spawn-grandchild-pid-file={}\n# fake-uv: stderr-chunk=timed-out-stderr\n# fake-uv: sleep-ms=30000\n",
        pid_file.display()
    );
    let timeout_node = make_code_node(
        "slow_code",
        "Slow Code",
        CodeLanguage::Python,
        &timeout_script,
        OutputKind::Data,
        false,
        1,
        vec![],
        true,
    );
    let timeout_res = exec
        .execute(NodeExecutionRequest::new(
            RunId::from("run-timeout"),
            ws_paths,
            timeout_node,
            1,
            BTreeMap::new(),
            CancellationToken::new(),
            None,
        ))
        .await?;
    assert!(timeout_res.failure.is_some());
    let pids: Value = serde_json::from_str(&std::fs::read_to_string(&pid_file)?)?;
    let grandchild_pid = u32::try_from(
        pids.get("grandchild_pid")
            .and_then(Value::as_u64)
            .ok_or("missing grandchild_pid")?,
    )?;
    assert!(grandchild_pid > 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!flow_harnesses::is_process_alive(grandchild_pid));

    let events = sink.events().await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, RunEvent::NodeLogSealed { .. }))
    );
    Ok(())
}

#[tokio::test]
async fn worktree_write_control_discard_vs_attributed_commit_and_nongit_in_place() -> TestResult {
    let tmp = TempDir::new()?;

    // A. Without Git, a read-only node runs in the folder itself, as an agent does there: what it
    //    writes stays, nothing is copied aside or put back, a link in the folder survives.
    let nongit_ws = tmp.path().join("nongit-ws");
    let nongit_paths = WorkspacePaths::of(&nongit_ws);
    tokio::fs::create_dir_all(&nongit_paths.runs).await?;
    tokio::fs::write(nongit_ws.join("keep.txt"), "original-nongit").await?;
    let sentinel_meta = nongit_paths.root.join("sentinel.txt");
    tokio::fs::write(&sentinel_meta, "must-survive").await?;
    #[cfg(unix)]
    {
        tokio::fs::create_dir_all(nongit_ws.join(".venv/lib")).await?;
        tokio::fs::symlink("lib", nongit_ws.join(".venv/bin")).await?;
        tokio::fs::symlink("keep.txt", nongit_ws.join("keep-link")).await?;
    }

    let nongit_assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&nongit_paths.assets));
    let nongit_driver =
        make_git_driver(&tmp.path().join("ng.db"), Arc::clone(&nongit_assets)).await?;
    let nongit_sink = Arc::new(RecordingEventSink::default());
    let nongit_exec = CodeExecutor::new(nongit_driver, nongit_assets, nongit_sink, false, None);

    #[cfg(unix)]
    let mutate_script =
        "printf 'mutated' > keep.txt\nprintf 'extra' > extra.txt\nprintf '{\"ok\":true}\\n'\n";
    #[cfg(windows)]
    let mutate_script = "echo mutated>keep.txt\r\necho extra>extra.txt\r\necho {\"ok\":true}\r\n";

    let ro_nongit = make_code_node(
        "ro_nongit",
        "RO NonGit",
        CodeLanguage::Shell,
        mutate_script,
        OutputKind::Data,
        false,
        10,
        vec![],
        true,
    );
    let ng_res = nongit_exec
        .execute(NodeExecutionRequest::new(
            RunId::from("run-ng"),
            nongit_paths.clone(),
            ro_nongit,
            1,
            BTreeMap::new(),
            CancellationToken::new(),
            None,
        ))
        .await?;
    assert!(ng_res.failure.is_none());
    let keep = tokio::fs::read_to_string(nongit_ws.join("keep.txt")).await?;
    assert_eq!(keep.trim_end(), "mutated");
    assert!(tokio::fs::try_exists(nongit_ws.join("extra.txt")).await?);
    #[cfg(unix)]
    for (link, to) in [(".venv/bin", "lib"), ("keep-link", "keep.txt")] {
        let meta = tokio::fs::symlink_metadata(nongit_ws.join(link)).await?;
        assert!(meta.file_type().is_symlink(), "{link}");
        assert_eq!(
            tokio::fs::read_link(nongit_ws.join(link)).await?,
            PathBuf::from(to)
        );
    }
    assert_eq!(
        tokio::fs::read_to_string(&sentinel_meta).await?,
        "must-survive"
    );

    // B. Git workspace: writes_code = false discards tracked+untracked edits;
    //    writes_code = true + OutputKind::Code commits attributed to node label & leaves main untouched.
    let git_ws = tmp.path().join("git-ws");
    let head_sha = init_git_repo(&git_ws).await?;
    let git_paths = WorkspacePaths::of(&git_ws);
    let git_assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&git_paths.assets));
    let raw_driver: Arc<dyn WorktreeDriver> = {
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(tmp.path().join("git-wt.db"))
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await?;
        let d = Arc::new(GitWorktreeDriver::new(pool, Arc::clone(&git_assets)));
        d.init_schema().await?;
        d
    };
    let git_sink = Arc::new(RecordingEventSink::default());

    let coordinator = FlowCoordinator::with_custom_executors(
        CoordinatorConfig {
            max_concurrency: 1,
            workspace_is_git: true,
            workspace_git_head: Some(head_sha.clone()),
            node_output_subdirs: BTreeMap::new(),
            folders: Vec::new(),
        },
        CoordinatorServices {
            worktree_driver: Arc::clone(&raw_driver),
            asset_store: Arc::clone(&git_assets),
            harness_adapter: Arc::new(UnusedHarnessAdapter),
            event_sink: Arc::clone(&git_sink) as Arc<dyn RunEventSink>,
        },
        |registry, tracker| {
            registry.register(
                NodeKindKey::Code,
                Arc::new(CodeExecutor::new(
                    tracker,
                    Arc::clone(&git_assets),
                    Arc::clone(&git_sink) as Arc<dyn RunEventSink>,
                    true,
                    Some(head_sha.clone()),
                )),
            );
        },
    );

    #[cfg(unix)]
    let ro_git_script = "printf 'dirty' > tracked.txt\nprintf 'untracked' > temp.txt\ngit add temp.txt\nprintf '{\"clean\":true}\\n'\n";
    #[cfg(windows)]
    let ro_git_script = "echo dirty>tracked.txt\r\necho untracked>temp.txt\r\ngit add temp.txt\r\necho {\"clean\":true}\r\n";

    #[cfg(unix)]
    let rw_git_script = "printf 'generated-code\\n' > generated.rs\nprintf '{\"file\":\"generated.rs\",\"brief\":\"wrote generated.rs\"}\\n'\n";
    #[cfg(windows)]
    let rw_git_script = "echo generated-code>generated.rs\r\necho {\"file\":\"generated.rs\",\"brief\":\"wrote generated.rs\"}\r\n";

    let ro_node = make_code_node(
        "ro_git",
        "Readonly Script",
        CodeLanguage::Shell,
        ro_git_script,
        OutputKind::Data,
        false,
        15,
        vec![],
        true,
    );
    let rw_node = make_code_node(
        "rw_git",
        "Code Generator Bot",
        CodeLanguage::Shell,
        rw_git_script,
        OutputKind::Code,
        true,
        15,
        vec![],
        true,
    );
    let graph = FlowGraph {
        id: FlowId::from("git-write-control"),
        name: "Git Write Control".to_owned(),
        description: String::new(),
        nodes: vec![make_start_node("start"), ro_node, rw_node],
        edges: vec![
            make_edge(
                "e1",
                "start",
                ports::START_OUT,
                "ro_git",
                ports::HARNESS_IN_PROMPT,
            ),
            make_edge(
                "e2",
                "ro_git",
                ports::HARNESS_OUT_WORKSPACE,
                "rw_git",
                ports::HARNESS_IN_WORKSPACE,
            ),
        ],
        ui_meta: None,
    };

    let report = coordinator
        .execute_flow(
            RunId::from("run-git-wc"),
            git_paths,
            graph,
            CancellationToken::new(),
        )
        .await?;
    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(report.result_branches.len(), 1);
    let published_branch = &report.result_branches[0].branch;

    // Verify user branch `main` is completely untouched.
    assert_eq!(
        run_git_checked(&git_ws, &["rev-parse", "main"]).await?,
        head_sha
    );
    assert!(
        run_git_checked(&git_ws, &["status", "--porcelain"])
            .await?
            .is_empty()
    );

    // Verify published branch has `generated.rs`, does NOT have discarded `temp.txt` or `dirty` tracked.txt,
    // and commit is attributed to `Code Generator Bot`.
    let tree_files =
        run_git_checked(&git_ws, &["ls-tree", "--name-only", published_branch]).await?;
    assert!(tree_files.lines().any(|l| l == "generated.rs"));
    assert!(!tree_files.lines().any(|l| l == "temp.txt"));
    assert_eq!(
        run_git_checked(
            &git_ws,
            &["show", &format!("{published_branch}:tracked.txt")]
        )
        .await?,
        "initial-content"
    );
    let commit_meta = run_git_checked(
        &git_ws,
        &["log", "-1", "--format=%an%n%s", published_branch],
    )
    .await?;
    assert!(commit_meta.contains("Code Generator Bot"));
    Ok(())
}

/// A node that does not change the project (`writes_code` off) keeps none of what it writes,
/// and says so: one System line in its log, and in its sealed log, names the two files it wrote.
#[cfg(unix)]
#[tokio::test]
async fn a_node_that_writes_nothing_names_the_files_it_did_not_keep() -> TestResult {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    let head = init_git_repo(&ws).await?;
    let paths = WorkspacePaths::of(&ws);
    let assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&paths.assets));
    let driver = make_git_driver(&tmp.path().join("wt.db"), Arc::clone(&assets)).await?;
    let sink = Arc::new(RecordingEventSink::default());
    let exec = CodeExecutor::new(
        driver,
        Arc::clone(&assets),
        Arc::clone(&sink) as Arc<dyn RunEventSink>,
        true,
        Some(head.clone()),
    );
    let script = "printf 'a' > out.txt\nmkdir -p data && printf '{}' > data/data.json\nprintf '{\"ok\":true}\\n'\n";
    let node = make_code_node(
        "reader",
        "Reader",
        CodeLanguage::Shell,
        script,
        OutputKind::Data,
        false,
        15,
        vec![],
        true,
    );
    let res = exec
        .execute(NodeExecutionRequest::new(
            RunId::from("run-nk"),
            paths.clone(),
            node,
            1,
            BTreeMap::new(),
            CancellationToken::new(),
            None,
        ))
        .await?;
    assert!(res.failure.is_none(), "{:?}", res.failure);
    let wt = res.worktree_path.ok_or("no worktree")?;
    for gone in ["out.txt", "data/data.json"] {
        assert!(
            !tokio::fs::try_exists(wt.join(gone)).await?,
            "{gone} was kept"
        );
    }
    let note = "It wrote 2 files that were not kept, because this node doesn't change the \
                project: data/data.json, out.txt";
    let system: Vec<String> = (sink.events().await.into_iter())
        .filter_map(|e| {
            let RunEvent::NodeLogChunk {
                stream: flow_contracts::LogStream::System,
                text,
                ..
            } = e
            else {
                return None;
            };
            Some(text)
        })
        .collect();
    assert_eq!(system, vec![format!("{note}\n")]);
    assert!(flow_daemon::code_executor::is_not_kept_note(note));
    let sealed = res.log_asset.ok_or("no sealed log")?;
    let log = tokio::fs::read_to_string(assets.blob_path(&sealed.hash)?).await?;
    assert!(log.contains(note), "{log}");
    Ok(())
}

/// A run of two code nodes writing `files` (the first's, the second's), both handed to a code
/// node that writes nothing, which hands its workspace to a third that lists the files; over a
/// new Git repository in `tmp`. The report and the repository.
#[cfg(unix)]
async fn fan_in_run(
    tmp: &Path,
    files: [&str; 2],
) -> TestResult<(Result<RunExecutionReport, EngineError>, PathBuf)> {
    let git_ws = tmp.join("git-ws");
    let head_sha = init_git_repo(&git_ws).await?;
    let git_paths = WorkspacePaths::of(&git_ws);
    let git_assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&git_paths.assets));
    let driver: Arc<dyn WorktreeDriver> = {
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(tmp.join("fan-in.db"))
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await?;
        let d = Arc::new(GitWorktreeDriver::new(pool, Arc::clone(&git_assets)));
        d.init_schema().await?;
        d
    };
    let sink = Arc::new(RecordingEventSink::default());
    let coordinator = FlowCoordinator::with_custom_executors(
        CoordinatorConfig {
            max_concurrency: 1,
            workspace_is_git: true,
            workspace_git_head: Some(head_sha.clone()),
            node_output_subdirs: BTreeMap::new(),
            folders: Vec::new(),
        },
        CoordinatorServices {
            worktree_driver: Arc::clone(&driver),
            asset_store: Arc::clone(&git_assets),
            harness_adapter: Arc::new(UnusedHarnessAdapter),
            event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
        },
        |registry, tracker| {
            registry.register(
                NodeKindKey::Code,
                Arc::new(CodeExecutor::new(
                    tracker,
                    Arc::clone(&git_assets),
                    Arc::clone(&sink) as Arc<dyn RunEventSink>,
                    true,
                    Some(head_sha.clone()),
                )),
            );
        },
    );
    let writer = |id: &str, file: &str, script: String| {
        let script = format!("{script}printf '{{\"file\":\"{file}\"}}\\n'\n");
        make_code_node(
            id,
            id,
            CodeLanguage::Shell,
            &script,
            OutputKind::Code,
            true,
            15,
            vec![],
            true,
        )
    };
    let reader = make_code_node(
        "reader",
        "Reader",
        CodeLanguage::Shell,
        "printf '{\"ok\":true}\\n'\n",
        OutputKind::Data,
        false,
        15,
        vec![],
        true,
    );
    let [first, second] = files;
    let (ws_out, ws_in) = (ports::HARNESS_OUT_WORKSPACE, ports::HARNESS_IN_WORKSPACE);
    let graph = FlowGraph {
        id: FlowId::from("fan-in"),
        name: "Fan in".to_owned(),
        description: String::new(),
        nodes: vec![
            make_start_node("start"),
            writer("one", first, format!("printf 'one\\n' > {first}\n")),
            writer("two", second, format!("printf 'two\\n' > {second}\n")),
            reader,
            writer("after", "after.txt", "ls > after.txt\n".to_owned()),
        ],
        edges: vec![
            make_edge(
                "e1",
                "start",
                ports::START_OUT,
                "one",
                ports::HARNESS_IN_PROMPT,
            ),
            make_edge(
                "e2",
                "start",
                ports::START_OUT,
                "two",
                ports::HARNESS_IN_PROMPT,
            ),
            make_edge("e3", "one", ws_out, "reader", ws_in),
            make_edge("e4", "two", ws_out, "reader", ws_in),
            make_edge("e5", "reader", ws_out, "after", ws_in),
        ],
        ui_meta: None,
    };
    let report = coordinator
        .execute_flow(
            RunId::from("run-fan-in"),
            git_paths,
            graph,
            CancellationToken::new(),
        )
        .await;
    Ok((report, git_ws))
}

/// A code node that writes nothing but is handed the work of two nodes merges it and hands the
/// merge on: the node after it starts from both, and it alone is the run's result. Work that
/// conflicts fails it with the sentence an agent's merge gives.
#[cfg(unix)]
#[tokio::test]
async fn a_reader_handed_two_workspaces_hands_on_their_merge() -> TestResult {
    let tmp = TempDir::new()?;
    let (report, git_ws) = fan_in_run(tmp.path(), ["one.txt", "two.txt"]).await?;
    let report = report?;
    assert_eq!(report.status, RunStatus::Succeeded);
    let published: Vec<_> = (report.result_branches.iter())
        .map(|b| b.node_id.as_str())
        .collect();
    assert_eq!(published, ["after"]);
    let branch = &report.result_branches[0].branch;
    let seen = run_git_checked(&git_ws, &["show", &format!("{branch}:after.txt")]).await?;
    for file in ["one.txt", "two.txt"] {
        assert!(seen.lines().any(|l| l == file), "{file} in {seen}");
    }

    let tmp = TempDir::new()?;
    let (report, _) = fan_in_run(tmp.path(), ["same.txt", "same.txt"]).await?;
    let Err(EngineError::Execution(why)) = report else {
        return Err(format!("the run did not fail on the conflict: {report:?}").into());
    };
    assert_eq!(why, "the work of one and two conflicts");
    Ok(())
}

#[tokio::test]
async fn unreviewed_code_node_is_refused_before_spawning_process() -> TestResult {
    let tmp = TempDir::new()?;
    let uv_shim = install_fake_uv_shim(&tmp.path().join("bin"))?;
    let ws_root = tmp.path().join("ws");
    let ws_paths = WorkspacePaths::of(&ws_root);
    tokio::fs::create_dir_all(&ws_root).await?;

    let asset_store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
    let driver = make_git_driver(&tmp.path().join("unrev.db"), Arc::clone(&asset_store)).await?;
    let sink = Arc::new(RecordingEventSink::default());
    let exec = CodeExecutor::new(driver, asset_store, sink, false, None).with_uv_bin(&uv_shim);

    let marker = ws_root.join("should_not_exist.txt");
    let unreviewed_py = make_code_node(
        "unreviewed",
        "Unreviewed Python",
        CodeLanguage::Python,
        "# fake-uv: write-marker=should_not_exist.txt\n",
        OutputKind::Data,
        true,
        10,
        vec![],
        false,
    );

    let err = exec
        .execute(NodeExecutionRequest::new(
            RunId::from("run-unreviewed"),
            ws_paths.clone(),
            unreviewed_py.clone(),
            1,
            BTreeMap::new(),
            CancellationToken::new(),
            None,
        ))
        .await
        .err()
        .ok_or("expected refusal for reviewed == false")?;
    assert!(matches!(err, ContractError::InvalidInput(_)));
    assert!(
        !marker.exists(),
        "process must never spawn when reviewed == false"
    );

    // Also verify refusal through FlowCoordinator dispatch.
    let raw_driver: Arc<dyn WorktreeDriver> = {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(tmp.path().join("unrev-coord.db"))
                    .create_if_missing(true),
            )
            .await?;
        let d = Arc::new(GitWorktreeDriver::new(
            pool,
            Arc::new(FsAssetStore::new(&ws_paths.assets)),
        ));
        d.init_schema().await?;
        d
    };
    let coord_assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
    let coord_sink: Arc<dyn RunEventSink> = Arc::new(RecordingEventSink::default());
    let coordinator = FlowCoordinator::with_custom_executors(
        CoordinatorConfig {
            max_concurrency: 1,
            workspace_is_git: false,
            workspace_git_head: None,
            node_output_subdirs: BTreeMap::new(),
            folders: Vec::new(),
        },
        CoordinatorServices {
            worktree_driver: raw_driver,
            asset_store: Arc::clone(&coord_assets),
            harness_adapter: Arc::new(UnusedHarnessAdapter),
            event_sink: Arc::clone(&coord_sink),
        },
        |registry, tracker| {
            registry.register(
                NodeKindKey::Code,
                Arc::new(
                    CodeExecutor::new(tracker, coord_assets, coord_sink, false, None)
                        .with_uv_bin(&uv_shim),
                ),
            );
        },
    );
    let graph = FlowGraph {
        id: FlowId::from("unreviewed-flow"),
        name: "Unreviewed Flow".to_owned(),
        description: String::new(),
        nodes: vec![make_start_node("start"), unreviewed_py],
        edges: vec![make_edge(
            "e1",
            "start",
            ports::START_OUT,
            "unreviewed",
            ports::HARNESS_IN_PROMPT,
        )],
        ui_meta: None,
    };
    let coord_err = coordinator
        .execute_flow(
            RunId::from("run-unrev-coord"),
            ws_paths,
            graph,
            CancellationToken::new(),
        )
        .await
        .err()
        .ok_or("expected coordinator refusal for unreviewed node")?;
    assert!(matches!(
        coord_err,
        EngineError::Contract(ContractError::InvalidInput(_))
    ));
    assert!(
        !marker.exists(),
        "coordinator must never spawn unreviewed code node"
    );
    let _ = NodeRunStatus::Failed;
    Ok(())
}

#[tokio::test]
async fn test_run_endpoint_parses_stdout_captures_stderr_and_enforces_timeout() -> TestResult {
    if std::env::var_os("PROMETHEON_CODE_TEST_RUN_CHILD").is_none() {
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "test_run_endpoint_parses_stdout_captures_stderr_and_enforces_timeout",
                "--nocapture",
            ])
            .env("PROMETHEON_CODE_TEST_RUN_CHILD", "1")
            .env("CODE_ROUTE_ALLOWED_ENV", "visible-secret-free-token")
            .env("CODE_ROUTE_BLOCKED_ENV", "must-not-leak")
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "child failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        return Ok(());
    }

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_root = tmp.path().join("workspace");
    tokio::fs::create_dir_all(&ws_root).await?;

    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(EmptyDetector),
    )
    .await?;

    #[cfg(unix)]
    let stored_script = concat!(
        "cat >/dev/null\n",
        "echo 'stderr diagnostic line' >&2\n",
        "printf '{\"status\":\"ok\",\"brief\":\"shell test passed\"}\\n'\n",
    );
    #[cfg(windows)]
    let stored_script = concat!(
        "echo stderr diagnostic line 1>&2\r\n",
        "echo {\"status\":\"ok\",\"brief\":\"shell test passed\"}\r\n",
    );

    let mut code_node = make_code_node(
        "code_test_1",
        "Shell Test Node",
        CodeLanguage::Shell,
        stored_script,
        OutputKind::Data,
        false,
        10,
        vec!["CODE_ROUTE_ALLOWED_ENV"],
        false,
    );
    code_node.ui_meta = Some(FlowNodeUiMeta {
        turn_id: Some(StepId::from("turn_1")),
        ..Default::default()
    });
    let step_id = StepId::from("turn_1");
    let graph = FlowGraph {
        id: FlowId::from("flow-code-test-run"),
        name: "Code Test Run".to_owned(),
        description: String::new(),
        nodes: vec![
            make_start_node("start"),
            FlowNode {
                id: NodeId::from("input_ws"),
                label: "Workspace".to_owned(),
                position: NodePosition { x: 100.0, y: 120.0 },
                kind: NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: ws_root.clone(),
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
                inputs: vec![],
                outputs: default_ports_for_kind(&NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: ws_root.clone(),
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                })
                .1,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: Some(step_id.clone()),
                    input_media_kind: Some(FlowInputMediaKind::Workspace),
                    ..Default::default()
                }),
            },
            code_node,
        ],
        edges: vec![make_edge(
            "e1",
            "start",
            ports::START_OUT,
            "code_test_1",
            ports::HARNESS_IN_PROMPT,
        )],
        ui_meta: Some(FlowGraphUiMeta {
            default_yolo: None,
            unapproved_write_switch_node_ids: None,
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: step_id.clone(),
                order_index: 1,
                title: "Step 1".to_owned(),
                description: String::new(),
                output_name: None,
                output_kind: None,
                conversation_turns: None,
                gate: None,
                requires: None,
                app_tools: None,
                optional: None,
                parallel_fan_out: None,
                conversations_allowed: None,
                skippable_when: None,
                step_mode: None,
                prerequisite_outputs: None,
                max_parallel_cards: None,
                check_by: None,
                max_check_retries: None,
                protected_documents: None,
                forbid_protected_doc_edits: None,
            }],
            is_template: false,
            template_badge: None,
            rounds: Some(vec![FlowRoundDef {
                id: "round_1".to_owned(),
                order_index: 1,
                short_label: "R1".to_owned(),
                title: "Round 1".to_owned(),
                turn_ids: vec![step_id],
                auto_advance: true,
            }]),
            active_round_id: Some("round_1".to_owned()),
            engine_class: Some("TurnRoundFlowEngine".to_owned()),
            config_file_path: None,
            talk_lines: None,
            prerequisites: None,
            sort_index: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            given: None,
            deleted_at_utc_ms: None,
        }),
    };

    let (create_status, _created): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&graph)?),
    )
    .await?;
    assert_eq!(create_status, StatusCode::CREATED);

    // 1. Empty-body fallback uses stored node and parses stdout + stderr (even when reviewed = false).
    let (status_ok, res_ok): (StatusCode, CodeNodeTestRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flow-code-test-run/nodes/code_test_1/test-run",
        None,
    )
    .await?;
    assert_eq!(status_ok, StatusCode::OK);
    assert!(res_ok.ok, "unexpected failure: {:?}", res_ok.error);
    assert_eq!(res_ok.exit_code, Some(0));
    assert!(!res_ok.timed_out);
    assert_eq!(res_ok.brief.as_deref(), Some("shell test passed"));
    assert!(res_ok.stderr.contains("stderr diagnostic line"));
    assert_eq!(
        res_ok.parsed_output,
        Some(FlowValue::Json(
            json!({"status": "ok", "brief": "shell test passed"})
        ))
    );

    // 2. Override payload tests env isolation, stdin inputs, and invalid-stdout error reporting.
    #[cfg(unix)]
    let env_and_stdin_script = concat!(
        "stdin_data=$(cat)\n",
        "echo 'warn on stderr' >&2\n",
        "printf '{\"allowed\":\"%s\",\"blocked\":\"%s\",\"has_prompt\":%s}\\n' ",
        "\"${CODE_ROUTE_ALLOWED_ENV:-}\" \"${CODE_ROUTE_BLOCKED_ENV:-}\" ",
        "\"$(printf '%s' \"$stdin_data\" | grep -q 'hello sample' && echo true || echo false)\"\n",
    );
    #[cfg(windows)]
    let env_and_stdin_script = concat!(
        "echo warn on stderr 1>&2\r\n",
        "echo {\"allowed\":\"%CODE_ROUTE_ALLOWED_ENV%\",\"blocked\":\"%CODE_ROUTE_BLOCKED_ENV%\",\"has_prompt\":true}\r\n",
    );
    let override_req = CodeNodeTestRunRequest {
        workspace_root: ws_root.clone(),
        language: CodeLanguage::Shell,
        script: env_and_stdin_script.to_owned(),
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs: 10,
        env_names: vec!["CODE_ROUTE_ALLOWED_ENV".to_owned()],
        inputs: BTreeMap::from([(
            PortId::from(ports::HARNESS_IN_PROMPT),
            FlowValue::Text("hello sample".to_owned()),
        )]),
        program: None,
    };
    let (status_env, res_env): (StatusCode, CodeNodeTestRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flow-code-test-run/nodes/code_test_1/test-run",
        Some(serde_json::to_value(&override_req)?),
    )
    .await?;
    assert_eq!(status_env, StatusCode::OK);
    assert!(res_env.ok, "unexpected failure: {:?}", res_env.error);
    assert!(res_env.stderr.contains("warn on stderr"));
    assert_eq!(
        res_env.parsed_output,
        Some(FlowValue::Json(json!({
            "allowed": "visible-secret-free-token",
            "blocked": "",
            "has_prompt": true
        })))
    );

    // 3. Invalid stdout JSON reports validation/parse error while preserving stdout/stderr.
    let bad_stdout_req = CodeNodeTestRunRequest {
        workspace_root: ws_root.clone(),
        language: CodeLanguage::Shell,
        script: "echo 'not-json'\necho 'err-detail' >&2\n".to_owned(),
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs: 10,
        env_names: Vec::new(),
        inputs: BTreeMap::new(),
        program: None,
    };
    let (status_bad, res_bad): (StatusCode, CodeNodeTestRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flow-code-test-run/nodes/code_test_1/test-run",
        Some(serde_json::to_value(&bad_stdout_req)?),
    )
    .await?;
    assert_eq!(status_bad, StatusCode::OK);
    assert!(!res_bad.ok);
    assert_eq!(res_bad.exit_code, Some(0));
    assert!(res_bad.stderr.contains("err-detail"));
    assert!(
        res_bad
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("The program printed no values")
    );

    // 4. Timeout enforcement kills sleeping child and sets timed_out = true.
    #[cfg(unix)]
    let sleep_script = "sleep 5\necho '{\"ok\":true}'\n";
    #[cfg(windows)]
    let sleep_script = "ping -n 6 127.0.0.1 >nul\r\necho {\"ok\":true}\r\n";
    let timeout_req = CodeNodeTestRunRequest {
        workspace_root: ws_root.clone(),
        language: CodeLanguage::Shell,
        script: sleep_script.to_owned(),
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs: 1,
        env_names: Vec::new(),
        inputs: BTreeMap::new(),
        program: None,
    };
    let (status_to, res_to): (StatusCode, CodeNodeTestRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flow-code-test-run/nodes/code_test_1/test-run",
        Some(serde_json::to_value(&timeout_req)?),
    )
    .await?;
    assert_eq!(status_to, StatusCode::OK);
    assert!(!res_to.ok);
    assert!(res_to.timed_out);
    assert!(
        res_to
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("timed out")
    );

    // HC8: No runtime scratch files leaked into FLOW_DATA_DIR.
    assert!(!data_dir.join("runs").exists());
    assert!(!data_dir.join("scratch").exists());
    assert!(!ws_root.join(".prometheon").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn review_code_endpoint_unquarantines_imported_flow_and_records_history() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_root = tmp.path().join("workspace");
    tokio::fs::create_dir_all(&ws_root).await?;
    let marker = tmp.path().join("executed_marker.txt");

    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(EmptyDetector),
    )
    .await?;

    let marker_str = marker.to_string_lossy();
    #[cfg(unix)]
    let script = format!("printf 'ran' > '{marker_str}'\nprintf '{{\"reviewed_exec\":true}}\\n'\n");
    #[cfg(windows)]
    let script = format!("echo ran>\"{marker_str}\"\r\necho {{\"reviewed_exec\":true}}\r\n");

    let step_id = StepId::from("turn_1");
    let import_config = FlowConfigFile {
        appetite: None,
        default_pins: None,
        default_responder_agent_id: None,
        question_policy: None,
        max_questions_per_asking: None,
        repeat: None,
        interface: None,
        archived_at_utc_ms: None,
        definition_version: None,
        extra: Default::default(),
        schema_version: 1,
        flow_id: FlowId::from("imported-code-flow"),
        name: "Imported Code Flow".to_owned(),
        description: "Quarantines code node until reviewed".to_owned(),
        is_template: false,
        template_badge: None,
        engine_class: "TurnRoundFlowEngine".to_owned(),
        start_node: FlowEndpointNodeDef {
            node_id: NodeId::from("start"),
            label: "Start".to_owned(),
            position: NodePosition { x: 40.0, y: 120.0 },
        },
        end_node: FlowEndpointNodeDef {
            node_id: NodeId::from("end"),
            label: "End".to_owned(),
            position: NodePosition { x: 520.0, y: 120.0 },
        },
        rounds: vec![FlowRoundDef {
            id: "round_1".to_owned(),
            order_index: 1,
            short_label: "R1".to_owned(),
            title: "Round 1".to_owned(),
            turn_ids: vec![step_id.clone()],
            auto_advance: true,
        }],
        turns: vec![FlowTurnDef {
            wait_for_me: None,
            segment: None,
            after_cadence: None,
            inputs: None,
            allow_subflow: None,
            allow_off_round_consults: None,
            question_policy: None,
            id: step_id.clone(),
            order_index: 1,
            title: "Step 1".to_owned(),
            description: String::new(),
            output_name: None,
            output_kind: Some(OutputKind::Data),
            conversation_turns: None,
            gate: None,
            requires: None,
            app_tools: None,
            optional: None,
            parallel_fan_out: None,
            conversations_allowed: None,
            skippable_when: None,
            step_mode: None,
            prerequisite_outputs: None,
            max_parallel_cards: None,
            check_by: None,
            max_check_retries: None,
            protected_documents: None,
            forbid_protected_doc_edits: None,
        }],
        inputs: vec![FlowInputBindingDef {
            node_id: NodeId::from("input_ws"),
            label: "Workspace".to_owned(),
            media_kind: FlowInputMediaKind::Workspace,
            value: FlowValue::Workspace(GitSnapshot {
                repo_root: ws_root.clone(),
                commit_sha: String::new(),
                hidden_ref: String::new(),
                diff_asset: None,
                folder_heads: None,
            }),
            turn_id: Some(step_id.clone()),
            position: NodePosition { x: 140.0, y: 120.0 },
        }],
        agents: Vec::new(),
        loops: Vec::new(),
        routers: None,
        code_nodes: Some(vec![FlowCodeBindingDef {
            node_id: NodeId::from("code_1"),
            label: "Imported Script".to_owned(),
            language: CodeLanguage::Shell,
            script,
            output_kind: OutputKind::Data,
            writes_code: false,
            timeout_secs: 10,
            env_names: Vec::new(),
            reviewed: true,
            data_fields: None,
            turn_id: Some(step_id),
            round_id: Some("round_1".to_owned()),
            parent_loop_id: None,
            position: NodePosition { x: 280.0, y: 120.0 },
            enabled: Some(true),
            program: None,
        }]),
        subflow_nodes: None,
        connections: vec![flow_contracts::FlowConnectionDef {
            id: "e1".to_owned(),
            from_node: NodeId::from("start"),
            from_port: PortId::from(ports::START_OUT),
            to_node: NodeId::from("code_1"),
            to_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: EdgeInteraction::OutputHandoff,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        talk_lines: None,
        prerequisites: None,
        settings: None,
        sort_index: None,
    };

    // 1. Import flow: code_1 must be quarantined to reviewed = false.
    let (imp_status, imp_res): (StatusCode, ImportFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import?include_quarantine=true",
        Some(serde_json::to_value(&import_config)?),
    )
    .await?;
    assert_eq!(imp_status, StatusCode::CREATED);
    assert_eq!(
        imp_res.quarantine.unreviewed_code_node_ids,
        vec![NodeId::from("code_1")]
    );
    let imported_node = imp_res
        .flow
        .nodes
        .iter()
        .find(|n| n.id == NodeId::from("code_1"))
        .ok_or("missing code_1")?;
    assert!(matches!(
        imported_node.kind,
        NodeKind::Code {
            reviewed: false,
            ..
        }
    ));

    // 2. Running before review-code must fail without executing the script.
    let (run1_status, run1_start): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/imported-code-flow/runs",
        Some(json!({ "workspace_root": ws_root })),
    )
    .await?;
    assert_eq!(run1_status, StatusCode::ACCEPTED);
    let mut run1_final = None;
    for _ in 0..80 {
        let (_, details): (StatusCode, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", run1_start.run_id),
            None,
        )
        .await?;
        if matches!(
            details.summary.status,
            RunStatus::Failed | RunStatus::Succeeded | RunStatus::Cancelled
        ) {
            run1_final = Some(details);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let run1_final = run1_final.ok_or("run1 did not reach terminal state")?;
    assert_eq!(run1_final.summary.status, RunStatus::Failed);
    assert!(
        !marker.exists(),
        "quarantined code node must not execute before review-code"
    );

    // 3. Call POST /api/flows/{id}/nodes/{node_id}/review-code.
    let (rev_status, reviewed_graph): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/imported-code-flow/nodes/code_1/review-code",
        None,
    )
    .await?;
    assert_eq!(rev_status, StatusCode::OK);
    let reviewed_node = reviewed_graph
        .nodes
        .iter()
        .find(|n| n.id == NodeId::from("code_1"))
        .ok_or("missing reviewed code_1")?;
    assert!(matches!(
        reviewed_node.kind,
        NodeKind::Code { reviewed: true, .. }
    ));

    // Verify flow JSON on disk and definition_history revisions updated (rev 1 -> rev 2).
    let disk_json: FlowConfigFile = serde_json::from_str(
        &tokio::fs::read_to_string(data_dir.join("flows/imported-code-flow.json")).await?,
    )?;
    assert_eq!(
        disk_json
            .code_nodes
            .as_ref()
            .and_then(|c| c.first())
            .map(|c| c.reviewed),
        Some(true)
    );
    let (ver_status, versions): (StatusCode, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/imported-code-flow/versions",
        None,
    )
    .await?;
    assert_eq!(ver_status, StatusCode::OK);
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].revision, 2);
    assert_eq!(versions[1].revision, 1);

    // 4. Running after review-code succeeds and executes the script.
    let (run2_status, run2_start): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/imported-code-flow/runs",
        Some(json!({ "workspace_root": ws_root })),
    )
    .await?;
    assert_eq!(run2_status, StatusCode::ACCEPTED);
    let mut run2_final = None;
    for _ in 0..80 {
        let (_, details): (StatusCode, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", run2_start.run_id),
            None,
        )
        .await?;
        if matches!(
            details.summary.status,
            RunStatus::Failed | RunStatus::Succeeded | RunStatus::Cancelled
        ) {
            run2_final = Some(details);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let run2_final = run2_final.ok_or("run2 did not reach terminal state")?;
    assert_eq!(run2_final.summary.status, RunStatus::Succeeded);
    assert!(marker.exists(), "reviewed code node must execute");

    daemon.shutdown().await;
    Ok(())
}
