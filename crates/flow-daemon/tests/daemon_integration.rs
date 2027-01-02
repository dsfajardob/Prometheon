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
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, ApiErrorResponse, AssetHandle,
    AssetKind, AssetStore, Blake3Hash, BreakReason, CancelRunResponse, CliProviderDetector,
    DataPredicate, EdgeKind, EventPayload, FlowEdge, FlowGraph, FlowId, FlowNode, FlowSummary,
    FlowValue, GitSnapshot, HarnessDetection, HarnessId, InvocationBudgets, LogStream, LoginState,
    LoopPolicy, NodeId, NodeKind, NodePosition, NodeRunStatus, OutputContract, OutputKind,
    PortDataType, PortId, QuotaStatus, RunDetailsResponse, RunEvent, RunId, RunStatus,
    StartRunResponse, StoredEvent, TokenUsage, ToolPermissions, ValidationError,
    default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, DaemonError, DirLockError, LOCK_FILE_NAME, LOCK_OWNER_FILE_NAME, LockOwner,
    RunningDaemon, acquire_dir_lock, start_daemon_with_detector,
};
use flow_git_cas::{WorktreeLease, list_all_leases, list_leases_for_run, upsert_lease};
use flow_harnesses::is_process_alive;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    process::Command,
};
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

fn fake_harness_bin() -> TestResult<String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script_name = if cfg!(windows) {
        "fake-harness.cmd"
    } else {
        "fake-harness"
    };
    let path = manifest_dir.join("../../tests/fixtures").join(script_name);
    let canonical = std::fs::canonicalize(&path)?;
    canonical
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "fake-harness path is not valid UTF-8".into())
}

async fn run_git(cwd: &Path, args: &[&str]) -> TestResult<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(args);
    cmd.stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = cmd.output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {:?} failed: {}", args, stderr.trim()).into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

async fn init_temp_git_repo(dir: &Path) -> TestResult<GitSnapshot> {
    tokio::fs::create_dir_all(dir).await?;
    run_git(dir, &["init"]).await?;
    run_git(dir, &["checkout", "-B", "main"]).await?;
    tokio::fs::write(dir.join("README.md"), "# Prometheon Test Repo\n").await?;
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

    let commit_sha = run_git(dir, &["rev-parse", "HEAD"])
        .await?
        .trim()
        .to_owned();
    let repo_root = tokio::fs::canonicalize(dir).await?;

    Ok(GitSnapshot {
        repo_root,
        commit_sha,
        hidden_ref: "refs/heads/main".to_owned(),
        diff_asset: None,
        folder_heads: None,
    })
}

const FAKE_AGENT_ID: &str = "agt_fake_hermes";

struct FakeHermesDetector {
    resolved_path: PathBuf,
}

#[async_trait]
impl CliProviderDetector for FakeHermesDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.resolved_path.clone()),
            login: LoginState::Unknown,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

fn fake_agent_profile() -> AgentProfile {
    AgentProfile {
        id: AgentId::new(FAKE_AGENT_ID),
        project_id: None,
        name: "Fake Hermes Agent".to_owned(),
        role: "Engineer".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("Hermes"),
            model: "hermes-default".to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: String::new(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: nz(120),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        created_at_utc_ms: 1,
        updated_at_utc_ms: 1,
        loop_guard: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    }
}

fn quote_directive(raw: &str) -> String {
    let escaped = raw
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

async fn start_test_daemon_with_origins(
    data_dir: &Path,
    static_dir: Option<PathBuf>,
    allowed_origins: Vec<String>,
) -> TestResult<RunningDaemon> {
    let detector = Arc::new(FakeHermesDetector {
        resolved_path: PathBuf::from(fake_harness_bin()?),
    });
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir,
            allowed_origins,
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        detector,
    )
    .await?;
    if daemon
        .state()
        .db
        .get_agent(&AgentId::new(FAKE_AGENT_ID))
        .await?
        .is_none()
    {
        let _ = flow_daemon::agent_configs::persist_global_agent_profile_file_first(
            &daemon.state().db,
            data_dir,
            &fake_agent_profile(),
            daemon.state().harness_registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|err| format!("failed to seed fake hermes agent: {err:?}"))?;
    }
    Ok(daemon)
}

async fn start_test_daemon(
    data_dir: &Path,
    static_dir: Option<PathBuf>,
) -> TestResult<RunningDaemon> {
    start_test_daemon_with_origins(data_dir, static_dir, Vec::new()).await
}

async fn send_request(
    daemon: &RunningDaemon,
    req: Request<Body>,
) -> TestResult<(StatusCode, axum::http::HeaderMap, Vec<u8>)> {
    let response = daemon.router().oneshot(req).await?;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    Ok((status, headers, bytes.to_vec()))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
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
    let (status, _, bytes) = send_request(daemon, request).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode JSON response (status {status}): {err}; raw='{}'",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn send_raw_http_get_stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    host: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
) -> TestResult<(u16, String, Vec<u8>)> {
    let has_connection_header = extra_headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("connection"));
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n");
    if !has_connection_header {
        req.push_str("Connection: close\r\n");
    }
    for (name, value) in extra_headers {
        req.push_str(name);
        req.push_str(": ");
        req.push_str(value);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut header_buf = Vec::new();
    let mut byte = [0_u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err("EOF before HTTP response headers completed".into());
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }

    let head = String::from_utf8(header_buf[..header_buf.len() - 4].to_vec())?;
    let status_code = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .ok_or("missing HTTP status line")?
        .parse::<u16>()?;

    let content_length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            value.trim().parse::<usize>().ok()
        } else {
            None
        }
    });

    let body = if let Some(len) = content_length {
        let mut buf = vec![0_u8; len];
        stream.read_exact(&mut buf).await?;
        buf
    } else {
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await?;
        buf
    };

    Ok((status_code, head, body))
}

struct DuplexListener {
    rx: tokio::sync::mpsc::Receiver<tokio::io::DuplexStream>,
}

impl axum::serve::Listener for DuplexListener {
    type Io = tokio::io::DuplexStream;
    type Addr = ();

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(stream) => (stream, ()),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(())
    }
}

async fn connect_duplex_server(
    router: axum::Router,
) -> TestResult<(tokio::io::DuplexStream, tokio::task::JoinHandle<()>)> {
    let (client, server_io) = tokio::io::duplex(64 * 1024);
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tx.send(server_io).await?;
    let handle = tokio::spawn(async move {
        let listener = DuplexListener { rx };
        let _ = axum::serve(listener, router).await;
    });
    Ok((client, handle))
}

async fn send_raw_http_get(
    daemon: &RunningDaemon,
    path: &str,
    extra_headers: &[(&str, &str)],
) -> TestResult<(u16, String, Vec<u8>)> {
    let addr = daemon.addr();
    let host = addr.to_string();
    match TcpStream::connect(addr).await {
        Ok(stream) => send_raw_http_get_stream(stream, &host, path, extra_headers).await,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            let (stream, server) = connect_duplex_server(daemon.router()).await?;
            let result = send_raw_http_get_stream(stream, &host, path, extra_headers).await;
            server.abort();
            let _ = server.await;
            result
        }
        Err(err) => Err(err.into()),
    }
}

/// Minimal RFC 6455 WebSocket client over any async stream so integration tests exercise real
/// WebSocket upgrade handshakes and framed `StoredEvent` streaming without extra dependencies.
async fn collect_ws_stored_events_stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    host: &str,
    path: &str,
    max_frames: Option<usize>,
) -> TestResult<Vec<StoredEvent>> {
    let upgrade_req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host}\r\n\
         Origin: http://{host}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    stream.write_all(upgrade_req.as_bytes()).await?;
    stream.flush().await?;

    let mut header_buf = Vec::new();
    let mut byte = [0_u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err("EOF before WebSocket handshake completed".into());
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }

    let header_str = String::from_utf8(header_buf)?;
    if !header_str.starts_with("HTTP/1.1 101") {
        return Err(format!("expected 101 Switching Protocols, got: {header_str}").into());
    }

    let mut events = Vec::new();
    let mut fragmented_text = Vec::new();

    loop {
        if max_frames.is_some_and(|cap| events.len() >= cap) {
            break;
        }

        let mut head = [0_u8; 2];
        match stream.read_exact(&mut head).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        }

        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let len_indicator = head[1] & 0x7f;

        let payload_len: usize = if len_indicator < 126 {
            usize::from(len_indicator)
        } else if len_indicator == 126 {
            let mut ext = [0_u8; 2];
            stream.read_exact(&mut ext).await?;
            usize::from(u16::from_be_bytes(ext))
        } else {
            let mut ext = [0_u8; 8];
            stream.read_exact(&mut ext).await?;
            usize::try_from(u64::from_be_bytes(ext))?
        };

        let mask_key = if masked {
            let mut mask = [0_u8; 4];
            stream.read_exact(&mut mask).await?;
            Some(mask)
        } else {
            None
        };

        let mut payload = vec![0_u8; payload_len];
        stream.read_exact(&mut payload).await?;
        if let Some(mask) = mask_key {
            for (idx, b) in payload.iter_mut().enumerate() {
                *b ^= mask[idx % 4];
            }
        }

        match opcode {
            0x1 => {
                if fin {
                    let event: StoredEvent = serde_json::from_slice(&payload)?;
                    events.push(event);
                } else {
                    fragmented_text.clear();
                    fragmented_text.extend_from_slice(&payload);
                }
            }
            0x0 => {
                fragmented_text.extend_from_slice(&payload);
                if fin {
                    let event: StoredEvent = serde_json::from_slice(&fragmented_text)?;
                    fragmented_text.clear();
                    events.push(event);
                }
            }
            0x8 => {
                if payload.len() < 2 || u16::from_be_bytes([payload[0], payload[1]]) != 1000 {
                    return Err(
                        format!("expected normal WS close code 1000, got {payload:?}").into(),
                    );
                }
                break;
            }
            0x9 => {
                // Reply with masked Pong frame per RFC 6455 client masking rule.
                let mut pong = Vec::with_capacity(6 + payload.len());
                pong.push(0x8a);
                let len_u8 = u8::try_from(payload.len()).unwrap_or(0);
                pong.push(0x80 | len_u8);
                pong.extend_from_slice(&[0_u8; 4]);
                pong.extend_from_slice(&payload[..usize::from(len_u8)]);
                let _ = stream.write_all(&pong).await;
            }
            0xa => {}
            other => {
                return Err(format!("unexpected WebSocket opcode: {other}").into());
            }
        }
    }

    Ok(events)
}

async fn collect_ws_stored_events(
    daemon: &RunningDaemon,
    path: &str,
    timeout: Duration,
    max_frames: Option<usize>,
) -> TestResult<Vec<StoredEvent>> {
    let addr = daemon.addr();
    let host = addr.to_string();
    tokio::time::timeout(timeout, async move {
        match TcpStream::connect(addr).await {
            Ok(stream) => collect_ws_stored_events_stream(stream, &host, path, max_frames).await,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                let (stream, server) = connect_duplex_server(daemon.router()).await?;
                let result = collect_ws_stored_events_stream(stream, &host, path, max_frames).await;
                server.abort();
                let _ = server.await;
                result
            }
            Err(err) => Err(err.into()),
        }
    })
    .await?
}

async fn collect_ws_run_events(
    daemon: &RunningDaemon,
    path: &str,
    timeout: Duration,
) -> TestResult<Vec<RunEvent>> {
    let stored = collect_ws_stored_events(daemon, path, timeout, None).await?;
    Ok(stored
        .into_iter()
        .filter_map(|item| match item.payload {
            EventPayload::Run(event) => Some(event),
            EventPayload::Session(_) => None,
        })
        .collect())
}

/// The bound of every wait for a run to end: it only guards against a hang, so a loaded machine
/// never makes a test fail.
const RUN_END_BOUND: Duration = Duration::from_secs(120);

/// Waits for `run_id` to end through its event stream (the daemon closes it after the terminal
/// event) and answers the status the run then reports.
async fn wait_run_end(daemon: &RunningDaemon, run_id: &RunId) -> TestResult<RunStatus> {
    collect_ws_run_events(daemon, &format!("/api/runs/{run_id}/ws"), RUN_END_BOUND).await?;
    let (_, details): (StatusCode, RunDetailsResponse) =
        send_json(daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
    Ok(details.summary.status)
}

fn make_node(id: &str, kind: NodeKind) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn make_edge(
    id: &str,
    src_node: &str,
    src_port: &str,
    dst_node: &str,
    dst_port: &str,
    kind: EdgeKind,
) -> FlowEdge {
    FlowEdge {
        id: id.to_owned(),
        source_node: NodeId::from(src_node),
        source_port: PortId::from(src_port),
        target_node: NodeId::from(dst_node),
        target_port: PortId::from(dst_port),
        kind,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

fn make_agent_node(id: &str, task: Option<&str>, output_globs: &[&str]) -> FlowNode {
    make_node(
        id,
        NodeKind::Agent {
            agent_id: Some(AgentId::new(FAKE_AGENT_ID)),
            overrides: task.map(|main_prompt| AgentOverride {
                main_prompt: Some(main_prompt.to_owned()),
                ..AgentOverride::default()
            }),
            output_globs: output_globs.iter().map(|g| (*g).to_owned()).collect(),
            required_output: None,
        },
    )
}

fn find_node<'a>(
    details: &'a RunDetailsResponse,
    id: &str,
) -> TestResult<&'a flow_contracts::NodeExecutionSnapshot> {
    details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == id)
        .ok_or_else(|| format!("missing node snapshot '{id}'").into())
}

#[tokio::test]
async fn put_flow_rejects_incompatible_edge_and_unguarded_cycle_with_422() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_test_daemon(tmp.path(), None).await?;

    // 1. Incompatible Text -> Workspace edge
    let bad_type_graph = FlowGraph {
        id: FlowId::from("bad-types"),
        name: "Incompatible Edge".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "in_text",
                NodeKind::Input {
                    value: FlowValue::Text("plain text".to_owned()),
                },
            ),
            make_agent_node("worker", None, &[]),
        ],
        edges: vec![make_edge(
            "e_bad",
            "in_text",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };

    let (status, err_resp): (StatusCode, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/bad-types",
        Some(serde_json::to_value(&bad_type_graph)?),
    )
    .await?;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err_resp.code, "VALIDATION_FAILED");
    assert_eq!(
        err_resp.validation_errors,
        vec![ValidationError::IncompatiblePortTypes {
            edge_id: "e_bad".to_owned(),
            source_type: PortDataType::Text,
            target_type: PortDataType::Workspace,
        }]
    );

    let (get_status, _): (StatusCode, ApiErrorResponse) =
        send_json(&daemon, Method::GET, "/api/flows/bad-types", None).await?;
    assert_eq!(get_status, StatusCode::NOT_FOUND);

    // 2. Unguarded cycle between two harness nodes
    let cycle_graph = FlowGraph {
        id: FlowId::from("bad-cycle"),
        name: "Unguarded Cycle".to_owned(),
        description: String::new(),
        nodes: vec![
            make_agent_node("node_a", None, &[]),
            make_agent_node("node_b", None, &[]),
        ],
        edges: vec![
            make_edge(
                "e1",
                "node_a",
                ports::HARNESS_OUT_TEXT,
                "node_b",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            ),
            make_edge(
                "e2",
                "node_b",
                ports::HARNESS_OUT_TEXT,
                "node_a",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };

    let (cycle_status, cycle_err): (StatusCode, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/bad-cycle",
        Some(serde_json::to_value(&cycle_graph)?),
    )
    .await?;

    assert_eq!(cycle_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(cycle_err.code, "VALIDATION_FAILED");
    assert_eq!(
        cycle_err.validation_errors,
        vec![ValidationError::UnguardedCycle {
            nodes: vec![NodeId::from("node_a"), NodeId::from("node_b")],
        }]
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn flow_crud_roundtrip_sqlite_wal_health_and_spa_fallback() -> TestResult {
    let tmp = TempDir::new()?;
    let static_dir = tmp.path().join("static-dist");
    tokio::fs::create_dir_all(&static_dir).await?;
    tokio::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><body>Prometheon SPA</body></html>",
    )
    .await?;

    let daemon = start_test_daemon(&tmp.path().join("data"), Some(static_dir)).await?;

    // Wire-level HTTP health check + exact Origin boundary check (wildcard CORS removed)
    let daemon_origin = daemon.origin();
    let (health_code, health_head, health_body) = send_raw_http_get(
        &daemon,
        "/api/health",
        &[("Origin", daemon_origin.as_str())],
    )
    .await?;
    assert_eq!(health_code, 200);
    let lower_health_head = health_head.to_lowercase();
    assert!(
        lower_health_head.contains(&format!("access-control-allow-origin: {daemon_origin}")),
        "expected exact Origin echo header in: {health_head}"
    );
    assert!(
        !lower_health_head.contains("access-control-allow-origin: *"),
        "wildcard CORS header must not be emitted: {health_head}"
    );
    let health_json: serde_json::Value = serde_json::from_slice(&health_body)?;
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        health_json.get("startup_warnings").is_none(),
        "{health_json}"
    );

    // Verify SQLite WAL mode and all 5 SPEC-001 tables
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(daemon.state().db.pool())
        .await?;
    assert_eq!(journal_mode.to_lowercase(), "wal");

    let table_names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name ASC")
            .fetch_all(daemon.state().db.pool())
            .await?;
    assert_eq!(
        table_names,
        vec![
            "agent_profiles".to_owned(),
            "agent_ui_metadata".to_owned(),
            "app_holds".to_owned(),
            "flows".to_owned(),
            "workspaces".to_owned(),
        ],
        "state.db in data_dir must hold only the workspace list, definition indexes and app holds"
    );

    // Empty list initially
    let (status, initial_flows): (StatusCode, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(initial_flows.is_empty());

    // PUT valid flow (also verifying body id normalization to path id)
    let graph = FlowGraph {
        id: FlowId::from("draft-body-id"),
        name: "Alpha Pipeline".to_owned(),
        description: "Persisted flow graph".to_owned(),
        nodes: vec![
            make_node(
                "prompt_in",
                NodeKind::Input {
                    value: FlowValue::Text("Review diff".to_owned()),
                },
            ),
            make_agent_node("agent_1", Some("{{prompt}}"), &[]),
        ],
        edges: vec![make_edge(
            "e_prompt",
            "prompt_in",
            ports::INPUT_OUT,
            "agent_1",
            ports::HARNESS_IN_PROMPT,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };

    let (put_status, saved): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flow-alpha",
        Some(serde_json::to_value(&graph)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);
    assert_eq!(saved.id, FlowId::from("flow-alpha"));

    let (list_status, summaries): (StatusCode, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    assert_eq!(list_status, StatusCode::OK);
    assert_eq!(summaries.len(), 1);
    let summary = summaries.first().ok_or("expected 1 flow summary")?;
    assert_eq!(summary.id, FlowId::from("flow-alpha"));
    assert_eq!(summary.node_count, 2);
    assert_eq!(summary.edge_count, 1);
    assert!(summary.updated_at_ms > 0);

    let (get_status, fetched): (StatusCode, FlowGraph) =
        send_json(&daemon, Method::GET, "/api/flows/flow-alpha", None).await?;
    assert_eq!(get_status, StatusCode::OK);
    assert_eq!(fetched, saved);

    // SPA fallback serves index.html on non-API routes, while /api/* returns JSON 404
    let (spa_status, _, spa_body) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri("/flows/flow-alpha/runs")
            .header(header::HOST, daemon.addr().to_string())
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(spa_status, StatusCode::OK);
    assert!(String::from_utf8(spa_body)?.contains("Prometheon SPA"));

    let (api_404_status, api_404): (StatusCode, ApiErrorResponse) =
        send_json(&daemon, Method::GET, "/api/unknown-route", None).await?;
    assert_eq!(api_404_status, StatusCode::NOT_FOUND);
    assert_eq!(api_404.code, "NOT_FOUND");

    // Unknown run WS upgrade returns 404 JSON error before upgrading
    let (ws_404_code, _, ws_404_body) = send_raw_http_get(
        &daemon,
        "/api/runs/does-not-exist/ws",
        &[
            ("Origin", daemon_origin.as_str()),
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("Sec-WebSocket-Version", "13"),
        ],
    )
    .await?;
    assert_eq!(ws_404_code, 404);
    let ws_404: ApiErrorResponse = serde_json::from_slice(&ws_404_body)?;
    assert_eq!(ws_404.code, "NOT_FOUND");

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn asset_endpoint_serves_immutable_cache_and_http_range_206() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let workspace_dir = tmp.path().join("workspace");
    tokio::fs::create_dir_all(&workspace_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;

    let payload = b"0123456789abcdef";
    let handle: AssetHandle = daemon
        .state()
        .workspaces
        .open(&workspace_dir)
        .await?
        .asset_store()
        .put_bytes(
            payload,
            "sample.txt",
            AssetKind::Text,
            "text/plain; charset=utf-8",
            &NodeId::from("producer_node"),
        )
        .await?;

    let hash_str = handle.hash.as_str();
    let expected_blob = flow_contracts::WorkspacePaths::of(&workspace_dir)
        .assets
        .join("blobs")
        .join(&hash_str[0..2])
        .join(&hash_str[2..4])
        .join(hash_str);
    assert!(
        expected_blob.is_file(),
        "blob must live in <workspace>/.prometheon/assets/blobs"
    );
    assert!(
        !data_dir.join("cas").exists(),
        "no cas folder may be created in data_dir"
    );

    // Full GET over oneshot
    let (full_status, full_headers, full_body) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/assets/{}", handle.hash))
            .header(header::HOST, daemon.addr().to_string())
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(full_status, StatusCode::OK);
    assert_eq!(full_body, payload);
    assert_eq!(
        full_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(
        full_headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/plain; charset=utf-8")
    );

    // HTTP Range request returning 206 Partial Content over wire stream
    let (range_code, range_head, range_body) = send_raw_http_get(
        &daemon,
        &format!("/api/assets/{}", handle.hash),
        &[("Range", "bytes=0-4")],
    )
    .await?;
    assert_eq!(range_code, 206);
    assert_eq!(range_body, b"01234");
    let lower_head = range_head.to_lowercase();
    assert!(
        lower_head.contains("cache-control: public, max-age=31536000, immutable"),
        "expected immutable cache-control header in: {range_head}"
    );
    assert!(
        lower_head.contains("content-range: bytes 0-4/16"),
        "expected Content-Range header in: {range_head}"
    );

    // Invalid BLAKE3 hash -> 400
    let (bad_status, bad_err): (StatusCode, ApiErrorResponse) =
        send_json(&daemon, Method::GET, "/api/assets/not-a-valid-hash", None).await?;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_err.code, "INVALID_INPUT");

    // Valid hash format but absent blob -> 404
    let missing_hash = "0".repeat(64);
    let (missing_status, missing_err): (StatusCode, ApiErrorResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/assets/{missing_hash}"),
        None,
    )
    .await?;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
    assert_eq!(missing_err.code, "ASSET_NOT_FOUND");

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn parallel_fan_out_vertical_slice_verifies_git_refs_cas_logs_and_ws() -> TestResult {
    let tmp = TempDir::new()?;
    let repo_dir = tmp.path().join("repo");
    let data_dir = tmp.path().join("data");
    let initial_snap = init_temp_git_repo(&repo_dir).await?;

    let daemon = start_test_daemon(&data_dir, None).await?;
    let (proj_st, _): (_, flow_contracts::Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(
            flow_contracts::CreateProjectRequest {
                name: "Parallel Repo".to_owned(),
                description: String::new(),
                root_path: initial_snap.repo_root.clone(),
                asset_output_subdir: None,
                init_git: None,
            },
        )?),
    )
    .await?;
    assert_eq!(proj_st, StatusCode::CREATED);

    let flow = FlowGraph {
        id: FlowId::from("parallel-fan-out"),
        name: "Parallel Fan-Out".to_owned(),
        description: "Two isolated branches editing distinct files".to_owned(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(initial_snap.clone()),
                },
            ),
            make_agent_node(
                "branch_a",
                Some(
                    "#fake edit=branch_a.txt content=\"hello from branch A\\n\" write_artifact=report_a.txt artifact_content=\"artifact payload A\" tokens_in=120 tokens_out=30 log_burst=40\nBranch A",
                ),
                &["report_a.txt"],
            ),
            make_agent_node(
                "branch_b",
                Some(
                    "#fake edit=branch_b.txt content=\"hello from branch B\\n\" tokens_in=80 tokens_out=20\nBranch B",
                ),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "e_a",
                "ws_in",
                ports::INPUT_OUT,
                "branch_a",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_b",
                "ws_in",
                ports::INPUT_OUT,
                "branch_b",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };

    let (put_status, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/parallel-fan-out",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    let (start_status, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/parallel-fan-out/runs",
        None,
    )
    .await?;
    assert_eq!(start_status, StatusCode::ACCEPTED);
    assert_eq!(started.status, RunStatus::Queued);
    let run_id = started.run_id;

    // Stream live events over real WebSocket (/api/runs/{id}/ws)
    let ws_events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{run_id}/ws"),
        Duration::from_secs(15),
    )
    .await?;

    assert!(
        matches!(
            ws_events.last(),
            Some(RunEvent::RunStateChanged {
                status: RunStatus::Succeeded,
                ..
            })
        ),
        "expected terminal Succeeded event over WS, got: {:?}",
        ws_events.last()
    );

    // Verify 30 Hz log coalescing preserved every burst line without flooding frames
    let mut branch_a_stdout_frames: usize = 0;
    let mut branch_a_stdout = String::new();
    let mut branch_a_stderr = String::new();
    for event in &ws_events {
        if let RunEvent::NodeLogChunk {
            node_id,
            stream,
            text,
            ..
        } = event
            && node_id.as_str() == "branch_a"
        {
            match stream {
                LogStream::Stdout => {
                    branch_a_stdout_frames = branch_a_stdout_frames.saturating_add(1);
                    branch_a_stdout.push_str(text);
                }
                LogStream::Stderr => {
                    branch_a_stderr.push_str(text);
                }
                LogStream::System => {}
            }
        }
    }
    assert!(branch_a_stdout.contains("[burst] stdout line 0"));
    assert!(branch_a_stdout.contains("[burst] stdout line 38"));
    assert!(branch_a_stderr.contains("[burst] stderr line 1"));
    assert!(branch_a_stderr.contains("[burst] stderr line 39"));
    assert!(
        branch_a_stdout_frames < 20,
        "expected rapid stdout burst to coalesce into fewer frames, got {branch_a_stdout_frames}"
    );

    // Late-connecting WS client on /api/runs/{id}/events alias receives full replay buffer
    let replayed_events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{run_id}/events"),
        Duration::from_secs(5),
    )
    .await?;
    assert_eq!(replayed_events.len(), ws_events.len());

    // Fetch persisted run details from SQLite
    let (details_status, details): (StatusCode, RunDetailsResponse) =
        send_json(&daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
    assert_eq!(details_status, StatusCode::OK);
    assert_eq!(details.summary.status, RunStatus::Succeeded);
    assert!(details.summary.finished_at_ms.is_some());
    assert_eq!(
        details.summary.total_tokens,
        TokenUsage {
            input_tokens: 200,
            output_tokens: 50,
        }
    );

    let snap_a = find_node(&details, "branch_a")?;
    let snap_b = find_node(&details, "branch_b")?;
    assert_eq!(snap_a.status, NodeRunStatus::Succeeded);
    assert_eq!(snap_b.status, NodeRunStatus::Succeeded);
    assert!(snap_a.log_asset.is_some());
    assert!(snap_b.log_asset.is_some());

    // Verify isolated Git hidden refs and untouched source repository
    let ref_a = format!("refs/flows/{run_id}/branch_a/iter_1");
    let ref_b = format!("refs/flows/{run_id}/branch_b/iter_1");

    let files_a = run_git(&repo_dir, &["ls-tree", "-r", "--name-only", &ref_a]).await?;
    let files_b = run_git(&repo_dir, &["ls-tree", "-r", "--name-only", &ref_b]).await?;
    assert!(files_a.lines().any(|line| line == "branch_a.txt"));
    assert!(!files_a.lines().any(|line| line == "branch_b.txt"));
    assert!(files_b.lines().any(|line| line == "branch_b.txt"));
    assert!(!files_b.lines().any(|line| line == "branch_a.txt"));

    let active_branch = run_git(&repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    assert_eq!(active_branch.trim(), "main");
    let short_run: String = run_id.as_str().chars().take(8).collect();
    let expected_branch_a = format!("prometheon/run-{short_run}/branch_a");
    let expected_branch_b = format!("prometheon/run-{short_run}/branch_b");
    let branches = run_git(&repo_dir, &["branch", "--format=%(refname:short)"]).await?;
    let branch_set: std::collections::BTreeSet<&str> = branches.lines().map(str::trim).collect();
    assert_eq!(
        branch_set,
        std::collections::BTreeSet::from([
            "main",
            expected_branch_a.as_str(),
            expected_branch_b.as_str(),
        ])
    );
    let published = details
        .result_branches
        .as_ref()
        .ok_or("expected result_branches on succeeded Git run")?;
    assert_eq!(published.len(), 2);
    assert_eq!(published[0].branch, expected_branch_a);
    assert_eq!(published[1].branch, expected_branch_b);
    assert!(!repo_dir.join("branch_a.txt").exists());
    assert!(!repo_dir.join("branch_b.txt").exists());

    // Verify zero lingering worktree leases and no run/worktree/cas folders under data_dir
    let repo_store = daemon.state().workspaces.open(&repo_dir).await?;
    assert!(
        list_leases_for_run(repo_store.db().pool(), &run_id)
            .await?
            .is_empty()
    );
    assert!(
        !data_dir.join("runs").exists()
            && !data_dir.join("worktrees").exists()
            && !data_dir.join("cas").exists(),
        "run scratch, logs, worktrees, and assets must live in the workspace, never under data_dir"
    );

    // Fetch diff patch & sealed log asset over GET /api/assets/{hash}
    let Some(FlowValue::Workspace(ws_out_a)) = snap_a
        .outputs
        .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE))
    else {
        return Err("missing branch_a workspace output".into());
    };
    let diff_asset = ws_out_a
        .diff_asset
        .as_ref()
        .ok_or("expected diff_asset on branch_a snapshot")?;
    let (diff_status, diff_headers, diff_bytes) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/assets/{}", diff_asset.hash))
            .header(header::HOST, daemon.addr().to_string())
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(diff_status, StatusCode::OK);
    assert_eq!(
        diff_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );
    let diff_text = String::from_utf8(diff_bytes)?;
    assert!(diff_text.contains("branch_a.txt"));
    assert!(diff_text.contains("hello from branch A"));

    let log_asset_a = snap_a
        .log_asset
        .as_ref()
        .ok_or("expected sealed log_asset on branch_a")?;
    let (log_status, _, log_bytes) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/assets/{}", log_asset_a.hash))
            .header(header::HOST, daemon.addr().to_string())
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(log_status, StatusCode::OK);
    let log_text = String::from_utf8(log_bytes)?;
    assert!(log_text.contains("[burst] stdout line 0"));

    // Verify captured output artifact and PersistingAssetStore SQLite `assets` rows
    let Some(FlowValue::Asset(captured_asset_a)) =
        snap_a.outputs.get(&PortId::from(ports::HARNESS_OUT_ASSET))
    else {
        return Err("missing branch_a captured output asset".into());
    };
    assert_eq!(captured_asset_a.filename, "report_a.txt");
    let (art_status, _, art_bytes) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/assets/{}", captured_asset_a.hash))
            .header(header::HOST, daemon.addr().to_string())
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(art_status, StatusCode::OK);
    assert_eq!(art_bytes, b"artifact payload A");

    for expected_hash in [&diff_asset.hash, &log_asset_a.hash, &captured_asset_a.hash] {
        assert!(
            repo_store
                .db()
                .get_asset_metadata(expected_hash)
                .await?
                .is_some()
        );
    }

    drop(repo_store);
    daemon.shutdown().await;

    // Verify persistence across daemon restart + historical WS replay from SQLite
    let restarted = start_test_daemon(&data_dir, None).await?;
    let (persisted_status, persisted_details): (StatusCode, RunDetailsResponse) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/runs/{run_id}"),
        None,
    )
    .await?;
    assert_eq!(persisted_status, StatusCode::OK);
    assert_eq!(persisted_details.summary.status, RunStatus::Succeeded);

    let historical_ws = collect_ws_run_events(
        &restarted,
        &format!("/api/runs/{run_id}/ws"),
        Duration::from_secs(5),
    )
    .await?;
    assert!(matches!(
        historical_ws.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));

    // Asset routes still resolve workspace blobs after daemon restart without creating data_dir/cas
    let (restarted_art_status, _, restarted_art_bytes) = send_request(
        &restarted,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/assets/{}", captured_asset_a.hash))
            .header(header::HOST, restarted.addr().to_string())
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(restarted_art_status, StatusCode::OK);
    assert_eq!(restarted_art_bytes, b"artifact payload A");
    assert!(!data_dir.join("cas").exists());

    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn bounded_cycle_breaks_on_data_predicate_and_rolls_back_on_quota_exhaustion() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_test_daemon(&tmp.path().join("data"), None).await?;

    // --- Part A: Break on iteration 2 via DataPredicate (--pass-on-iteration 2) ---
    let repo_a = tmp.path().join("repo-pass");
    let snap_a = init_temp_git_repo(&repo_a).await?;

    let pass_flow = FlowGraph {
        id: FlowId::from("cycle-pass-iter-2"),
        name: "Bounded Cycle Data Break".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap_a),
                },
            ),
            make_node(
                "loop_ctrl",
                NodeKind::LoopController {
                    policy: LoopPolicy {
                        max_iterations: nz(5),
                        max_duration_ms: None,
                        max_loop_tokens: None,
                        max_run_tokens: None,
                        break_on_quota_warning: false,
                        until_data: vec![DataPredicate::JsonPointerTruthy {
                            port: PortId::from(ports::HARNESS_OUT_RESULT),
                            pointer: "/tests_passed".to_owned(),
                        }],
                        exit_when: None,
                    },
                },
            ),
            make_agent_node(
                "worker",
                Some(
                    "#fake edit=iter.txt content=\"pass-iter={{iteration}}\\n\" pass_on_iteration=2 tokens_in=40 tokens_out=10\nRefine",
                ),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "e_entry",
                "ws_in",
                ports::INPUT_OUT,
                "loop_ctrl",
                ports::LOOP_IN,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_cont",
                "loop_ctrl",
                ports::LOOP_CONTINUE,
                "worker",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_back",
                "worker",
                ports::HARNESS_OUT_WORKSPACE,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            ),
        ],
        ui_meta: None,
    };

    let (put_status, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/cycle-pass-iter-2",
        Some(serde_json::to_value(&pass_flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    let (start_status, run_a): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/cycle-pass-iter-2/runs",
        None,
    )
    .await?;
    assert_eq!(start_status, StatusCode::ACCEPTED);

    let events_a = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", run_a.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        events_a.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));

    let (_, details_a): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run_a.run_id),
        None,
    )
    .await?;
    assert_eq!(details_a.summary.status, RunStatus::Succeeded);
    assert_eq!(
        details_a.summary.total_tokens,
        TokenUsage {
            input_tokens: 80,
            output_tokens: 20,
        }
    );
    let loop_snap_a = find_node(&details_a, "loop_ctrl")?;
    assert_eq!(loop_snap_a.iteration, 2);
    assert_eq!(
        loop_snap_a.break_reason,
        Some(BreakReason::DataConditionMet { predicate_index: 0 })
    );
    let worker_snap_a = find_node(&details_a, "worker")?;
    assert_eq!(worker_snap_a.iteration, 2);
    assert_eq!(
        worker_snap_a.token_usage,
        TokenUsage {
            input_tokens: 80,
            output_tokens: 20,
        }
    );

    let ref_iter_2 = format!("refs/flows/{}/worker/iter_2", run_a.run_id);
    let iter_2_body = run_git(&repo_a, &["show", &format!("{ref_iter_2}:iter.txt")]).await?;
    assert_eq!(iter_2_body, "pass-iter=2\n");
    let ref_iter_3_check = run_git(
        &repo_a,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/flows/{}/worker/iter_3", run_a.run_id),
        ],
    )
    .await;
    assert!(ref_iter_3_check.is_err(), "iter_3 ref must not exist");

    // --- Part B: Quota Exhaustion on iteration 3 rolling back to iter_2 ---
    let repo_b = tmp.path().join("repo-quota");
    let snap_b = init_temp_git_repo(&repo_b).await?;

    let quota_flow = FlowGraph {
        id: FlowId::from("cycle-quota-rollback"),
        name: "Bounded Cycle Quota Rollback".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap_b),
                },
            ),
            make_node(
                "loop_ctrl",
                NodeKind::LoopController {
                    policy: LoopPolicy {
                        max_iterations: nz(5),
                        max_duration_ms: None,
                        max_loop_tokens: None,
                        max_run_tokens: None,
                        break_on_quota_warning: false,
                        until_data: Vec::new(),
                        exit_when: None,
                    },
                },
            ),
            make_agent_node(
                "worker",
                Some(
                    "#fake edit=iter.txt content=\"quota-iter={{iteration}}\\n\" quota_exhausted_on_iteration=3 tokens_in=30 tokens_out=5\nKeep iterating",
                ),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "e_entry",
                "ws_in",
                ports::INPUT_OUT,
                "loop_ctrl",
                ports::LOOP_IN,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_cont",
                "loop_ctrl",
                ports::LOOP_CONTINUE,
                "worker",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_back",
                "worker",
                ports::HARNESS_OUT_WORKSPACE,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            ),
        ],
        ui_meta: None,
    };

    let (put_q_status, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/cycle-quota-rollback",
        Some(serde_json::to_value(&quota_flow)?),
    )
    .await?;
    assert_eq!(put_q_status, StatusCode::OK);

    let (start_q_status, run_b): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/cycle-quota-rollback/runs",
        None,
    )
    .await?;
    assert_eq!(start_q_status, StatusCode::ACCEPTED);

    let events_b = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", run_b.run_id),
        Duration::from_secs(15),
    )
    .await?;

    let expected_iter_2_ref = format!("refs/flows/{}/worker/iter_2", run_b.run_id);
    let saw_rollback_break = events_b.iter().any(|ev| {
        matches!(
            ev,
            RunEvent::LoopBreakTriggered {
                iteration: 3,
                reason: BreakReason::QuotaTriggered {
                    status: QuotaStatus::Exhausted { .. }
                },
                rolled_back_to_ref: Some(rolled_ref),
                ..
            } if rolled_ref == &expected_iter_2_ref
        )
    });
    assert!(
        saw_rollback_break,
        "expected LoopBreakTriggered with QuotaTriggered rollback to {expected_iter_2_ref}, events: {events_b:?}"
    );

    let (_, details_b): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run_b.run_id),
        None,
    )
    .await?;
    assert_eq!(details_b.summary.status, RunStatus::Succeeded);

    let worker_snap_b = find_node(&details_b, "worker")?;
    assert_eq!(worker_snap_b.status, NodeRunStatus::RolledBack);
    assert_eq!(worker_snap_b.iteration, 3);

    let loop_snap_b = find_node(&details_b, "loop_ctrl")?;
    assert!(matches!(
        loop_snap_b.break_reason,
        Some(BreakReason::QuotaTriggered {
            status: QuotaStatus::Exhausted { .. }
        })
    ));
    let Some(FlowValue::Workspace(exit_ws)) =
        loop_snap_b.outputs.get(&PortId::from(ports::LOOP_EXIT))
    else {
        return Err("expected rolled-back Workspace output on loop_ctrl.exit".into());
    };
    assert_eq!(exit_ws.hidden_ref, expected_iter_2_ref);

    let clean_iter_2_body = run_git(
        &repo_b,
        &["show", &format!("{expected_iter_2_ref}:iter.txt")],
    )
    .await?;
    assert_eq!(clean_iter_2_body, "quota-iter=2\n");

    let iter_3_absent = run_git(
        &repo_b,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/flows/{}/worker/iter_3", run_b.run_id),
        ],
    )
    .await;
    assert!(
        iter_3_absent.is_err(),
        "dirty iter_3 ref must not have been created after quota exhaustion rollback"
    );

    let repo_b_store = daemon.state().workspaces.open(&repo_b).await?;
    assert!(
        list_leases_for_run(repo_b_store.db().pool(), &run_b.run_id)
            .await?
            .is_empty()
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cancel_active_run_kills_grandchild_and_clears_leases() -> TestResult {
    cancel_sleeper_run().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "timing: the 2 s bound depends on machine load; run with --ignored on an idle machine"]
async fn timing_cancel_active_run_kills_grandchild_within_2s() -> TestResult {
    let elapsed = cancel_sleeper_run().await?;
    assert!(
        elapsed < Duration::from_millis(2_000),
        "expected process tree termination within 2000 ms, took {elapsed:?}"
    );
    Ok(())
}

/// Starts a run whose agent leaves a 30 s grandchild, cancels it once the grandchild is up and
/// checks the tree dies, the leases go and the run ends cancelled. Returns how long the tree
/// took to die after the cancel; only the timing test bounds it.
async fn cancel_sleeper_run() -> TestResult<Duration> {
    let tmp = TempDir::new()?;
    let repo_dir = tmp.path().join("repo-cancel");
    let data_dir = tmp.path().join("data");
    let pid_file = tmp.path().join("grandchild.pid");
    let initial_snap = init_temp_git_repo(&repo_dir).await?;

    let daemon = start_test_daemon(&data_dir, None).await?;

    // Missing run cancel returns 404
    let (missing_status, _): (StatusCode, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/runs/does-not-exist/cancel",
        None,
    )
    .await?;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);

    let sleeper_task = format!(
        "#fake spawn_grandchild_sleep=30000 pid_file={}\nSleep until cancelled",
        quote_directive(&pid_file.to_string_lossy())
    );
    let flow = FlowGraph {
        id: FlowId::from("cancel-sleeper"),
        name: "Cancellation Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(initial_snap),
                },
            ),
            make_agent_node("sleeper", Some(&sleeper_task), &[]),
        ],
        edges: vec![make_edge(
            "e_ws",
            "ws_in",
            ports::INPUT_OUT,
            "sleeper",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };

    let (put_status, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/cancel-sleeper",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    let (start_status, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/cancel-sleeper/runs",
        None,
    )
    .await?;
    assert_eq!(start_status, StatusCode::ACCEPTED);
    let run_id = started.run_id;

    // Wait for grandchild PID file to appear
    let wait_deadline = Instant::now() + RUN_END_BOUND;
    let grandchild_pid: u32 = loop {
        if let Ok(raw) = tokio::fs::read_to_string(&pid_file).await
            && let Ok(pid) = raw.trim().parse::<u32>()
        {
            break pid;
        }
        if Instant::now() >= wait_deadline {
            return Err("timed out waiting for fake-harness grandchild PID file".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    assert!(
        is_process_alive(grandchild_pid),
        "grandchild pid {grandchild_pid} should be alive before cancellation"
    );
    let cancel_store = daemon.state().workspaces.open(&repo_dir).await?;
    assert!(
        !list_leases_for_run(cancel_store.db().pool(), &run_id)
            .await?
            .is_empty(),
        "expected an active worktree lease before cancellation"
    );

    let cancel_started = Instant::now();
    let (cancel_status, cancel_resp): (StatusCode, CancelRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/runs/{run_id}/cancel"),
        None,
    )
    .await?;
    assert_eq!(cancel_status, StatusCode::OK);
    assert_eq!(cancel_resp.run_id, run_id);
    assert!(cancel_resp.cancelled);

    // Wait while the OS reaps the grandchild; the bound only guards against a hang.
    while is_process_alive(grandchild_pid) && cancel_started.elapsed() < RUN_END_BOUND {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let elapsed = cancel_started.elapsed();
    assert!(
        !is_process_alive(grandchild_pid),
        "grandchild pid {grandchild_pid} still alive after {elapsed:?}"
    );

    assert_eq!(wait_run_end(&daemon, &run_id).await?, RunStatus::Cancelled);
    let remaining_leases = list_leases_for_run(cancel_store.db().pool(), &run_id).await?;
    assert!(
        remaining_leases.is_empty(),
        "expected worktree_leases cleared after cancel, found: {remaining_leases:?}"
    );

    daemon.shutdown().await;
    Ok(elapsed)
}

#[tokio::test]
async fn workspace_store_prunes_expired_worktree_leases_lazily_on_open() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo");
    let snap = init_temp_git_repo(&repo_dir).await?;
    let ws_paths = flow_contracts::WorkspacePaths::of(&snap.repo_root);

    let stale_wt_dir = ws_paths
        .run_worktree(&RunId::from("stale-run"), &NodeId::from("stale-node"))
        .ok_or("invalid stale worktree path")?;
    tokio::fs::create_dir_all(&stale_wt_dir).await?;
    tokio::fs::write(stale_wt_dir.join("leftover.txt"), "stale").await?;

    {
        let ws_db = flow_daemon::WorkspaceDb::connect(&ws_paths.store_db).await?;
        let stale_lease = WorktreeLease {
            id: "stale-run:stale-node".to_owned(),
            run_id: RunId::from("stale-run"),
            node_id: NodeId::from("stale-node"),
            repo_root: snap.repo_root.clone(),
            worktree_path: stale_wt_dir.clone(),
            pid: 999_999,
            created_at_ms: 1,
            expires_at_ms: 2,
        };
        upsert_lease(ws_db.pool(), &stale_lease).await?;
        assert_eq!(list_all_leases(ws_db.pool()).await?.len(), 1);
        ws_db.pool().close().await;
    }

    let daemon = start_test_daemon(&data_dir, None).await?;
    assert_eq!(
        daemon.state().workspaces.open_stores_snapshot().await.len(),
        0
    );
    assert!(
        stale_wt_dir.exists(),
        "workspace store must not open eagerly on daemon boot"
    );

    let opened = daemon.state().workspaces.open(&snap.repo_root).await?;
    assert!(
        list_all_leases(opened.db().pool()).await?.is_empty(),
        "expired worktree lease must be pruned when the workspace store opens"
    );
    assert!(
        !stale_wt_dir.exists(),
        "stale worktree directory must be removed when the workspace store opens"
    );

    let bad = Blake3Hash::new("abc");
    let (st, _): (StatusCode, ApiErrorResponse) =
        send_json(&daemon, Method::GET, &format!("/api/assets/{bad}"), None).await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn run_places_worktrees_scratch_and_logs_in_workspace_and_writes_nothing_to_data_dir()
-> TestResult {
    use flow_contracts::{WORKSPACE_GIT_EXCLUDE_LINE, WorkspacePaths};

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let snap = init_temp_git_repo(&tmp.path().join("workspace-repo")).await?;
    let ws_paths = WorkspacePaths::of(&snap.repo_root);
    let daemon = start_test_daemon(&data_dir, None).await?;

    let flow = FlowGraph {
        id: FlowId::from("workspace-isolated-run"),
        name: "Workspace Isolated Run".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap.clone()),
                },
            ),
            make_agent_node(
                "worker",
                Some("#fake edit=touched.txt content=\"workspace-ok\\n\"\ncheck-ws"),
                &[],
            ),
        ],
        edges: vec![make_edge(
            "e_ws",
            "ws_in",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };

    let (put_st, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/workspace-isolated-run",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);

    let (start_st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/workspace-isolated-run/runs",
        None,
    )
    .await?;
    assert_eq!(start_st, StatusCode::ACCEPTED);

    let ws_events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", started.run_id),
        Duration::from_secs(10),
    )
    .await?;
    assert!(matches!(
        ws_events.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));
    assert!(
        !data_dir.join("runs").exists()
            && !data_dir.join("worktrees").exists()
            && !data_dir.join("cas").exists(),
        "no run scratch, logs, worktrees, or cas blobs may be written under data_dir"
    );

    let worker_id = NodeId::from("worker");
    let scratch_dir = ws_paths
        .run_scratch_dir(&started.run_id, &worker_id)
        .ok_or("missing scratch")?;
    let log_file = ws_paths
        .run_logs_dir(&started.run_id)
        .ok_or("missing logs")?
        .join("worker.log");
    assert!(scratch_dir.is_dir());
    assert!(
        tokio::fs::read_to_string(&log_file)
            .await?
            .contains("[fake-harness] prompt: check-ws")
    );

    let (details_st, details): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", started.run_id),
        None,
    )
    .await?;
    assert_eq!(details_st, StatusCode::OK);
    let worker_snap = find_node(&details, "worker")?;
    let log_asset = worker_snap
        .log_asset
        .as_ref()
        .ok_or("missing sealed log asset")?;
    let Some(FlowValue::Workspace(ws_out)) = worker_snap
        .outputs
        .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE))
    else {
        return Err("missing worker workspace output".into());
    };
    let diff_asset = ws_out.diff_asset.as_ref().ok_or("missing diff asset")?;
    for hash in [&log_asset.hash, &diff_asset.hash] {
        let h = hash.as_str();
        assert!(
            ws_paths
                .assets
                .join("blobs")
                .join(&h[0..2])
                .join(&h[2..4])
                .join(h)
                .is_file()
        );
        let (st, _, _) = send_request(
            &daemon,
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/assets/{h}"))
                .header(header::HOST, daemon.addr().to_string())
                .body(Body::empty())?,
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
    }

    let ref_name = format!("refs/flows/{}/worker/iter_1", started.run_id);
    assert_eq!(
        run_git(
            &snap.repo_root,
            &["show", &format!("{ref_name}:touched.txt")]
        )
        .await?,
        "workspace-ok\n"
    );
    assert!(!snap.repo_root.join(".gitignore").exists());
    let exclude = tokio::fs::read_to_string(snap.repo_root.join(".git/info/exclude")).await?;
    assert_eq!(
        exclude
            .lines()
            .filter(|l| *l == WORKSPACE_GIT_EXCLUDE_LINE)
            .count(),
        1
    );
    assert!(
        run_git(&snap.repo_root, &["status", "--porcelain"])
            .await?
            .trim()
            .is_empty()
    );
    assert!(!data_dir.join("cas").exists());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn asset_routes_resolve_blobs_lazily_across_workspace_list() -> TestResult {
    use flow_contracts::{CreateProjectRequest, Project, WorkspacePaths};
    use flow_daemon::{DaemonDb, workspace_stores::WorkspaceStores};
    use flow_git_cas::FsAssetStore;

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_a = tmp.path().join("ws-a");
    let ws_b = tmp.path().join("ws-b");
    let unknown_ws = tmp.path().join("unknown-ws");
    for dir in [&ws_a, &ws_b, &unknown_ws] {
        tokio::fs::create_dir_all(dir).await?;
    }

    let daemon = start_test_daemon(&data_dir, None).await?;
    for (name, root) in [("A", &ws_a), ("B", &ws_b)] {
        let (st, _): (_, Project) = send_json(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(serde_json::to_value(CreateProjectRequest {
                name: name.to_owned(),
                description: String::new(),
                root_path: root.clone(),
                asset_output_subdir: None,
                init_git: None,
            })?),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
    }

    let blob_a = daemon
        .state()
        .workspaces
        .open(&ws_a)
        .await?
        .asset_store()
        .put_bytes(
            b"blob-from-a",
            "a.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("n_a"),
        )
        .await?;
    let blob_b = daemon
        .state()
        .workspaces
        .open(&ws_b)
        .await?
        .asset_store()
        .put_bytes(
            b"blob-from-b",
            "b.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("n_b"),
        )
        .await?;
    let unlisted_blob = FsAssetStore::new(WorkspacePaths::of(&unknown_ws).assets)
        .put_bytes(
            b"unlisted",
            "u.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("n_u"),
        )
        .await?;
    daemon.shutdown().await;

    // The lazy path, on stores with no background task: a running daemon's own boot tasks
    // (the trigger tick, among others) read every known workspace and cache its store.
    // Resolving a blob opens only the store of the workspace that holds it.
    {
        let db = DaemonDb::connect(&data_dir).await?;
        let stores = WorkspaceStores::new();
        assert!(stores.open_stores_snapshot().await.is_empty());
        let (path, _) = stores.resolve_asset(&db, &blob_a.hash).await?;
        assert_eq!(tokio::fs::read(&path).await?, b"blob-from-a");
        let open: Vec<PathBuf> = (stores.open_stores_snapshot().await.iter())
            .map(|s| std::fs::canonicalize(&s.paths().workspace_root))
            .collect::<Result<_, _>>()?;
        assert_eq!(open, [std::fs::canonicalize(&ws_a)?]);
        stores.close_all().await;
    }

    // Through the routes on a restarted daemon.
    let restarted = start_test_daemon(&data_dir, None).await?;

    let cases: [(&str, String, StatusCode, Option<&[u8]>); 3] = [
        (
            "hash_a from listed ws_a",
            format!("/api/assets/{}", blob_a.hash),
            StatusCode::OK,
            Some(b"blob-from-a"),
        ),
        (
            "hash_b from listed ws_b",
            format!("/api/assets/{}", blob_b.hash),
            StatusCode::OK,
            Some(b"blob-from-b"),
        ),
        (
            "unlisted workspace blob",
            format!("/api/assets/{}", unlisted_blob.hash),
            StatusCode::NOT_FOUND,
            None,
        ),
    ];

    for (label, uri, expected_status, expected_body) in cases {
        let (status, _, body) = send_request(
            &restarted,
            Request::builder()
                .method(Method::GET)
                .uri(&uri)
                .header(header::HOST, restarted.addr().to_string())
                .body(Body::empty())?,
        )
        .await?;
        assert_eq!(status, expected_status, "case '{label}' ({uri})");
        if let Some(expected) = expected_body {
            assert_eq!(body.as_slice(), expected, "case '{label}' body");
        }
    }

    assert!(!data_dir.join("cas").exists());
    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn run_with_symlinked_prometheon_dir_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let outside_dir = tmp.path().join("outside-target");
    tokio::fs::create_dir_all(&outside_dir).await?;
    let snap = init_temp_git_repo(&tmp.path().join("repo")).await?;
    let store_link = flow_contracts::WorkspacePaths::of(&snap.repo_root).root;

    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_dir, &store_link)?;
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside_dir, &store_link)?;

    let daemon = start_test_daemon(&data_dir, None).await?;
    let flow = FlowGraph {
        id: FlowId::from("symlink-prometheon"),
        name: "Symlink Prometheon".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap),
                },
            ),
            make_agent_node("worker", Some("noop"), &[]),
        ],
        edges: vec![make_edge(
            "e_ws",
            "ws_in",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let (put_st, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/symlink-prometheon",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);

    let (run_st, err_resp): (StatusCode, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/symlink-prometheon/runs",
        None,
    )
    .await?;
    assert_eq!(run_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        err_resp.message.to_lowercase().contains("symlink"),
        "expected symlink refusal message, got: {}",
        err_resp.message
    );
    assert!(
        std::fs::read_dir(&outside_dir)?.next().is_none(),
        "symlink target outside workspace must stay untouched"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn git_exclude_is_idempotent_across_repo_subfolder_and_linked_worktree() -> TestResult {
    use flow_contracts::WORKSPACE_GIT_EXCLUDE_LINE;
    use flow_git_cas::worktree::ensure_workspace_git_exclude;

    let tmp = TempDir::new()?;
    let snap = init_temp_git_repo(&tmp.path().join("repo")).await?;
    let sub_dir = snap.repo_root.join("packages/app");
    tokio::fs::create_dir_all(&sub_dir).await?;
    let linked_wt = tmp.path().join("linked-wt");
    run_git(
        &snap.repo_root,
        &[
            "worktree",
            "add",
            "--detach",
            linked_wt.to_str().ok_or("utf8")?,
            "HEAD",
        ],
    )
    .await?;

    for target in [&snap.repo_root, &sub_dir, &linked_wt] {
        ensure_workspace_git_exclude(target).await?;
        ensure_workspace_git_exclude(target).await?;
        let probe_dir = target.join(".prometheon/runs");
        tokio::fs::create_dir_all(&probe_dir).await?;
        tokio::fs::write(probe_dir.join("probe.log"), "ok\n").await?;
        assert!(!target.join(".gitignore").exists());
        assert!(
            run_git(target, &["status", "--porcelain"])
                .await?
                .trim()
                .is_empty()
        );
    }
    let exclude = tokio::fs::read_to_string(snap.repo_root.join(".git/info/exclude")).await?;
    assert_eq!(
        exclude
            .lines()
            .filter(|l| *l == WORKSPACE_GIT_EXCLUDE_LINE)
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn run_without_workspace_or_with_relative_path_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = start_test_daemon(&data_dir, None).await?;

    for (slug, maybe_root) in [
        ("no-workspace", None),
        ("relative-dot", Some(PathBuf::from("."))),
        ("empty-root", Some(PathBuf::new())),
    ] {
        let mut nodes = vec![
            make_node("start", NodeKind::Start {}),
            make_agent_node("worker", Some("noop"), &[]),
        ];
        if let Some(repo_root) = maybe_root {
            nodes.push(make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root,
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
            ));
        }
        let flow = FlowGraph {
            id: FlowId::from(slug),
            name: slug.to_owned(),
            description: String::new(),
            nodes,
            edges: vec![make_edge(
                "e1",
                "start",
                ports::START_OUT,
                "worker",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };
        let (put_st, _): (StatusCode, FlowGraph) = send_json(
            &daemon,
            Method::PUT,
            &format!("/api/flows/{slug}"),
            Some(serde_json::to_value(&flow)?),
        )
        .await?;
        assert_eq!(put_st, StatusCode::OK);

        let (run_st, err_resp): (StatusCode, ApiErrorResponse) = send_json(
            &daemon,
            Method::POST,
            &format!("/api/flows/{slug}/runs"),
            None,
        )
        .await?;
        assert_eq!(run_st, StatusCode::UNPROCESSABLE_ENTITY, "case {slug}");
        assert!(
            err_resp.message.to_lowercase().contains("workspace"),
            "{slug}: {}",
            err_resp.message
        );
    }

    assert!(!data_dir.join("runs").exists() && !data_dir.join("worktrees").exists());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn origin_boundary_enforces_http_and_websocket_origins() -> TestResult {
    let tmp = TempDir::new()?;
    let snap = init_temp_git_repo(&tmp.path().join("repo")).await?;
    let dev_origin = "http://127.0.0.1:5173";
    let daemon =
        start_test_daemon_with_origins(&tmp.path().join("data"), None, vec![dev_origin.to_owned()])
            .await?;

    let host = daemon.addr().to_string();
    let foreign_port = if daemon.addr().port() == 9999 {
        9998
    } else {
        9999
    };
    let foreign_origin = format!("http://127.0.0.1:{foreign_port}");

    let flow = FlowGraph {
        id: FlowId::from("origin-check"),
        name: "Origin Check".to_owned(),
        description: String::new(),
        nodes: vec![make_node(
            "in_1",
            NodeKind::Input {
                value: FlowValue::Workspace(snap),
            },
        )],
        edges: Vec::new(),
        ui_meta: None,
    };
    let (put_status, _): (StatusCode, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/origin-check",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    // 1. Allowed POST (configured dev origin) -> 2xx with exact Access-Control-Allow-Origin
    let (allowed_status, allowed_headers, allowed_body) = send_request(
        &daemon,
        Request::builder()
            .method(Method::POST)
            .uri("/api/flows/origin-check/runs")
            .header(header::HOST, &host)
            .header(header::ORIGIN, dev_origin)
            .body(Body::empty())?,
    )
    .await?;
    assert!(allowed_status.is_success());
    assert_eq!(
        allowed_headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some(dev_origin)
    );
    let started: StartRunResponse = serde_json::from_slice(&allowed_body)?;

    // 2. Foreign-port POST -> 403 without Access-Control-Allow-Origin
    let (foreign_status, foreign_headers, _) = send_request(
        &daemon,
        Request::builder()
            .method(Method::POST)
            .uri("/api/flows/origin-check/runs")
            .header(header::HOST, &host)
            .header(header::ORIGIN, &foreign_origin)
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(foreign_status, StatusCode::FORBIDDEN);
    assert!(
        foreign_headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    // 3. POST without Origin -> 403 without Access-Control-Allow-Origin
    let (missing_status, missing_headers, _) = send_request(
        &daemon,
        Request::builder()
            .method(Method::POST)
            .uri("/api/flows/origin-check/runs")
            .header(header::HOST, &host)
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(missing_status, StatusCode::FORBIDDEN);
    assert!(
        missing_headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    // 4. Cross-origin WebSocket -> 403 before 101 Switching Protocols
    let (ws_code, ws_head, _) = send_raw_http_get(
        &daemon,
        &format!("/api/runs/{}/ws", started.run_id),
        &[
            ("Origin", foreign_origin.as_str()),
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("Sec-WebSocket-Version", "13"),
        ],
    )
    .await?;
    assert_eq!(ws_code, 403, "expected 403 before 101; got:\n{ws_head}");
    assert!(
        !ws_head
            .to_ascii_lowercase()
            .contains("access-control-allow-origin")
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn data_dir_lock_rejects_second_daemon_and_names_holder() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let expected_pid = std::process::id();
    let expected_process = std::env::current_exe()?
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or("current_exe has no file name")?;

    let daemon = start_test_daemon(&data_dir, None).await?;

    let err = match start_test_daemon(&data_dir, None).await {
        Ok(second) => {
            second.shutdown().await;
            daemon.shutdown().await;
            return Err("second daemon must fail when data_dir is locked".into());
        }
        Err(err) => err,
    };
    let message = err.to_string();
    let Some(DaemonError::Locked(DirLockError::AlreadyLocked {
        holder: Some(holder),
        ..
    })) = err.downcast_ref::<DaemonError>()
    else {
        daemon.shutdown().await;
        return Err(format!("expected DaemonError::Locked(AlreadyLocked), got: {err}").into());
    };
    assert_eq!(holder.pid, expected_pid);
    assert_eq!(holder.process, expected_process);
    assert!(holder.since_unix_secs > 0);
    assert!(
        message.contains(&expected_process)
            && message.contains(&expected_pid.to_string())
            && message.contains(&holder.since_unix_secs.to_string())
            && message.ends_with("stop that process or start with a different --data-dir"),
        "lock refusal must name holder, timestamp, and recovery hint; got: {message}"
    );

    // Direct acquire_dir_lock works on any folder and stops a daemon before it creates state.db.
    let other_dir = tmp.path().join("workspace-meta");
    let guard = acquire_dir_lock(&other_dir)?;
    let blocked = start_test_daemon(&other_dir, None).await;
    assert!(blocked.is_err());
    assert!(
        !other_dir.join("state.db").exists(),
        "blocked daemon must stop before touching state.db"
    );

    drop(guard);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn data_dir_lock_takes_over_stale_lock_from_dead_process() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir)?;

    std::fs::write(data_dir.join(LOCK_FILE_NAME), b"")?;
    let stale_owner = LockOwner {
        pid: 999_999,
        process: "crashed-daemon".to_owned(),
        since_unix_secs: 1,
    };
    std::fs::write(
        data_dir.join(LOCK_OWNER_FILE_NAME),
        serde_json::to_vec(&stale_owner)?,
    )?;

    let daemon = start_test_daemon(&data_dir, None).await?;
    let current_owner: LockOwner = serde_json::from_str(&std::fs::read_to_string(
        data_dir.join(LOCK_OWNER_FILE_NAME),
    )?)?;
    assert_eq!(current_owner.pid, std::process::id());
    assert_ne!(current_owner.process, "crashed-daemon");
    assert!(current_owner.since_unix_secs > stale_owner.since_unix_secs);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn data_dir_lock_releases_on_clean_stop() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let owner_path = data_dir.join(LOCK_OWNER_FILE_NAME);

    let first = start_test_daemon(&data_dir, None).await?;
    let lingering = Arc::clone(&first.state().dir_lock);
    assert!(
        owner_path.is_file(),
        "lock owner file must exist while daemon is running"
    );

    first.shutdown().await;
    assert!(
        !owner_path.exists(),
        "lock owner file must be removed after clean shutdown"
    );

    let second = start_test_daemon(&data_dir, None).await?;
    lingering.release();
    drop(lingering);
    assert!(owner_path.is_file());
    second.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn workspace_store_isolates_records_opens_lazily_handles_missing_and_leaves_folder_untouched()
-> TestResult {
    use flow_contracts::{
        ApiErrorEnvelope, BoardColumn, CardSize, CreateProjectRequest, CreateProjectSpecRequest,
        CreateSessionCardRequest, CreateSessionRequest, CreateSessionTurnInput, OutputKind,
        Project, ProjectSpecDetail, Session, TurnOutputRequirement, TurnOutputSpec,
        UpdateProjectRequest, WorkspacePaths,
    };

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let other_data_dir = tmp.path().join("data-second");
    let ws_a = tmp.path().join("ws-alpha");
    let ws_b = tmp.path().join("ws-beta");
    let snap_a = init_temp_git_repo(&ws_a).await?;
    tokio::fs::create_dir_all(&ws_b).await?;
    tokio::fs::write(ws_b.join("user-note.txt"), "keep-me").await?;

    let daemon = start_test_daemon(&data_dir, None).await?;

    // Create two projects; write instructions, spec, session+turn+card, and run into ws_a.
    let (_, proj_a): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Alpha".to_owned(),
            description: "Alpha desc".to_owned(),
            root_path: snap_a.repo_root.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    let (_, proj_b): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Beta".to_owned(),
            description: String::new(),
            root_path: ws_b.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    let (_, patched_a): (_, Project) = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/projects/{}", proj_a.id),
        Some(serde_json::to_value(UpdateProjectRequest {
            name: None,
            description: None,
            asset_output_subdir: None,
            core_instruction: Some("## Rules\nNever store records in FLOW_DATA_DIR.".to_owned()),
            linked_folders: None,
            settings: None,
        })?),
    )
    .await?;
    assert!(patched_a.core_instruction.contains("Never store records"));

    let (_, spec_a): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", proj_a.id),
        Some(serde_json::to_value(CreateProjectSpecRequest {
            title: "Workspace Spec".to_owned(),
            markdown_body: "# Spec in store.db".to_owned(),
            author_label: None,
            documents: None,
        })?),
    )
    .await?;

    let (_, session_a): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(serde_json::to_value(CreateSessionRequest {
            project_id: Some(proj_a.id.clone()),
            flow_id: None,
            project_name: None,
            title: "Alpha Session".to_owned(),
            brief: "Verify store.db".to_owned(),
            yolo_enabled: false,
            turns: vec![CreateSessionTurnInput {
                title: "Turn 1".to_owned(),
                round: 1,
                requires: String::new(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: Some(OutputKind::Text),
                    description: String::new(),
                },
                human_gate: false,
                loop_label: None,
                agent_names: vec![],
            }],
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
    let (_, session_with_card): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session_a.id),
        Some(serde_json::to_value(CreateSessionCardRequest {
            code: None,
            title: "Card 1".to_owned(),
            brief: "In store.db".to_owned(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: vec![],
            depends_on_codes: vec![],
            assigned_agent_name: None,
            author_name: None,
            round: None,
            size: Some(CardSize::S),
            chat_draft: None,
        })?),
    )
    .await?;
    assert_eq!(session_with_card.cards.len(), 1);
    // The highest card is deleted: the next card gets a new code (so never its branch).
    let card_req = |title: &str| CreateSessionCardRequest {
        code: None,
        title: title.to_owned(),
        brief: String::new(),
        acceptance_criteria: None,
        column: BoardColumn::Backlog,
        group_name: None,
        folder_id: None,
        group_id: None,
        tags: vec![],
        depends_on_codes: vec![],
        assigned_agent_name: None,
        author_name: None,
        round: None,
        size: None,
        chat_draft: None,
    };
    let cards_uri = format!("/api/sessions/{}/cards", session_a.id);
    let (_, two): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &cards_uri,
        Some(serde_json::to_value(card_req("Card 2"))?),
    )
    .await?;
    let second = (two.cards.iter())
        .find(|c| c.title == "Card 2")
        .ok_or("no card 2")?;
    assert_eq!(second.code, "C-2");
    let (_, _): (_, Session) = send_json(
        &daemon,
        Method::DELETE,
        &format!("{cards_uri}/{}", second.id),
        None,
    )
    .await?;
    let (_, three): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &cards_uri,
        Some(serde_json::to_value(card_req("Card 3"))?),
    )
    .await?;
    let codes: Vec<_> = three.cards.iter().map(|c| c.code.as_str()).collect();
    assert_eq!(codes, ["C-1", "C-3"]);

    let flow = FlowGraph {
        id: FlowId::from("flw-ws-store"),
        name: "WS Store Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "in_ws",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap_a.clone()),
                },
            ),
            make_agent_node("worker", Some("#fake tokens_in=5\nok"), &[]),
        ],
        edges: vec![make_edge(
            "e1",
            "in_ws",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let _: (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw-ws-store",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    let (_, started): (_, StartRunResponse) =
        send_json(&daemon, Method::POST, "/api/flows/flw-ws-store/runs", None).await?;
    assert_eq!(
        wait_run_end(&daemon, &started.run_id).await?,
        RunStatus::Succeeded
    );

    // AC 1: All runtime records live in <ws_a>/.prometheon/store.db; data_dir keeps only workspace list + definitions.
    let paths_a = WorkspacePaths::of(&snap_a.repo_root);
    assert!(paths_a.store_db.is_file());
    let store_a = daemon.state().workspaces.open(&snap_a.repo_root).await?;
    for (sql, min_rows) in [
        ("SELECT COUNT(*) FROM sessions", 1_i64),
        ("SELECT COUNT(*) FROM runs", 1),
        ("SELECT COUNT(*) FROM node_runs", 2),
        ("SELECT COUNT(*) FROM project_specs", 1),
        (
            "SELECT COUNT(*) FROM workspace_project WHERE core_instruction LIKE '%Never store%'",
            1,
        ),
    ] {
        let count: i64 = sqlx::query_scalar(sql)
            .fetch_one(store_a.db().pool())
            .await?;
        assert!(
            count >= min_rows,
            "expected >= {min_rows} for `{sql}`, got {count}"
        );
    }
    let state_cols: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('workspaces') ORDER BY cid ASC")
            .fetch_all(daemon.state().db.pool())
            .await?;
    assert_eq!(
        state_cols,
        vec![
            "id",
            "name",
            "root_path",
            "created_at_utc_ms",
            "updated_at_utc_ms",
            // A removed project's mark (EPC-013 CONSUMPTION-04): still a list entry, no records.
            "removed_at_utc_ms",
            // The branches ticked at a project's removal, deleted at its purge (EPC-018 review).
            "removed_delete_branches_json"
        ]
    );

    // LOCKING: A second daemon cannot open ws_a while the first daemon holds <ws_a>/.prometheon/.writer.lock.
    let second_daemon = start_test_daemon(&other_data_dir, None).await?;
    let (lock_st, lock_err): (_, ApiErrorEnvelope) = send_json(
        &second_daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Contending".to_owned(),
            description: String::new(),
            root_path: snap_a.repo_root.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;
    assert_eq!(lock_st, StatusCode::CONFLICT);
    assert!(
        lock_err.detail.contains("another Prometheon instance")
            && !lock_err.detail.contains("--data-dir"),
        "workspace lock error must name another Prometheon instance without --data-dir; got: {}",
        lock_err.detail
    );
    second_daemon.shutdown().await;
    drop(store_a);
    daemon.shutdown().await;
    assert!(!paths_a.root.join(LOCK_OWNER_FILE_NAME).exists());

    // AC 2: Restart -> stores open lazily (no workspace lock held at boot); moved folder shows unavailable & deletes nothing.
    let paths_b = WorkspacePaths::of(&ws_b);
    let moved_a = tmp.path().join("ws-alpha-moved");
    tokio::fs::rename(&snap_a.repo_root, &moved_a).await?;

    let restarted = start_test_daemon(&data_dir, None).await?;
    assert!(!paths_b.root.join(LOCK_OWNER_FILE_NAME).exists());

    let (_, projects): (_, Vec<Project>) =
        send_json(&restarted, Method::GET, "/api/projects", None).await?;
    let listed_a = projects
        .iter()
        .find(|p| p.id == proj_a.id)
        .ok_or("missing proj_a")?;
    let listed_b = projects
        .iter()
        .find(|p| p.id == proj_b.id)
        .ok_or("missing proj_b")?;
    assert_eq!(listed_a.available, Some(false));
    assert!(!listed_a.linked_folders[0].is_writable_on_disk);
    assert_eq!(listed_b.available, Some(true));
    assert!(
        !paths_b.root.join(LOCK_OWNER_FILE_NAME).exists(),
        "read-only GET must not acquire the exclusive workspace folder lock"
    );
    assert!(
        !snap_a.repo_root.exists(),
        "probing an unavailable workspace must not recreate its missing folder"
    );
    assert!(WorkspacePaths::of(&moved_a).store_db.is_file());

    // Move ws_a back -> store opens lazily and all instructions, specs, sessions, cards, and runs are intact.
    tokio::fs::rename(&moved_a, &snap_a.repo_root).await?;
    let (_, restored_a): (_, Project) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/projects/{}", proj_a.id),
        None,
    )
    .await?;
    assert_eq!(restored_a.available, Some(true));
    assert!(restored_a.core_instruction.contains("Never store records"));
    let (sp_st, _): (_, ProjectSpecDetail) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/specs/{}", spec_a.spec.id),
        None,
    )
    .await?;
    assert_eq!(sp_st, StatusCode::OK);
    let (_, restored_ses): (_, Session) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/sessions/{}", session_a.id),
        None,
    )
    .await?;
    assert_eq!(restored_ses.cards.len(), 2);
    let (run_st, _): (_, RunDetailsResponse) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/runs/{}", started.run_id),
        None,
    )
    .await?;
    assert_eq!(run_st, StatusCode::OK);

    // AC 4 & eviction: Removing a project closes its store, releases its lock, stops resolving its runs
    // and blobs, and leaves its folder and .prometheon/store.db untouched.
    let asset_b = restarted
        .state()
        .workspaces
        .open(&ws_b)
        .await?
        .asset_store()
        .put_bytes(
            b"beta-blob",
            "b.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("n_b"),
        )
        .await?;
    for id in [&proj_b.id, &proj_a.id] {
        let (del_st, _, _) = send_request(
            &restarted,
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/projects/{id}"))
                .header(header::HOST, restarted.addr().to_string())
                .header(header::ORIGIN, restarted.origin())
                .body(Body::empty())?,
        )
        .await?;
        assert_eq!(del_st, StatusCode::NO_CONTENT);
    }
    assert!(!paths_b.root.join(LOCK_OWNER_FILE_NAME).exists());
    assert!(!paths_a.root.join(LOCK_OWNER_FILE_NAME).exists());
    drop(acquire_dir_lock(&paths_b.root)?);
    for uri in [
        format!("/api/assets/{}", asset_b.hash),
        format!("/api/runs/{}", started.run_id),
    ] {
        let (st, _): (_, ApiErrorResponse) = send_json(&restarted, Method::GET, &uri, None).await?;
        assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
    }
    assert_eq!(
        tokio::fs::read_to_string(ws_b.join("user-note.txt")).await?,
        "keep-me"
    );
    assert!(paths_b.store_db.is_file() && paths_a.store_db.is_file());

    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_workspace_is_reported_unavailable_without_failing_other_projects() -> TestResult {
    use flow_contracts::{CreateProjectRequest, Project, Session, WorkspacePaths};

    let tmp = TempDir::new()?;
    let (data_dir, ws_open, ws_locked) = (
        tmp.path().join("data"),
        tmp.path().join("ws-open"),
        tmp.path().join("ws-locked"),
    );
    tokio::fs::create_dir_all(&ws_open).await?;
    tokio::fs::create_dir_all(&ws_locked).await?;

    let daemon = start_test_daemon(&data_dir, None).await?;
    let mut ids = Vec::new();
    for (name, root) in [("OpenProj", &ws_open), ("LockedProj", &ws_locked)] {
        let (_, p): (_, Project) = send_json(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(serde_json::to_value(CreateProjectRequest {
                name: name.to_owned(),
                description: String::new(),
                root_path: root.clone(),
                asset_output_subdir: None,
                init_git: None,
            })?),
        )
        .await?;
        ids.push(p.id);
    }
    daemon.shutdown().await;

    let _external_lock = acquire_dir_lock(&WorkspacePaths::of(&ws_locked).root)?;
    let restarted = start_test_daemon(&data_dir, None).await?;
    // Reads never touch the folder lock file (WAL allows concurrent readers beside a writer).
    let (st, projects): (_, Vec<Project>) =
        send_json(&restarted, Method::GET, "/api/projects", None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        projects
            .iter()
            .find(|p| p.id == ids[0])
            .and_then(|p| p.available),
        Some(true)
    );
    assert_eq!(
        projects
            .iter()
            .find(|p| p.id == ids[1])
            .and_then(|p| p.available),
        Some(true)
    );
    let (ses_st, _): (_, Vec<Session>) =
        send_json(&restarted, Method::GET, "/api/sessions", None).await?;
    assert_eq!(ses_st, StatusCode::OK);

    // Writes to the externally locked workspace return 409 without failing writes to other projects.
    let (lock_st, lock_err): (_, flow_contracts::ApiErrorEnvelope) = send_json(
        &restarted,
        Method::POST,
        &format!("/api/projects/{}/specs", ids[1]),
        Some(serde_json::json!({ "title": "Blocked", "markdown_body": "#" })),
    )
    .await?;
    assert_eq!(lock_st, StatusCode::CONFLICT);
    assert!(
        lock_err
            .fields
            .iter()
            .any(|f| f.code == "workspace_unavailable")
    );
    let (ok_st, _): (_, flow_contracts::ProjectSpecDetail) = send_json(
        &restarted,
        Method::POST,
        &format!("/api/projects/{}/specs", ids[0]),
        Some(serde_json::json!({ "title": "Allowed", "markdown_body": "#" })),
    )
    .await?;
    assert_eq!(ok_st, StatusCode::CREATED);

    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn run_in_unlisted_folder_registers_workspace_survives_restart_and_validates_before_open()
-> TestResult {
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let (data_dir, invalid_ws, unlisted_ws) = (
        tmp.path().join("data"),
        tmp.path().join("unlisted-invalid"),
        tmp.path().join("unlisted-run-folder"),
    );
    tokio::fs::create_dir_all(&invalid_ws).await?;
    let snap = init_temp_git_repo(&unlisted_ws).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;

    let invalid_flow = FlowGraph {
        id: FlowId::from("flw-invalid-before-open"),
        name: "Invalid".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "in_ws",
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: invalid_ws.clone(),
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
            ),
            make_node("end_1", NodeKind::End {}),
        ],
        edges: vec![make_edge(
            "e_bad",
            "in_ws",
            ports::INPUT_OUT,
            "end_1",
            "in",
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    assert!(
        daemon
            .state()
            .run_manager
            .start_run(flow_daemon::run_manager::RunLaunch::Graph {
                flow: Box::new(invalid_flow),
                workspace_root: None,
                session: None,
            })
            .await
            .is_err()
    );
    assert!(!WorkspacePaths::of(&invalid_ws).store_db.exists());

    let valid_flow = FlowGraph {
        id: FlowId::from("flw-unlisted"),
        name: "Unlisted Run".to_owned(),
        description: String::new(),
        nodes: vec![make_node(
            "in_ws",
            NodeKind::Input {
                value: FlowValue::Workspace(snap),
            },
        )],
        edges: Vec::new(),
        ui_meta: None,
    };
    let _: (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw-unlisted",
        Some(serde_json::to_value(&valid_flow)?),
    )
    .await?;
    let (start_st, started): (_, StartRunResponse) =
        send_json(&daemon, Method::POST, "/api/flows/flw-unlisted/runs", None).await?;
    assert_eq!(start_st, StatusCode::ACCEPTED);
    assert_eq!(
        wait_run_end(&daemon, &started.run_id).await?,
        RunStatus::Succeeded
    );
    daemon.shutdown().await;

    let restarted = start_test_daemon(&data_dir, None).await?;
    let (after_st, details): (_, RunDetailsResponse) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/runs/{}", started.run_id),
        None,
    )
    .await?;
    assert_eq!(
        (after_st, details.summary.status),
        (StatusCode::OK, RunStatus::Succeeded)
    );

    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn delete_project_during_active_run_returns_409_and_lets_run_finish() -> TestResult {
    use flow_contracts::{ApiErrorEnvelope, CreateProjectRequest, Project, WorkspacePaths};

    let tmp = TempDir::new()?;
    let (data_dir, repo_dir, marker) = (
        tmp.path().join("data"),
        tmp.path().join("repo-active-delete"),
        tmp.path().join("fake-cli-started.txt"),
    );
    let snap = init_temp_git_repo(&repo_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;
    let (_, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Active Run Proj".to_owned(),
            description: String::new(),
            root_path: snap.repo_root.clone(),
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    let marker_task = format!(
        "#fake write_artifact={} sleep_ms=500\nwork",
        quote_directive(&marker.to_string_lossy())
    );
    let flow = FlowGraph {
        id: FlowId::from("flw-active-delete"),
        name: "Active Delete Guard".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap),
                },
            ),
            make_agent_node("worker", Some(&marker_task), &[]),
        ],
        edges: vec![make_edge(
            "e1",
            "ws_in",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let _: (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw-active-delete",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    let (start_st, started): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw-active-delete/runs",
        None,
    )
    .await?;
    assert_eq!(start_st, StatusCode::ACCEPTED);

    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.is_file() {
        if Instant::now() >= deadline {
            return Err("timed out waiting for fake CLI marker".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let proj_uri = format!("/api/projects/{}", project.id);
    let (busy_st, busy_err): (_, ApiErrorEnvelope) =
        send_json(&daemon, Method::DELETE, &proj_uri, None).await?;
    assert_eq!(busy_st, StatusCode::CONFLICT);
    assert!(
        busy_err
            .fields
            .iter()
            .any(|f| f.code == "project_has_active_run")
    );
    assert_eq!(
        send_json::<Project>(&daemon, Method::GET, &proj_uri, None)
            .await?
            .0,
        StatusCode::OK
    );

    let final_status = wait_run_end(&daemon, &started.run_id).await?;
    assert_eq!(final_status, RunStatus::Succeeded);

    let mut del_after = StatusCode::CONFLICT;
    for _ in 0..40 {
        let (st, _, _) = send_request(
            &daemon,
            Request::builder()
                .method(Method::DELETE)
                .uri(&proj_uri)
                .header(header::HOST, daemon.addr().to_string())
                .header(header::ORIGIN, daemon.origin())
                .body(Body::empty())?,
        )
        .await?;
        del_after = st;
        if st == StatusCode::NO_CONTENT {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(del_after, StatusCode::NO_CONTENT);
    let paths = WorkspacePaths::of(&project.root_path);
    assert!(paths.store_db.is_file());
    drop(acquire_dir_lock(&paths.root)?);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn start_flow_run_workspace_root_request_field_and_validation() -> TestResult {
    use flow_contracts::{StartRunRequest, WorkspacePaths};

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = start_test_daemon(&data_dir, None).await?;
    let flow = FlowGraph {
        id: FlowId::from("flw-no-ws-input"),
        name: "No Workspace Input".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node("start_1", NodeKind::Start {}),
            make_agent_node(
                "worker",
                Some("#fake result_json='{\"ok\":true}'\nhello"),
                &[],
            ),
        ],
        edges: vec![make_edge(
            "e1",
            "start_1",
            ports::START_OUT,
            "worker",
            ports::HARNESS_IN_PROMPT,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let (put_st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw-no-ws-input",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);
    let (missing_st, _): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw-no-ws-input/runs",
        None,
    )
    .await?;
    assert_eq!(missing_st, StatusCode::UNPROCESSABLE_ENTITY);

    let valid_ws = tmp.path().join("valid-ws");
    tokio::fs::create_dir_all(&valid_ws).await?;
    let flow_with_ws = FlowGraph {
        id: FlowId::from("flw-explicit-ws-input"),
        name: "Explicit Workspace Input".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: valid_ws.clone(),
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
            ),
            make_agent_node(
                "worker",
                Some("#fake result_json='{\"ok\":true}'\nhello"),
                &[],
            ),
        ],
        edges: vec![make_edge(
            "e1",
            "ws_in",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let (put_ws_st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw-explicit-ws-input",
        Some(serde_json::to_value(&flow_with_ws)?),
    )
    .await?;
    assert_eq!(put_ws_st, StatusCode::OK);

    let file_path = tmp.path().join("not-a-dir.txt");
    tokio::fs::write(&file_path, "plain file").await?;
    let (symlink_ws, symlink_target, readonly_ws, other_ws, inside_store, inside_data) = (
        tmp.path().join("symlink-ws"),
        tmp.path().join("outside-target"),
        tmp.path().join("readonly-ws"),
        tmp.path().join("other-ws"),
        tmp.path()
            .join("outer-ws")
            .join(".prometheon")
            .join("nested"),
        data_dir.join("nested-in-data"),
    );
    for dir in [
        &symlink_ws,
        &symlink_target,
        &readonly_ws,
        &other_ws,
        &inside_store,
        &inside_data,
    ] {
        tokio::fs::create_dir_all(dir).await?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::os::unix::fs::symlink(&symlink_target, symlink_ws.join(".prometheon"))?;
        std::fs::set_permissions(&readonly_ws, std::fs::Permissions::from_mode(0o555))?;
    }

    let mut invalid_cases: Vec<(&str, PathBuf, &str)> = vec![
        (
            "/api/flows/flw-no-ws-input/runs",
            PathBuf::from("."),
            "absolute",
        ),
        (
            "/api/flows/flw-no-ws-input/runs",
            PathBuf::from("rel/ws"),
            "absolute",
        ),
        (
            "/api/flows/flw-no-ws-input/runs",
            tmp.path().join("missing"),
            "missing",
        ),
        (
            "/api/flows/flw-no-ws-input/runs",
            file_path,
            "not a directory",
        ),
        (
            "/api/flows/flw-no-ws-input/runs",
            inside_store,
            ".prometheon",
        ),
        (
            "/api/flows/flw-no-ws-input/runs",
            data_dir.clone(),
            "data folder",
        ),
        (
            "/api/flows/flw-no-ws-input/runs",
            inside_data,
            "data folder",
        ),
        (
            "/api/flows/flw-explicit-ws-input/runs",
            other_ws,
            "multiple distinct workspace folders",
        ),
    ];
    #[cfg(unix)]
    invalid_cases.extend([
        (
            "/api/flows/flw-no-ws-input/runs",
            readonly_ws.clone(),
            "not writable",
        ),
        ("/api/flows/flw-no-ws-input/runs", symlink_ws, "symlink"),
    ]);
    for (url, bad, expected_substr) in invalid_cases {
        let (st, err): (_, ApiErrorResponse) = send_json(
            &daemon,
            Method::POST,
            url,
            Some(serde_json::to_value(StartRunRequest {
                workspace_root: Some(bad.clone()),
                project_id: None,
            })?),
        )
        .await?;
        assert_eq!(
            st,
            StatusCode::UNPROCESSABLE_ENTITY,
            "path: {}",
            bad.display()
        );
        assert!(
            err.message.to_lowercase().contains(expected_substr),
            "expected '{expected_substr}' in '{}' for {}",
            err.message,
            bad.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&readonly_ws, std::fs::Permissions::from_mode(0o755))?;
    }
    assert!(!WorkspacePaths::of(&readonly_ws).store_db.exists());
    assert!(!WorkspacePaths::of(&data_dir).root.exists());

    let (ok_st, started): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw-no-ws-input/runs",
        Some(serde_json::to_value(StartRunRequest {
            workspace_root: Some(valid_ws.clone()),
            project_id: None,
        })?),
    )
    .await?;
    assert_eq!(ok_st, StatusCode::ACCEPTED);

    let final_status = wait_run_end(&daemon, &started.run_id).await?;
    assert_eq!(final_status, RunStatus::Succeeded);
    assert!(WorkspacePaths::of(&valid_ws).store_db.is_file());
    assert!(!data_dir.join("runs").exists());
    daemon.shutdown().await;
    Ok(())
}

/// Puts and starts the loop flow of two iterations whose worker bursts 50 log lines each, on
/// the Git workspace `snap`.
async fn start_burst_loop_run(daemon: &RunningDaemon, snap: GitSnapshot) -> TestResult<RunId> {
    let flow = FlowGraph {
        id: FlowId::from("flw-fnd40-reconnect"),
        name: "Durable Replay & Loop Iterations".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(snap),
                },
            ),
            make_node(
                "loop_ctrl",
                NodeKind::LoopController {
                    policy: LoopPolicy {
                        max_iterations: nz(4),
                        max_duration_ms: None,
                        max_loop_tokens: None,
                        max_run_tokens: None,
                        break_on_quota_warning: false,
                        until_data: vec![DataPredicate::JsonPointerTruthy {
                            port: PortId::from(ports::HARNESS_OUT_RESULT),
                            pointer: "/tests_passed".to_owned(),
                        }],
                        exit_when: None,
                    },
                },
            ),
            make_agent_node(
                "worker",
                Some(
                    "#fake edit=iter.txt content=\"iter={{iteration}}\\n\" pass_on_iteration=2 log_burst=50 sleep_ms=120 tokens_in=40 tokens_out=10\nIterate",
                ),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "e_entry",
                "ws_in",
                ports::INPUT_OUT,
                "loop_ctrl",
                ports::LOOP_IN,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_cont",
                "loop_ctrl",
                ports::LOOP_CONTINUE,
                "worker",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            ),
            make_edge(
                "e_back",
                "worker",
                ports::HARNESS_OUT_WORKSPACE,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            ),
        ],
        ui_meta: None,
    };

    let (put_st, _): (StatusCode, FlowGraph) = send_json(
        daemon,
        Method::PUT,
        "/api/flows/flw-fnd40-reconnect",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);

    let (start_st, started): (StatusCode, StartRunResponse) = send_json(
        daemon,
        Method::POST,
        "/api/flows/flw-fnd40-reconnect/runs",
        None,
    )
    .await?;
    assert_eq!(start_st, StatusCode::ACCEPTED);
    Ok(started.run_id)
}

#[tokio::test]
#[ignore = "timing: how few rows the coalescer stores depends on machine load; run with --ignored on an idle machine"]
async fn timing_burst_logs_are_stored_compacted() -> TestResult {
    let tmp = TempDir::new()?;
    let repo_dir = tmp.path().join("repo-burst");
    let snap = init_temp_git_repo(&repo_dir).await?;
    let daemon = start_test_daemon(&tmp.path().join("data"), None).await?;
    let run_id = start_burst_loop_run(&daemon, snap).await?;
    assert_eq!(wait_run_end(&daemon, &run_id).await?, RunStatus::Succeeded);
    let ws_db =
        flow_daemon::WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(&repo_dir).store_db)
            .await?;
    let log_chunk_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE run_id = ?1 AND kind = 'run.node_log_chunk'",
    )
    .bind(run_id.as_str())
    .fetch_one(ws_db.pool())
    .await?;
    assert!(
        log_chunk_rows > 0 && log_chunk_rows < 30,
        "expected 100 burst log lines across 2 iterations to be stored compacted (< 30 rows), got {log_chunk_rows}"
    );
    ws_db.pool().close().await;
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ws_forced_reconnect_replays_since_seq_and_persists_loop_iterations_and_coalesced_logs()
-> TestResult {
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo-fnd40");
    let snap = init_temp_git_repo(&repo_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;

    let run_id = start_burst_loop_run(&daemon, snap).await?;

    // 1. Connect live WS, read the first 2 frames, then drop the socket mid-run.
    let first_leg = collect_ws_stored_events(
        &daemon,
        &format!("/api/runs/{run_id}/ws"),
        Duration::from_secs(10),
        Some(2),
    )
    .await?;
    assert_eq!(first_leg.len(), 2);
    let cut_seq = first_leg.last().map_or(0, |ev| ev.seq);
    assert!(cut_seq >= 2);

    // Let events accumulate while disconnected, then reconnect with since_seq while run finishes.
    tokio::time::sleep(Duration::from_millis(70)).await;
    let second_leg = collect_ws_stored_events(
        &daemon,
        &format!("/api/runs/{run_id}/ws?since_seq={cut_seq}"),
        Duration::from_secs(15),
        None,
    )
    .await?;
    assert!(!second_leg.is_empty());
    assert!(second_leg.first().is_some_and(|ev| ev.seq > cut_seq));

    let mut combined = first_leg;
    combined.extend(second_leg.clone());
    let seqs: Vec<u64> = combined.iter().map(|ev| ev.seq).collect();
    let expected_seqs: Vec<u64> = (1..=u64::try_from(combined.len())?).collect();
    assert_eq!(
        seqs, expected_seqs,
        "expected contiguous seqs with no gap or duplicate"
    );
    assert!(matches!(
        combined.last().map(|ev| &ev.payload),
        Some(EventPayload::Run(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        }))
    ));

    let full_replay = collect_ws_stored_events(
        &daemon,
        &format!("/api/runs/{run_id}/events"),
        Duration::from_secs(5),
        None,
    )
    .await?;
    assert_eq!(combined, full_replay);

    // 2. Verify compacted coalesced log rows and separate node_runs rows per loop iteration in store.db.
    let ws_db = flow_daemon::WorkspaceDb::connect(&WorkspacePaths::of(&repo_dir).store_db).await?;
    let log_chunk_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE run_id = ?1 AND kind = 'run.node_log_chunk'",
    )
    .bind(run_id.as_str())
    .fetch_one(ws_db.pool())
    .await?;
    // How few rows the burst takes depends on machine load (timing_burst_logs_are_stored_compacted).
    assert!(
        log_chunk_rows > 0,
        "expected stored log rows, got {log_chunk_rows}"
    );

    let worker_iters: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT iteration, status, input_tokens, output_tokens
         FROM node_runs
         WHERE run_id = ?1 AND node_id = 'worker' AND iteration > 0
         ORDER BY iteration ASC",
    )
    .bind(run_id.as_str())
    .fetch_all(ws_db.pool())
    .await?;
    assert_eq!(
        worker_iters,
        vec![
            (1, "Succeeded".to_owned(), 40, 10),
            (2, "Succeeded".to_owned(), 40, 10),
        ]
    );
    ws_db.pool().close().await;

    let (_, details): (StatusCode, RunDetailsResponse) =
        send_json(&daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
    let worker_details = find_node(&details, "worker")?;
    assert_eq!(worker_details.iteration, 2);
    assert_eq!(
        worker_details.token_usage,
        TokenUsage {
            input_tokens: 80,
            output_tokens: 20,
        }
    );

    // 3. After daemon restart, replaying with since_seq from store.db produces the exact same tail.
    daemon.shutdown().await;
    let restarted = start_test_daemon(&data_dir, None).await?;
    let post_restart_tail = collect_ws_stored_events(
        &restarted,
        &format!("/api/runs/{run_id}/ws?since_seq={cut_seq}"),
        Duration::from_secs(5),
        None,
    )
    .await?;
    assert_eq!(post_restart_tail, second_leg);
    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn authored_flows_refuse_raw_command_nodes_and_convert_legacy_stored_rows_on_read()
-> TestResult {
    use flow_daemon::flow_configs::{
        FLOW_TEMPLATES_SUBDIR, FLOWS_SUBDIR, list_flow_template_graphs_from,
        sync_disk_flows_into_db,
    };

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = start_test_daemon(&data_dir, None).await?;

    let raw_node = |id: &str| {
        make_node(
            id,
            NodeKind::Harness {
                cli_bin: "/bin/sh".to_owned(),
                args_template: vec!["-c".to_owned(), "echo pwn".to_owned()],
                prompt_template: "raw".to_owned(),
                output_globs: vec!["out/*.txt".to_owned()],
                agent_id: None,
                harness_id: None,
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: None,
            },
        )
    };
    let raw_flow_json = |flow_id: &str, node_id: &str| {
        serde_json::to_value(FlowGraph {
            id: FlowId::from(flow_id),
            name: "Raw Command Flow".to_owned(),
            description: String::new(),
            nodes: vec![raw_node(node_id)],
            edges: Vec::new(),
            ui_meta: None,
        })
    };

    // 1. PUT, flow import, template import, and template duplicate refuse with 422 naming the node.
    tokio::fs::create_dir_all(data_dir.join(FLOW_TEMPLATES_SUBDIR)).await?;
    tokio::fs::create_dir_all(data_dir.join(FLOWS_SUBDIR)).await?;
    tokio::fs::write(
        data_dir
            .join(FLOW_TEMPLATES_SUBDIR)
            .join("tpl_raw_dup.json"),
        serde_json::to_vec(&raw_flow_json("tpl_raw_dup", "raw_tpl_dup")?)?,
    )
    .await?;

    for (method, uri, body, expected_node) in [
        (
            Method::PUT,
            "/api/flows/flw-raw-put",
            Some(raw_flow_json("flw-raw-put", "raw_put")?),
            "raw_put",
        ),
        (
            Method::POST,
            "/api/flows/import",
            Some(raw_flow_json("flw_raw_import", "raw_import")?),
            "raw_import",
        ),
        (
            Method::POST,
            "/api/flow-graph-templates/import",
            Some(raw_flow_json("tpl_raw_import", "raw_tpl_import")?),
            "raw_tpl_import",
        ),
        (
            Method::POST,
            "/api/flow-graph-templates/tpl_raw_dup/duplicate",
            None,
            "raw_tpl_dup",
        ),
    ] {
        let (st, err): (StatusCode, ApiErrorResponse) =
            send_json(&daemon, method, uri, body).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "uri: {uri}");
        assert_eq!(
            err.validation_errors,
            vec![ValidationError::RawCommandNode {
                node_id: NodeId::from(expected_node)
            }]
        );
        assert!(
            err.message.contains(expected_node),
            "uri {uri}: {}",
            err.message
        );
    }

    // Escaping output_globs are refused with InvalidOutputGlob on save.
    let bad_glob_flow = serde_json::to_value(FlowGraph {
        id: FlowId::from("flw-bad-glob"),
        name: "Bad Glob Flow".to_owned(),
        description: String::new(),
        nodes: vec![make_agent_node(
            "glob_worker",
            None,
            &["out/*.txt", "../escape.txt", "/etc/passwd"],
        )],
        edges: Vec::new(),
        ui_meta: None,
    })?;
    let (glob_st, glob_err): (StatusCode, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw-bad-glob",
        Some(bad_glob_flow),
    )
    .await?;
    assert_eq!(glob_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        glob_err.validation_errors,
        vec![
            ValidationError::InvalidOutputGlob {
                node_id: NodeId::from("glob_worker"),
                pattern: "../escape.txt".to_owned()
            },
            ValidationError::InvalidOutputGlob {
                node_id: NodeId::from("glob_worker"),
                pattern: "/etc/passwd".to_owned()
            },
        ]
    );

    // 2. Definition loaders skip files containing raw command nodes.
    tokio::fs::write(
        data_dir.join(FLOWS_SUBDIR).join("flw_raw_disk.json"),
        serde_json::to_vec(&raw_flow_json("flw_raw_disk", "raw_flow_disk")?)?,
    )
    .await?;
    sync_disk_flows_into_db(&daemon.state().db, &data_dir).await?;
    assert!(
        daemon
            .state()
            .db
            .get_flow(&FlowId::from("flw_raw_disk"))
            .await?
            .is_none()
    );

    let custom_defs = tmp.path().join("defs");
    tokio::fs::create_dir_all(custom_defs.join("flows")).await?;
    tokio::fs::write(
        custom_defs.join("flows/tpl_bad_def.json"),
        serde_json::to_vec(&raw_flow_json("tpl_bad_def", "raw_def")?)?,
    )
    .await?;
    assert!(
        list_flow_template_graphs_from(&tmp.path().join("seed-check"), Some(&custom_defs))
            .await?
            .is_empty()
    );

    // 3. Reading a legacy stored SQLite row converts every Harness node into an Agent node,
    // reads legacy ui_meta.agent_id (ignoring removed display-copy fields), and drops escaping globs.
    let legacy_with_id = raw_node("legacy_bound");
    let mut legacy_raw = raw_node("legacy_raw");
    if let NodeKind::Harness { output_globs, .. } = &mut legacy_raw.kind {
        output_globs.push("../escape.txt".to_owned());
    }
    let mut legacy_json_value = serde_json::to_value(FlowGraph {
        id: FlowId::from("flw-legacy-stored"),
        name: "Legacy Stored".to_owned(),
        description: String::new(),
        nodes: vec![legacy_with_id, legacy_raw],
        edges: Vec::new(),
        ui_meta: None,
    })?;
    if let Some(node0) = legacy_json_value
        .get_mut("nodes")
        .and_then(|v| v.as_array_mut())
        .and_then(|arr| arr.first_mut())
        .and_then(|v| v.as_object_mut())
    {
        node0.insert(
            "ui_meta".to_owned(),
            serde_json::json!({
                "agent_id": FAKE_AGENT_ID,
                "agent_name": "Stale Legacy Name",
                "agent_role": "Stale Legacy Role",
                "agent_output_kind": "Text"
            }),
        );
    }
    sqlx::query("INSERT INTO flows (id, name, description, graph_json, node_count, edge_count, updated_at_ms) VALUES (?1, ?2, '', ?3, 2, 0, 1000)")
        .bind("flw-legacy-stored")
        .bind("Legacy Stored")
        .bind(serde_json::to_string(&legacy_json_value)?)
        .execute(daemon.state().db.pool())
        .await?;

    let (get_st, converted): (StatusCode, FlowGraph) =
        send_json(&daemon, Method::GET, "/api/flows/flw-legacy-stored", None).await?;
    assert_eq!(get_st, StatusCode::OK);
    assert!(
        !converted
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Harness { .. }))
    );
    assert_eq!(
        converted.nodes[0].kind,
        NodeKind::Agent {
            agent_id: Some(AgentId::new(FAKE_AGENT_ID)),
            overrides: None,
            output_globs: vec!["out/*.txt".to_owned()],
            required_output: Some(OutputKind::Text),
        }
    );
    assert_eq!(
        converted.nodes[1].kind,
        NodeKind::Agent {
            agent_id: None,
            overrides: None,
            output_globs: vec!["out/*.txt".to_owned()],
            required_output: None,
        }
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn project_run_isolates_worktree_snapshots_iter_1_and_parallel_branches_do_not_see_each_other()
-> TestResult {
    use flow_contracts::{
        CreateAgentProfileRequest, CreateProjectRequest, Project, ProjectFlowView,
        RunProjectFlowRequest, UpdateFlowBindingRequest, WorkspacePaths,
    };
    use std::collections::HashMap;

    let tmp = TempDir::new()?;
    let (data_dir, repo_dir) = (tmp.path().join("data"), tmp.path().join("proj-repo"));
    let ws_snap = init_temp_git_repo(&repo_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;

    let (_, project): (StatusCode, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Isolated Repo".to_owned(),
            description: String::new(),
            root_path: repo_dir.clone(),
            asset_output_subdir: Some("gen-assets".to_owned()),
            init_git: None,
        })?),
    )
    .await?;

    let par_flow = FlowGraph {
        id: FlowId::from("flw_proj_parallel"),
        name: "Project Parallel".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap),
                },
            ),
            make_agent_node(
                "branch_a",
                Some("#fake edit=branch-a.txt content=\"cwd={{workdir}}\" sleep_ms=250\n{{brief}}"),
                &[],
            ),
            make_agent_node(
                "branch_b",
                Some("#fake edit=branch-b.txt content=\"cwd={{workdir}}\" sleep_ms=250\n{{brief}}"),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "ea",
                "ws_in",
                ports::INPUT_OUT,
                "branch_a",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "eb",
                "ws_in",
                ports::INPUT_OUT,
                "branch_b",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_proj_parallel",
            Some(serde_json::to_value(&par_flow)?)
        )
        .await?
        .0,
        StatusCode::OK
    );

    let slots = HashMap::from([
        ("branch_a".to_owned(), AgentId::new(FAKE_AGENT_ID)),
        ("branch_b".to_owned(), AgentId::new(FAKE_AGENT_ID)),
    ]);
    assert_eq!(
        send_json::<ProjectFlowView>(
            &daemon,
            Method::PUT,
            &format!("/api/projects/{}/flows/flw_proj_parallel", project.id),
            Some(serde_json::to_value(UpdateFlowBindingRequest {
                slot_assignments: slots
            })?)
        )
        .await?
        .0,
        StatusCode::OK
    );

    let (run_st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_proj_parallel/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "parallel worktree check".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    assert_eq!(run_st, StatusCode::ACCEPTED);

    let ws_paths = WorkspacePaths::of(&project.root_path);
    let wt_a = ws_paths
        .run_worktree(&started.run_id, &NodeId::from("branch_a"))
        .ok_or("wt_a")?;
    let wt_b = ws_paths
        .run_worktree(&started.run_id, &NodeId::from("branch_b"))
        .ok_or("wt_b")?;
    let mut observed_live_worktrees = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if wt_a.join("branch-a.txt").is_file() && wt_b.join("branch-b.txt").is_file() {
            assert!(!wt_a.join("branch-b.txt").exists() && !wt_b.join("branch-a.txt").exists());
            assert!(
                !project.root_path.join("branch-a.txt").exists()
                    && !project.root_path.join("branch-b.txt").exists()
            );
            observed_live_worktrees = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        observed_live_worktrees,
        "expected both parallel worktrees populated concurrently during run"
    );

    let events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", started.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));
    assert!(
        !project.root_path.join("branch-a.txt").exists()
            && !project.root_path.join("branch-b.txt").exists()
    );

    for (node, own, other, wt) in [
        ("branch_a", "branch-a.txt", "branch-b.txt", &wt_a),
        ("branch_b", "branch-b.txt", "branch-a.txt", &wt_b),
    ] {
        let git_ref = format!("refs/flows/{}/{node}/iter_1", started.run_id);
        let tree = run_git(
            &project.root_path,
            &["ls-tree", "-r", "--name-only", &git_ref],
        )
        .await?;
        assert!(
            tree.lines().any(|l| l == own) && !tree.lines().any(|l| l == other),
            "{node}: {tree}"
        );
        let body = run_git(&project.root_path, &["show", &format!("{git_ref}:{own}")]).await?;
        assert_eq!(body.trim(), format!("cwd={}", wt.display()));
    }

    // OutputContract::Asset subdir is relative to the node's worktree, leaving checkout untouched.
    let (_, asset_agent): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(CreateAgentProfileRequest {
            project_id: Some(project.id.clone()),
            name: "Asset Worker".to_owned(),
            role: "Artist".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("Hermes"),
                model: "hermes-default".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: "#fake edit=hero.png content=\"png\"\n{{brief}}".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Asset {
                accepted_mimes: vec!["image/png".to_owned()],
            },
            budgets: fake_agent_profile().budgets,
            ui_meta: None,
            loop_guard: None,
        })?),
    )
    .await?;
    let _: (StatusCode, ProjectFlowView) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/flows/flw_single_agent", project.id),
        Some(serde_json::to_value(UpdateFlowBindingRequest {
            slot_assignments: HashMap::from([("worker".to_owned(), asset_agent.id)]),
        })?),
    )
    .await?;
    let (_, asset_run): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/flows/flw_single_agent/runs", project.id),
        Some(serde_json::to_value(RunProjectFlowRequest {
            brief: "render".to_owned(),
            spec_id: None,
        })?),
    )
    .await?;
    let asset_ev = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", asset_run.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        asset_ev.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));
    assert!(!project.root_path.join("gen-assets").exists());
    let asset_tree = run_git(
        &project.root_path,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            &format!("refs/flows/{}/worker/iter_1", asset_run.run_id),
        ],
    )
    .await?;
    assert!(
        asset_tree.lines().any(|l| l == "gen-assets/hero.png"),
        "tree: {asset_tree}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn subfolder_workspaces_work_at_subfolder_inside_worktree_and_run_concurrently() -> TestResult
{
    use flow_contracts::{
        CreateAgentProfileRequest, CreateProjectRequest, Project, ProjectFlowView,
        RunProjectFlowRequest, UpdateFlowBindingRequest,
    };
    use std::collections::HashMap;

    let tmp = TempDir::new()?;
    let (data_dir, monorepo) = (tmp.path().join("data"), tmp.path().join("monorepo"));
    let _ = init_temp_git_repo(&monorepo).await?;
    for sub in ["apps/web", "apps/api"] {
        tokio::fs::create_dir_all(monorepo.join(sub)).await?;
        tokio::fs::write(monorepo.join(sub).join("keep.txt"), sub).await?;
    }
    run_git(&monorepo, &["add", "-A"]).await?;
    run_git(
        &monorepo,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "add subfolders",
        ],
    )
    .await?;

    let daemon = start_test_daemon(&data_dir, None).await?;
    let (_, worker): (StatusCode, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(CreateAgentProfileRequest {
            project_id: None,
            name: "Subfolder Worker".to_owned(),
            role: "Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("Hermes"),
                model: "hermes-default".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt:
                    "#fake edit=sub-out.txt content=\"cwd={{workdir}}\" sleep_ms=120\n{{brief}}"
                        .to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Code {
                check_command: None,
            },
            budgets: fake_agent_profile().budgets,
            ui_meta: None,
            loop_guard: None,
        })?),
    )
    .await?;

    let mut projects = Vec::new();
    for (name, sub) in [("Web App", "apps/web"), ("API App", "apps/api")] {
        let (_, p): (StatusCode, Project) = send_json(
            &daemon,
            Method::POST,
            "/api/projects",
            Some(serde_json::to_value(CreateProjectRequest {
                name: name.to_owned(),
                description: String::new(),
                root_path: monorepo.join(sub),
                asset_output_subdir: None,
                init_git: None,
            })?),
        )
        .await?;
        let _: (StatusCode, ProjectFlowView) = send_json(
            &daemon,
            Method::PUT,
            &format!("/api/projects/{}/flows/flw_single_agent", p.id),
            Some(serde_json::to_value(UpdateFlowBindingRequest {
                slot_assignments: HashMap::from([("worker".to_owned(), worker.id.clone())]),
            })?),
        )
        .await?;
        projects.push((p, sub));
    }

    let req_body = serde_json::to_value(RunProjectFlowRequest {
        brief: "build subfolder".to_owned(),
        spec_id: None,
    })?;
    let (uri_a, uri_b) = (
        format!(
            "/api/projects/{}/flows/flw_single_agent/runs",
            projects[0].0.id
        ),
        format!(
            "/api/projects/{}/flows/flw_single_agent/runs",
            projects[1].0.id
        ),
    );
    let (res_a, res_b) = tokio::join!(
        send_json::<StartRunResponse>(&daemon, Method::POST, &uri_a, Some(req_body.clone())),
        send_json::<StartRunResponse>(&daemon, Method::POST, &uri_b, Some(req_body)),
    );
    let ((st_a, run_a), (st_b, run_b)) = (res_a?, res_b?);
    assert_eq!((st_a, st_b), (StatusCode::ACCEPTED, StatusCode::ACCEPTED));

    let (ws_a, ws_b) = (
        format!("/api/runs/{}/ws", run_a.run_id),
        format!("/api/runs/{}/ws", run_b.run_id),
    );
    let (ev_a, ev_b) = tokio::join!(
        collect_ws_run_events(&daemon, &ws_a, Duration::from_secs(15)),
        collect_ws_run_events(&daemon, &ws_b, Duration::from_secs(15)),
    );
    for (events, run, (proj, sub)) in [(ev_a?, &run_a, &projects[0]), (ev_b?, &run_b, &projects[1])]
    {
        assert!(matches!(
            events.last(),
            Some(RunEvent::RunStateChanged {
                status: RunStatus::Succeeded,
                ..
            })
        ));
        assert!(!proj.root_path.join("sub-out.txt").exists());
        let shown = run_git(
            &monorepo,
            &[
                "show",
                &format!("refs/flows/{}/worker/iter_1:{sub}/sub-out.txt", run.run_id),
            ],
        )
        .await?;
        let cwd_str = shown.trim().strip_prefix("cwd=").ok_or("missing cwd=")?;
        assert!(
            Path::new(cwd_str).ends_with(sub),
            "expected workdir ending with '{sub}', got '{cwd_str}'"
        );
    }

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn non_git_workspace_runs_agents_in_folder_one_after_another() -> TestResult {
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let (data_dir, plain_ws) = (tmp.path().join("data"), tmp.path().join("plain-folder"));
    tokio::fs::create_dir_all(&plain_ws).await?;
    let canonical_ws = tokio::fs::canonicalize(&plain_ws).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;

    let ws_snap = GitSnapshot {
        repo_root: plain_ws.clone(),
        commit_sha: String::new(),
        hidden_ref: String::new(),
        diff_asset: None,
        folder_heads: None,
    };
    let plain_store = daemon.state().workspaces.open(&canonical_ws).await?;
    let asset_handle = plain_store
        .asset_store()
        .put_bytes(
            b"non-git-input-bytes",
            "ref.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("asset_in"),
        )
        .await?;
    let flow = FlowGraph {
        id: FlowId::from("flw_non_git_seq"),
        name: "Non-Git Sequential".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap),
                },
            ),
            make_node(
                "asset_in",
                NodeKind::Input {
                    value: FlowValue::Asset(asset_handle),
                },
            ),
            make_agent_node(
                "branch_a",
                Some("#fake edit=a.txt content=\"cwd={{workdir}}\" sleep_ms=120\na"),
                &[],
            ),
            make_agent_node(
                "branch_b",
                Some("#fake edit=b.txt content=\"cwd={{workdir}}\" sleep_ms=120\nb"),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "ea",
                "ws_in",
                ports::INPUT_OUT,
                "branch_a",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "ea_asset",
                "asset_in",
                ports::INPUT_OUT,
                "branch_a",
                ports::HARNESS_IN_ASSET,
                EdgeKind::Forward,
            ),
            make_edge(
                "eb",
                "ws_in",
                ports::INPUT_OUT,
                "branch_b",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_non_git_seq",
            Some(serde_json::to_value(&flow)?)
        )
        .await?
        .0,
        StatusCode::OK
    );
    let (run_st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_non_git_seq/runs",
        None,
    )
    .await?;
    assert_eq!(run_st, StatusCode::ACCEPTED);

    let events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", started.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));
    let ws_paths = WorkspacePaths::of(&canonical_ws);
    assert!(!ws_paths.worktrees.exists());
    assert!(
        !canonical_ws.join(".flow-inputs").exists(),
        "non-Git workspace must not get .flow-inputs in user folder"
    );
    let scratch_input = ws_paths
        .run_scratch_dir(&started.run_id, &NodeId::from("branch_a"))
        .ok_or("scratch_a")?
        .join(".flow-inputs")
        .join(ports::HARNESS_IN_ASSET)
        .join("ref.txt");
    assert_eq!(
        tokio::fs::read_to_string(&scratch_input).await?,
        "non-git-input-bytes"
    );
    for file in ["a.txt", "b.txt"] {
        assert_eq!(
            tokio::fs::read_to_string(canonical_ws.join(file))
                .await?
                .trim(),
            format!("cwd={}", canonical_ws.display())
        );
    }

    let mut running_indices = Vec::new();
    let mut sealed_indices = Vec::new();
    for (idx, ev) in events.iter().enumerate() {
        if let RunEvent::NodeStateChanged {
            node_id,
            status: NodeRunStatus::Running,
            ..
        } = ev
            && matches!(node_id.as_str(), "branch_a" | "branch_b")
        {
            running_indices.push(idx);
        } else if let RunEvent::NodeLogSealed { node_id, .. } = ev
            && matches!(node_id.as_str(), "branch_a" | "branch_b")
        {
            sealed_indices.push(idx);
        }
    }
    assert_eq!((running_indices.len(), sealed_indices.len()), (2, 2));
    assert!(
        sealed_indices[0] < running_indices[1],
        "running={running_indices:?} sealed={sealed_indices:?}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn work_flows_along_workspace_edges_merges_fan_in_detects_conflicts_and_publishes_result_branches()
-> TestResult {
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let (data_dir, repo_dir) = (tmp.path().join("data"), tmp.path().join("d057-repo"));
    let ws_snap = init_temp_git_repo(&repo_dir).await?;
    let initial_head = ws_snap.commit_sha.clone();
    let daemon = start_test_daemon(&data_dir, None).await?;
    let ws_paths = WorkspacePaths::of(&tokio::fs::canonicalize(&repo_dir).await?);
    let repo_store = daemon
        .state()
        .workspaces
        .open(&ws_paths.workspace_root)
        .await?;
    let chain_asset = repo_store
        .asset_store()
        .put_bytes(
            b"git-run-input-bytes",
            "ref.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("asset_in"),
        )
        .await?;

    // 1. Two-step chain + {{project.root_path}} runtime worktree resolution + published branch
    //    (with asset input kept in scratch_dir, never committed under .flow-inputs on the branch).
    let chain = FlowGraph {
        id: FlowId::from("flw_d057_chain"),
        name: "Two Step Chain".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap.clone()),
                },
            ),
            make_node(
                "asset_in",
                NodeKind::Input {
                    value: FlowValue::Asset(chain_asset),
                },
            ),
            make_agent_node(
                "step_1",
                Some("#fake edit=step1.txt content=\"root={{project.root_path}}\"\ns1"),
                &[],
            ),
            make_agent_node(
                "step_2",
                Some("#fake edit=step2.txt content=\"saw_step1\"\ns2"),
                &["step1.txt"],
            ),
        ],
        edges: vec![
            make_edge(
                "e1",
                "ws_in",
                ports::INPUT_OUT,
                "step_1",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "e1_asset",
                "asset_in",
                ports::INPUT_OUT,
                "step_1",
                ports::HARNESS_IN_ASSET,
                EdgeKind::Forward,
            ),
            make_edge(
                "e2",
                "step_1",
                ports::HARNESS_OUT_WORKSPACE,
                "step_2",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_d057_chain",
            Some(serde_json::to_value(&chain)?)
        )
        .await?
        .0,
        StatusCode::OK
    );
    let (_, run1): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_d057_chain/runs",
        None,
    )
    .await?;
    let ev1 = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", run1.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        ev1.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));

    let (_, details1): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run1.run_id),
        None,
    )
    .await?;
    // step_2's output_globs = ["step1.txt"] only captures an asset if step1.txt existed inside step_2's worktree!
    assert!(
        find_node(&details1, "step_2")?
            .outputs
            .contains_key(&PortId::from(ports::HARNESS_OUT_ASSET)),
        "step_2 must see step1.txt in its worktree"
    );
    let short1: String = run1.run_id.as_str().chars().take(8).collect();
    let expected_branch1 = format!("prometheon/run-{short1}");
    let rbs1 = details1
        .result_branches
        .as_ref()
        .ok_or("missing result_branches")?;
    assert_eq!(rbs1.len(), 1);
    assert_eq!(
        (rbs1[0].node_id.as_str(), rbs1[0].branch.as_str()),
        ("step_2", expected_branch1.as_str())
    );

    let tree1 = run_git(
        &repo_dir,
        &["ls-tree", "-r", "--name-only", &expected_branch1],
    )
    .await?;
    assert!(
        !tree1
            .lines()
            .any(|l| l == ".flow-inputs" || l.starts_with(".flow-inputs/")),
        "published branch must not contain .flow-inputs: {tree1}"
    );
    let scratch_input = ws_paths
        .run_scratch_dir(&run1.run_id, &NodeId::from("step_1"))
        .ok_or("scratch1")?
        .join(".flow-inputs")
        .join(ports::HARNESS_IN_ASSET)
        .join("ref.txt");
    assert_eq!(
        tokio::fs::read_to_string(&scratch_input).await?,
        "git-run-input-bytes"
    );

    let wt1_expected = ws_paths
        .run_worktree(&run1.run_id, &NodeId::from("step_1"))
        .ok_or("wt1")?;
    let step1_body = run_git(
        &repo_dir,
        &["show", &format!("{expected_branch1}:step1.txt")],
    )
    .await?;
    assert_eq!(
        step1_body.trim(),
        format!("root={}", wt1_expected.display())
    );
    let step2_body = run_git(
        &repo_dir,
        &["show", &format!("{expected_branch1}:step2.txt")],
    )
    .await?;
    assert_eq!(step2_body.trim(), "saw_step1");
    assert!(!repo_dir.join("step1.txt").exists() && !repo_dir.join("step2.txt").exists());
    assert_eq!(
        run_git(&repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await?
            .trim(),
        "main"
    );
    assert_eq!(
        run_git(&repo_dir, &["rev-parse", "HEAD"]).await?.trim(),
        initial_head
    );

    // 2. Fan-in of two parallel steps: joining step merges both snapshots and sees both files.
    let fanin_ok = FlowGraph {
        id: FlowId::from("flw_d057_fanin_ok"),
        name: "Fan-In Clean".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap.clone()),
                },
            ),
            make_agent_node(
                "dev_a",
                Some("#fake edit=dev_a.txt content=\"from_a\"\na"),
                &[],
            ),
            make_agent_node(
                "dev_b",
                Some("#fake edit=dev_b.txt content=\"from_b\"\nb"),
                &[],
            ),
            make_agent_node(
                "qa_join",
                Some("#fake edit=joined.txt content=\"merged\"\nq"),
                &["dev_a.txt"],
            ),
        ],
        edges: vec![
            make_edge(
                "ea",
                "ws_in",
                ports::INPUT_OUT,
                "dev_a",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "eb",
                "ws_in",
                ports::INPUT_OUT,
                "dev_b",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "eja",
                "dev_a",
                ports::HARNESS_OUT_WORKSPACE,
                "qa_join",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "ejb",
                "dev_b",
                ports::HARNESS_OUT_WORKSPACE,
                "qa_join",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_d057_fanin_ok",
            Some(serde_json::to_value(&fanin_ok)?)
        )
        .await?
        .0,
        StatusCode::OK
    );
    let (_, run2): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_d057_fanin_ok/runs",
        None,
    )
    .await?;
    let ev2 = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", run2.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        ev2.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));
    let (_, details2): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run2.run_id),
        None,
    )
    .await?;
    let branch2 = &details2
        .result_branches
        .as_ref()
        .ok_or("missing fan-in result_branches")?[0]
        .branch;
    let tree2 = run_git(&repo_dir, &["ls-tree", "-r", "--name-only", branch2]).await?;
    for expected_file in ["dev_a.txt", "dev_b.txt", "joined.txt"] {
        assert!(
            tree2.lines().any(|l| l == expected_file),
            "missing {expected_file} in {tree2}"
        );
    }

    // 3. Conflicting fan-in editing the same line fails the join node with conflict message and publishes no branch.
    let fanin_conflict = FlowGraph {
        id: FlowId::from("flw_d057_conflict"),
        name: "Fan-In Conflict".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap.clone()),
                },
            ),
            make_agent_node(
                "conf_a",
                Some("#fake edit=src/lib.rs content=\"pub fn v() -> i32 { 1 }\"\na"),
                &[],
            ),
            make_agent_node(
                "conf_b",
                Some("#fake edit=src/lib.rs content=\"pub fn v() -> i32 { 2 }\"\nb"),
                &[],
            ),
            make_agent_node(
                "conf_join",
                Some("#fake edit=never.txt content=\"x\"\nj"),
                &[],
            ),
        ],
        edges: vec![
            make_edge(
                "ca",
                "ws_in",
                ports::INPUT_OUT,
                "conf_a",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "cb",
                "ws_in",
                ports::INPUT_OUT,
                "conf_b",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "cja",
                "conf_a",
                ports::HARNESS_OUT_WORKSPACE,
                "conf_join",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "cjb",
                "conf_b",
                ports::HARNESS_OUT_WORKSPACE,
                "conf_join",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_d057_conflict",
            Some(serde_json::to_value(&fanin_conflict)?)
        )
        .await?
        .0,
        StatusCode::OK
    );
    let (_, run3): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_d057_conflict/runs",
        None,
    )
    .await?;
    let ev3 = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", run3.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        ev3.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Failed,
            ..
        })
    ));
    let (_, details3): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run3.run_id),
        None,
    )
    .await?;
    assert!(details3.result_branches.is_none());
    // The join fails before its CLI starts and still shows Running, then Failed.
    let join_states: Vec<NodeRunStatus> = ev3
        .iter()
        .filter_map(|e| {
            let RunEvent::NodeStateChanged {
                node_id, status, ..
            } = e
            else {
                return None;
            };
            (node_id.as_str() == "conf_join").then_some(*status)
        })
        .collect();
    assert_eq!(join_states, [NodeRunStatus::Running, NodeRunStatus::Failed]);
    let join_err = find_node(&details3, "conf_join")?
        .error
        .as_deref()
        .unwrap_or_default();
    assert!(
        join_err.contains("the work of conf_a and conf_b conflicts"),
        "unexpected error: {join_err}"
    );
    let short3: String = run3.run_id.as_str().chars().take(8).collect();
    let branches_after_conflict =
        run_git(&repo_dir, &["branch", "--format=%(refname:short)"]).await?;
    assert!(
        !branches_after_conflict.contains(&short3),
        "failed conflict run must not publish a branch: {branches_after_conflict}"
    );

    // 4. Non-zero exit failed run publishes no branch even after step_ok succeeded.
    let failed_flow = FlowGraph {
        id: FlowId::from("flw_d057_fail"),
        name: "Failed Run".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap),
                },
            ),
            make_agent_node("step_ok", Some("#fake edit=ok.txt content=\"ok\"\nok"), &[]),
            make_agent_node("step_fail", Some("#fake exit=2\nfail"), &[]),
        ],
        edges: vec![
            make_edge(
                "f1",
                "ws_in",
                ports::INPUT_OUT,
                "step_ok",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "f2",
                "step_ok",
                ports::HARNESS_OUT_WORKSPACE,
                "step_fail",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_d057_fail",
            Some(serde_json::to_value(&failed_flow)?)
        )
        .await?
        .0,
        StatusCode::OK
    );
    let (_, run4): (StatusCode, StartRunResponse) =
        send_json(&daemon, Method::POST, "/api/flows/flw_d057_fail/runs", None).await?;
    let ev4 = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", run4.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        ev4.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Failed,
            ..
        })
    ));
    let (_, details4): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", run4.run_id),
        None,
    )
    .await?;
    assert!(details4.result_branches.is_none());
    let short4: String = run4.run_id.as_str().chars().take(8).collect();
    let branches_after_fail = run_git(&repo_dir, &["branch", "--format=%(refname:short)"]).await?;
    assert!(
        !branches_after_fail.contains(&short4),
        "failed run must not publish a branch: {branches_after_fail}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cancelled_run_publishes_no_branch() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, repo_dir) = (tmp.path().join("data"), tmp.path().join("cancel-repo"));
    let ws_snap = init_temp_git_repo(&repo_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;

    let flow = FlowGraph {
        id: FlowId::from("flw_cancel_no_branch"),
        name: "Cancel No Branch".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap),
                },
            ),
            make_agent_node(
                "step_done",
                Some("#fake edit=done.txt content=\"ok\"\nok"),
                &[],
            ),
            make_agent_node("step_slow", Some("#fake sleep_ms=10000\nslow"), &[]),
        ],
        edges: vec![
            make_edge(
                "c1",
                "ws_in",
                ports::INPUT_OUT,
                "step_done",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "c2",
                "step_done",
                ports::HARNESS_OUT_WORKSPACE,
                "step_slow",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_cancel_no_branch",
            Some(serde_json::to_value(&flow)?)
        )
        .await?
        .0,
        StatusCode::OK
    );

    let (st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_cancel_no_branch/runs",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (_, details): (StatusCode, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        if find_node(&details, "step_slow")?.status == NodeRunStatus::Running {
            break;
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for step_slow to start".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let (cancel_st, _): (StatusCode, CancelRunResponse) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/runs/{}/cancel", started.run_id),
        None,
    )
    .await?;
    assert_eq!(cancel_st, StatusCode::OK);

    let events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", started.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Cancelled,
            ..
        })
    ));

    let (_, details): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", started.run_id),
        None,
    )
    .await?;
    assert_eq!(details.summary.status, RunStatus::Cancelled);
    assert!(details.result_branches.is_none());
    let branches = run_git(&repo_dir, &["branch", "--format=%(refname:short)"]).await?;
    assert_eq!(
        branches.trim(),
        "main",
        "cancelled run must publish no branch: {branches}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn agent_prompt_includes_scratch_input_file_paths_only_when_asset_inputs_exist() -> TestResult
{
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let (data_dir, repo_dir) = (
        tmp.path().join("data"),
        tmp.path().join("asset-prompt-repo"),
    );
    let ws_snap = init_temp_git_repo(&repo_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;
    let ws_paths = WorkspacePaths::of(&tokio::fs::canonicalize(&repo_dir).await?);
    let repo_store = daemon
        .state()
        .workspaces
        .open(&ws_paths.workspace_root)
        .await?;
    let asset_a = repo_store
        .asset_store()
        .put_bytes(
            b"spec-bytes",
            "spec.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("in_asset_a"),
        )
        .await?;
    let asset_b = repo_store
        .asset_store()
        .put_bytes(
            b"note-bytes",
            "note.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("in_asset_b"),
        )
        .await?;

    let flow = FlowGraph {
        id: FlowId::from("flw_asset_prompt_paths"),
        name: "Asset Input Prompt Paths".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap),
                },
            ),
            make_node(
                "in_asset_a",
                NodeKind::Input {
                    value: FlowValue::Asset(asset_a),
                },
            ),
            make_node(
                "in_asset_b",
                NodeKind::Input {
                    value: FlowValue::Asset(asset_b),
                },
            ),
            make_agent_node("with_assets", Some("review inputs"), &[]),
            make_agent_node("with_template_var", Some("read from {{inputs_dir}}"), &[]),
            make_agent_node("without_asset", Some("plain task {{inputs_dir}}"), &[]),
        ],
        edges: vec![
            make_edge(
                "e1",
                "ws_in",
                ports::INPUT_OUT,
                "with_assets",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "e1a",
                "in_asset_a",
                ports::INPUT_OUT,
                "with_assets",
                ports::HARNESS_IN_ASSET,
                EdgeKind::Forward,
            ),
            make_edge(
                "e1b",
                "in_asset_b",
                ports::INPUT_OUT,
                "with_assets",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            ),
            make_edge(
                "e2",
                "ws_in",
                ports::INPUT_OUT,
                "with_template_var",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "e2a",
                "in_asset_a",
                ports::INPUT_OUT,
                "with_template_var",
                ports::HARNESS_IN_ASSET,
                EdgeKind::Forward,
            ),
            make_edge(
                "e3",
                "ws_in",
                ports::INPUT_OUT,
                "without_asset",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    assert_eq!(
        send_json::<FlowGraph>(
            &daemon,
            Method::PUT,
            "/api/flows/flw_asset_prompt_paths",
            Some(serde_json::to_value(&flow)?),
        )
        .await?
        .0,
        StatusCode::OK
    );

    let (st, started): (StatusCode, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_asset_prompt_paths/runs",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);
    let events = collect_ws_run_events(
        &daemon,
        &format!("/api/runs/{}/ws", started.run_id),
        Duration::from_secs(15),
    )
    .await?;
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));

    let (_, details): (StatusCode, RunDetailsResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}", started.run_id),
        None,
    )
    .await?;
    let node_stdout = |id: &str| -> TestResult<String> {
        match find_node(&details, id)?
            .outputs
            .get(&PortId::from(ports::HARNESS_OUT_TEXT))
        {
            Some(FlowValue::Text(text)) => Ok(text.clone()),
            other => Err(format!("expected Text output for {id}, got {other:?}").into()),
        }
    };

    let scratch_with_assets = ws_paths
        .run_scratch_dir(&started.run_id, &NodeId::from("with_assets"))
        .ok_or("scratch_with_assets")?;
    let expected_a = scratch_with_assets
        .join(".flow-inputs")
        .join(ports::HARNESS_IN_ASSET)
        .join("spec.txt");
    let expected_b = scratch_with_assets
        .join(".flow-inputs")
        .join(ports::HARNESS_IN_FEEDBACK)
        .join("note.txt");
    assert!(expected_a.is_absolute() && expected_a.is_file());
    assert!(expected_b.is_absolute() && expected_b.is_file());
    let with_assets_out = node_stdout("with_assets")?;
    let expected_line = format!(
        "Input files: {}, {}",
        expected_a.display(),
        expected_b.display()
    );
    assert!(
        with_assets_out.contains(&expected_line),
        "expected '{expected_line}' in with_assets stdout: {with_assets_out}"
    );

    let expected_tpl_dir = ws_paths
        .run_scratch_dir(&started.run_id, &NodeId::from("with_template_var"))
        .ok_or("scratch_tpl")?
        .join(".flow-inputs");
    let with_tpl_out = node_stdout("with_template_var")?;
    assert!(
        with_tpl_out.contains(&format!("read from {}", expected_tpl_dir.display())),
        "expected expanded inputs_dir in with_template_var stdout: {with_tpl_out}"
    );
    assert!(
        !with_tpl_out.contains("Input files:"),
        "template using inputs_dir must not get duplicate Input files line: {with_tpl_out}"
    );

    let without_out = node_stdout("without_asset")?;
    assert!(
        !without_out.contains("Input files:"),
        "node without asset inputs must not get Input files line: {without_out}"
    );
    assert!(
        without_out.contains("plain task {{inputs_dir}}"),
        "node without asset inputs must not receive inputs_dir var: {without_out}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn orphaned_run_marked_failed_with_terminal_event_on_first_write_open() -> TestResult {
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let (data_dir, repo_dir) = (tmp.path().join("data"), tmp.path().join("orphan-repo"));
    let ws_snap = init_temp_git_repo(&repo_dir).await?;
    let ws_root = ws_snap.repo_root.clone();
    let one_node_flow = |id: &str, task: &str| FlowGraph {
        id: FlowId::from(id),
        name: id.to_owned(),
        description: String::new(),
        nodes: vec![
            make_node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(ws_snap.clone()),
                },
            ),
            make_agent_node("worker", Some(task), &[]),
        ],
        edges: vec![make_edge(
            "e1",
            "ws_in",
            ports::INPUT_OUT,
            "worker",
            ports::HARNESS_IN_WORKSPACE,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let slow_flow = one_node_flow("flw_orphan_sleep", "#fake sleep_ms=30000\nsleep");
    let fast_flow = one_node_flow("flw_orphan_fast", "#fake edit=ok.txt content=\"ok\"\nok");

    // Start daemon 1 on an isolated runtime, launch a sleeping run, and stop the runtime abruptly.
    let (data_dir_1, ws_root_1) = (data_dir.clone(), ws_root.clone());
    let (running_orphan_id, queued_orphan_id) =
        std::thread::spawn(move || -> Result<(RunId, RunId), String> {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let ids = rt.block_on(async move {
                let daemon1 = start_test_daemon(&data_dir_1, None)
                    .await
                    .map_err(|e| e.to_string())?;
                for flow in [&slow_flow, &fast_flow] {
                    let (st, _): (StatusCode, FlowGraph) = send_json(
                        &daemon1,
                        Method::PUT,
                        &format!("/api/flows/{}", flow.id),
                        Some(serde_json::to_value(flow).map_err(|e| e.to_string())?),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    if st != StatusCode::OK {
                        return Err(format!("PUT failed: {st}"));
                    }
                }
                let (_, started): (StatusCode, StartRunResponse) = send_json(
                    &daemon1,
                    Method::POST,
                    "/api/flows/flw_orphan_sleep/runs",
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    let (_, details): (_, RunDetailsResponse) = send_json(
                        &daemon1,
                        Method::GET,
                        &format!("/api/runs/{}", started.run_id),
                        None,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    if details.summary.status == RunStatus::Running {
                        break;
                    }
                    if Instant::now() >= deadline {
                        return Err("timed out waiting for Running".to_owned());
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let queued_id = RunId::from("run-orphaned-queued");
                let store = daemon1
                    .state()
                    .workspaces
                    .open(&ws_root_1)
                    .await
                    .map_err(|e| e.to_string())?;
                store
                    .db()
                    .insert_run(&queued_id, &fast_flow, RunStatus::Queued, 1_000)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>((started.run_id, queued_id))
            })?;
            rt.shutdown_timeout(Duration::from_secs(2));
            Ok(ids)
        })
        .join()
        .map_err(|_| "daemon1 thread panicked")??;

    let daemon2 = start_test_daemon(&data_dir, None).await?;
    let ws_paths = WorkspacePaths::of(&ws_root);

    // Startup OrphanReaper already marked crashed runs Interrupted and released the workspace lock;
    // GET never mutates state or acquires the exclusive workspace lock.
    let (get_st, before_write): (_, RunDetailsResponse) = send_json(
        &daemon2,
        Method::GET,
        &format!("/api/runs/{running_orphan_id}"),
        None,
    )
    .await?;
    assert_eq!(
        (get_st, before_write.summary.status),
        (StatusCode::OK, RunStatus::Interrupted)
    );
    assert!(!ws_paths.root.join(LOCK_OWNER_FILE_NAME).exists());

    // Starting another run succeeds and keeps both crashed runs Interrupted with their terminal event.
    let (st2, started2): (_, StartRunResponse) = send_json(
        &daemon2,
        Method::POST,
        "/api/flows/flw_orphan_fast/runs",
        None,
    )
    .await?;
    assert_eq!(st2, StatusCode::ACCEPTED);
    let _ = collect_ws_run_events(
        &daemon2,
        &format!("/api/runs/{}/ws", started2.run_id),
        Duration::from_secs(15),
    )
    .await?;

    let expected = flow_daemon::workspace_stores::ORPHANED_RUN_REASON;
    let store2 = daemon2.state().workspaces.open(&ws_root).await?;
    for orphan_id in [&running_orphan_id, &queued_orphan_id] {
        let (_, details): (_, RunDetailsResponse) = send_json(
            &daemon2,
            Method::GET,
            &format!("/api/runs/{orphan_id}"),
            None,
        )
        .await?;
        assert_eq!(details.summary.status, RunStatus::Interrupted);
        assert!(details.summary.finished_at_ms.is_some());
        let db_error: Option<String> = sqlx::query_scalar("SELECT error FROM runs WHERE id = ?1")
            .bind(orphan_id.as_str())
            .fetch_one(store2.db().pool())
            .await?;
        assert_eq!(db_error.as_deref(), Some(expected));
        let events = collect_ws_run_events(
            &daemon2,
            &format!("/api/runs/{orphan_id}/ws"),
            Duration::from_secs(10),
        )
        .await?;
        assert!(
            matches!(
                events.last(),
                Some(RunEvent::RunStateChanged { status: RunStatus::Interrupted, error: Some(msg), .. }) if msg == expected
            ),
            "missing terminal Interrupted event for {orphan_id}: {events:?}"
        );
    }
    daemon2.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn secrets_and_unsafe_cli_ids_refused_at_every_write_and_load_point() -> TestResult {
    use flow_contracts::{ApiErrorEnvelope, CreateProjectRequest, EffortId, Project};
    use flow_daemon::{
        agent_configs::{
            agent_config_path, agent_profile_from_config_file,
            persist_global_agent_profile_file_first, seed_preconfigured_agents,
        },
        definitions::load_harness_definitions,
        flow_configs::{flow_config_path, persist_flow_file_first},
    };
    use serde_json::json;

    let tmp = TempDir::new()?;
    let (data_dir, ws_dir) = (tmp.path().join("data"), tmp.path().join("ws"));
    tokio::fs::create_dir_all(&ws_dir).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;
    let (_, proj): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(serde_json::to_value(CreateProjectRequest {
            name: "SecProj".to_owned(),
            description: String::new(),
            root_path: ws_dir,
            asset_output_subdir: None,
            init_git: None,
        })?),
    )
    .await?;

    let secret = "sk-ant-api03-neverstorethiskey";
    let agent_req = |project_id: Option<&flow_contracts::ProjectId>,
                     name: &str,
                     model: &str,
                     effort: Option<&str>,
                     sys: &str,
                     main: &str| {
        json!({
            "project_id": project_id, "name": name, "role": "Engineer",
            "runtime": {
                "runtime_kind": "cli_harness", "provider": "Hermes", "model": model, "effort": effort,
                "system_prompt": sys, "main_prompt": main,
                "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 }
        })
    };
    let flow_with_override = |flow_id: &str, ov: AgentOverride| {
        let mut node = make_agent_node("a1", None, &[]);
        if let NodeKind::Agent {
            ref mut overrides, ..
        } = node.kind
        {
            *overrides = Some(ov);
        }
        FlowGraph {
            id: FlowId::from(flow_id),
            name: "F".to_owned(),
            description: String::new(),
            nodes: vec![node],
            edges: Vec::new(),
            ui_meta: None,
        }
    };

    // 1. POST /api/agents (global + project) refuses secrets & unsafe model/effort IDs naming the field.
    for (proj_id, name, model, effort, sys, main, field, code) in [
        (
            None,
            "BadSecGlobal",
            "hermes-default",
            None,
            "",
            &format!("key {secret}")[..],
            "runtime.main_prompt",
            "forbidden_secret",
        ),
        (
            Some(&proj.id),
            "BadSecProj",
            "hermes-default",
            None,
            &format!("key {secret}")[..],
            "ok",
            "runtime.system_prompt",
            "forbidden_secret",
        ),
        (
            None,
            "BadFlagModel",
            "-evil",
            None,
            "",
            "ok",
            "runtime.model",
            "invalid_cli_id",
        ),
        (
            None,
            "BadSpaceModel",
            "bad model",
            None,
            "",
            "ok",
            "runtime.model",
            "invalid_cli_id",
        ),
        (
            None,
            "BadFlagEffort",
            "custom-model",
            Some("-high"),
            "",
            "ok",
            "runtime.effort",
            "invalid_cli_id",
        ),
        (
            None,
            "BadSpaceEffort",
            "custom-model",
            Some("high extra"),
            "",
            "ok",
            "runtime.effort",
            "invalid_cli_id",
        ),
    ] {
        let (st, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            "/api/agents",
            Some(agent_req(proj_id, name, model, effort, sys, main)),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {err:?}");
        assert!(
            err.fields
                .iter()
                .any(|f| f.field == field && f.code == code),
            "{name}: {err:?}"
        );
    }
    let (_, listed): (_, Vec<AgentProfile>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents?project_id={}", proj.id),
        None,
    )
    .await?;
    assert!(!listed.iter().any(|a| a.name.starts_with("Bad")));

    // 2. PUT /api/agents/{id} (global + project) refuses secrets & unsafe CLI IDs without mutating DB/disk.
    let (_, global_ok): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(agent_req(None, "CleanG", "custom-model", None, "ok", "ok")),
    )
    .await?;
    let (_, proj_ok): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(agent_req(
            Some(&proj.id),
            "CleanP",
            "custom-model",
            None,
            "ok",
            "ok",
        )),
    )
    .await?;
    for (agent, body, field, code) in [
        (
            &global_ok,
            agent_req(
                None,
                "CleanG",
                "custom-model",
                None,
                "ok",
                &format!("leak {secret}"),
            ),
            "runtime.main_prompt",
            "forbidden_secret",
        ),
        (
            &proj_ok,
            agent_req(
                Some(&proj.id),
                "CleanP",
                "custom-model",
                None,
                "ok",
                &format!("leak {secret}"),
            ),
            "runtime.main_prompt",
            "forbidden_secret",
        ),
        (
            &global_ok,
            agent_req(None, "CleanG", "custom-model", Some("-bad"), "ok", "ok"),
            "runtime.effort",
            "invalid_cli_id",
        ),
    ] {
        let (st, err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::PUT,
            &format!("/api/agents/{}", agent.id),
            Some(body),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.fields
                .iter()
                .any(|f| f.field == field && f.code == code),
            "{err:?}"
        );
    }
    assert!(
        !tokio::fs::read_to_string(agent_config_path(&data_dir, &global_ok.id))
            .await?
            .contains(secret)
    );

    // 3. PUT /api/flows/{id} allows bare env var names and refuses assigned secrets / unsafe CLI IDs with structured fields.
    let ok_env_flow = flow_with_override(
        "flw_env_name_ok",
        AgentOverride {
            main_prompt: Some("Never print ANTHROPIC_API_KEY".to_owned()),
            env_names: Some(vec!["OPENAI_API_KEY".to_owned()]),
            ..AgentOverride::default()
        },
    );
    let (ok_st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_env_name_ok",
        Some(serde_json::to_value(&ok_env_flow)?),
    )
    .await?;
    assert_eq!(ok_st, StatusCode::OK);

    for (flow_id, ov, expected_field, expected_code) in [
        (
            "flw_sec_p",
            AgentOverride {
                main_prompt: Some(format!("use {secret}")),
                ..AgentOverride::default()
            },
            "nodes[0].kind.Agent.overrides.main_prompt",
            "forbidden_secret",
        ),
        (
            "flw_sec_e",
            AgentOverride {
                env_names: Some(vec!["OPENAI_API_KEY=a1a1a1a1a1a1a1a1".to_owned()]),
                ..AgentOverride::default()
            },
            "nodes[0].kind.Agent.overrides.env_names[0]",
            "forbidden_secret",
        ),
        (
            "flw_bad_m",
            AgentOverride {
                model: Some("-flag".to_owned()),
                ..AgentOverride::default()
            },
            "nodes[0].overrides.model",
            "invalid_cli_id",
        ),
        (
            "flw_bad_e",
            AgentOverride {
                effort: Some(EffortId::new("high extra")),
                ..AgentOverride::default()
            },
            "nodes[0].overrides.effort",
            "invalid_cli_id",
        ),
    ] {
        let flow = flow_with_override(flow_id, ov);
        let (st, err): (_, ApiErrorResponse) = send_json(
            &daemon,
            Method::PUT,
            &format!("/api/flows/{flow_id}"),
            Some(serde_json::to_value(&flow)?),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.fields
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .any(|f| f.field == expected_field && f.code == expected_code),
            "{flow_id}: {err:?}"
        );
        assert!(daemon.state().db.get_flow(&flow.id).await?.is_none());
        assert!(!flow_config_path(&data_dir, &flow.id).exists());
    }

    // 4. Direct disk sync helpers refuse secrets and write no files.
    let mut bad_prof = global_ok;
    bad_prof.id = AgentId::new("agt_direct_secret");
    if let AgentRuntimeConfig::CliHarness {
        ref mut main_prompt,
        ..
    } = bad_prof.runtime
    {
        *main_prompt = format!("direct {secret}");
    }
    assert!(
        persist_global_agent_profile_file_first(
            &daemon.state().db,
            &data_dir,
            &bad_prof,
            daemon.state().harness_registry.as_ref(),
            false,
            None,
        )
        .await
        .is_err()
    );
    assert!(!agent_config_path(&data_dir, &bad_prof.id).exists());
    let mut bad_flow = flow_with_override("flw_direct_sec", AgentOverride::default());
    bad_flow.description = format!("desc {secret}");
    assert!(
        persist_flow_file_first(&daemon.state().db, &data_dir, &bad_flow, None)
            .await
            .is_err()
    );
    assert!(!flow_config_path(&data_dir, &bad_flow.id).exists());

    // 5. Disk agent & harness definition files with unsafe model/effort IDs are skipped on load.
    let bad_agent_json = json!({
        "schema_version": 1, "agent_id": "agt_bad_flag_file", "name": "Bad Flag",
        "role": "Dev", "category": "Dev", "harness_class": "HermesHarness", "provider": "Hermes",
        "model": "--inject", "effort": null, "system_prompt": "", "main_prompt": "ok",
        "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [], "budgets": { "timeout_secs": 30 }
    });
    let cfg_err = agent_profile_from_config_file(
        &serde_json::from_value(bad_agent_json.clone())?,
        daemon.state().harness_registry.as_ref(),
        0,
    )
    .err()
    .ok_or("expected model rejection")?;
    assert!(cfg_err.contains("model"), "{cfg_err}");
    tokio::fs::create_dir_all(data_dir.join("agents")).await?;
    tokio::fs::write(
        data_dir.join("agents/agt_bad_flag_file.json"),
        serde_json::to_string(&bad_agent_json)?,
    )
    .await?;
    seed_preconfigured_agents(
        &daemon.state().db,
        &data_dir,
        daemon.state().harness_registry.as_ref(),
    )
    .await?;
    assert!(
        daemon
            .state()
            .db
            .get_agent(&AgentId::new("agt_bad_flag_file"))
            .await?
            .is_none()
    );

    tokio::fs::create_dir_all(data_dir.join("harnesses")).await?;
    for (fname, id, model_id, effort) in [
        ("BadM.json", "BadM", "-bad-model", "high"),
        ("BadE.json", "BadE", "ok-model", "bad effort"),
    ] {
        tokio::fs::write(
            data_dir.join("harnesses").join(fname),
            serde_json::to_string(&json!({
                "schema_version": 1, "harness_id": id, "harness_class": "HermesHarness",
                "display_name": id, "binary_name": "hermes",
                "models": [{ "id": model_id, "label": "M", "efforts": [effort] }], "commands": []
            }))?,
        )
        .await?;
    }
    let loaded = load_harness_definitions(Some(&data_dir));
    assert!(
        !loaded
            .iter()
            .any(|h| matches!(h.definition.harness_id.as_str(), "BadM" | "BadE"))
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn agent_nodes_run_through_the_invocation_runner_and_their_records_are_readable() -> TestResult
{
    let tmp = TempDir::new()?;
    let (data_dir, ws) = (tmp.path().join("data"), tmp.path().join("ws"));
    tokio::fs::create_dir_all(&ws).await?;
    let daemon = start_test_daemon(&data_dir, None).await?;
    let ws_input = FlowValue::Workspace(GitSnapshot {
        repo_root: ws.clone(),
        commit_sha: String::new(),
        hidden_ref: String::new(),
        diff_asset: None,
        folder_heads: None,
    });
    let task = |file: &str| format!("#fake edit={file} content=done tokens=40 tokens_out=7\ngo");
    let flow = FlowGraph {
        id: FlowId::from("flw_invoke"),
        name: "Invoke".to_owned(),
        description: String::new(),
        nodes: vec![
            make_node("ws_in", NodeKind::Input { value: ws_input }),
            make_agent_node("first", Some(&task("a.txt")), &[]),
            make_agent_node("second", Some(&task("b.txt")), &[]),
        ],
        edges: vec![
            make_edge(
                "e1",
                "ws_in",
                ports::INPUT_OUT,
                "first",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
            make_edge(
                "e2",
                "ws_in",
                ports::INPUT_OUT,
                "second",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    let body = Some(serde_json::to_value(&flow)?);
    let put = send_json::<FlowGraph>(&daemon, Method::PUT, "/api/flows/flw_invoke", body).await?;
    assert_eq!(put.0, StatusCode::OK);
    let (st, started): (StatusCode, StartRunResponse) =
        send_json(&daemon, Method::POST, "/api/flows/flw_invoke/runs", None).await?;
    assert_eq!(st, StatusCode::ACCEPTED);
    let ws_uri = format!("/api/runs/{}/ws", started.run_id);
    let events = collect_ws_run_events(&daemon, &ws_uri, Duration::from_secs(15)).await?;
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunStateChanged {
            status: RunStatus::Succeeded,
            ..
        })
    ));

    // One start, one end and one sealed log per agent node: none published twice.
    for node in ["first", "second"] {
        let count = |want: fn(&RunEvent) -> bool| {
            events
                .iter()
                .filter(|e| want(e))
                .filter(|e| match e {
                    RunEvent::NodeStateChanged { node_id, .. }
                    | RunEvent::NodeLogSealed { node_id, .. } => node_id.as_str() == node,
                    RunEvent::RunStateChanged { .. }
                    | RunEvent::NodeLogChunk { .. }
                    | RunEvent::NodeTelemetry { .. }
                    | RunEvent::NodeOutputProduced { .. }
                    | RunEvent::LoopBreakTriggered { .. }
                    | RunEvent::GuardWarning(_) => false,
                })
                .count()
        };
        let running = count(|e| {
            matches!(
                e,
                RunEvent::NodeStateChanged {
                    status: NodeRunStatus::Running,
                    ..
                }
            )
        });
        let done = count(|e| {
            matches!(
                e,
                RunEvent::NodeStateChanged {
                    status: NodeRunStatus::Succeeded,
                    ..
                }
            )
        });
        let sealed = count(|e| matches!(e, RunEvent::NodeLogSealed { .. }));
        assert_eq!((running, done, sealed), (1, 1, 1), "events of {node}");
        // The node's last log lines are stored before its final state and its sealed log.
        let position = |want: &dyn Fn(&RunEvent) -> bool| events.iter().rposition(want);
        let last_chunk = position(
            &|e| matches!(e, RunEvent::NodeLogChunk { node_id, .. } if node_id.as_str() == node),
        );
        let state = position(&|e| {
            matches!(e, RunEvent::NodeStateChanged { node_id, status: NodeRunStatus::Succeeded, .. }
                if node_id.as_str() == node)
        });
        let seal = position(
            &|e| matches!(e, RunEvent::NodeLogSealed { node_id, .. } if node_id.as_str() == node),
        );
        assert!(last_chunk.is_some(), "{node} streamed its log");
        assert!(last_chunk < state && last_chunk < seal, "order of {node}");
    }

    let uri = format!("/api/runs/{}/invocations", started.run_id);
    let (st, records): (StatusCode, Vec<flow_contracts::InvocationRecord>) =
        send_json(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(st, StatusCode::OK);
    let mut nodes: Vec<&str> = records.iter().map(|r| r.node_id.as_str()).collect();
    nodes.sort_unstable();
    assert_eq!(nodes, ["first", "second"]);
    for record in &records {
        assert!(
            record.succeeded && record.error_class.is_none(),
            "{record:?}"
        );
        assert_eq!((record.input_tokens, record.output_tokens), (40, 7));
        let usage: Vec<(u64, u64)> = record
            .usage
            .iter()
            .map(|u| (u.usage.input_tokens, u.usage.output_tokens))
            .collect();
        assert_eq!(usage, [(40, 7)]);
        let prompt = record.prompt.as_ref().ok_or("prompt parts missing")?;
        assert!(
            prompt
                .main_parts
                .iter()
                .any(|p| p.content.contains("#fake edit="))
        );
        assert!(
            record.output_validation.is_empty(),
            "flow nodes ask for no output yet"
        );
    }
    let first = records.first().ok_or("no record")?;
    let (st, one): (StatusCode, flow_contracts::InvocationRecord) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/invocations/{}", first.id),
        None,
    )
    .await?;
    assert_eq!((st, &one), (StatusCode::OK, first));
    let missing: (StatusCode, serde_json::Value) =
        send_json(&daemon, Method::GET, "/api/invocations/inv_nope", None).await?;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    let unknown_run: (StatusCode, serde_json::Value) =
        send_json(&daemon, Method::GET, "/api/runs/run_nope/invocations", None).await?;
    assert_eq!(unknown_run.0, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

fn parse_csp_directives(policy: &str) -> std::collections::BTreeMap<&str, Vec<&str>> {
    policy
        .split(';')
        .filter_map(|part| {
            let mut tokens = part.split_whitespace();
            let name = tokens.next()?;
            Some((name, tokens.collect()))
        })
        .collect()
}

#[tokio::test]
async fn app_page_and_tauri_fallback_enforce_content_security_policy() -> TestResult {
    let tmp = TempDir::new()?;
    let static_dir = tmp.path().join("static-dist");
    let assets_dir = static_dir.join("assets");
    tokio::fs::create_dir_all(&assets_dir).await?;
    tokio::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><body>Prometheon SPA</body></html>",
    )
    .await?;
    tokio::fs::write(assets_dir.join("app.css"), "body { margin: 0; }").await?;

    let workspace_dir = tmp.path().join("workspace");
    tokio::fs::create_dir_all(&workspace_dir).await?;

    let daemon = start_test_daemon(&tmp.path().join("data"), Some(static_dir)).await?;
    let host = daemon.addr().to_string();

    // Index, SPA fallback, and static assets all carry the strict same-origin policy.
    for path in ["/", "/flows/flow-alpha/runs", "/assets/app.css"] {
        let (status, headers, _) = send_request(
            &daemon,
            Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(header::HOST, &host)
                .body(Body::empty())?,
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "path {path}");
        let csp = headers
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| format!("missing Content-Security-Policy on {path}"))?;
        assert_eq!(
            csp,
            flow_daemon::routes::APP_CONTENT_SECURITY_POLICY,
            "path {path}"
        );
    }

    let app_csp = parse_csp_directives(flow_daemon::routes::APP_CONTENT_SECURITY_POLICY);
    assert_eq!(app_csp.get("default-src"), Some(&vec!["'self'"]));
    assert_eq!(
        app_csp.get("style-src"),
        Some(&vec!["'self'", "'unsafe-inline'"])
    );
    assert_eq!(
        app_csp.get("img-src"),
        Some(&vec!["'self'", "data:", "blob:"])
    );
    assert_eq!(app_csp.get("font-src"), Some(&vec!["'self'", "data:"]));
    assert_eq!(app_csp.get("media-src"), Some(&vec!["'self'", "blob:"]));
    assert_eq!(app_csp.get("connect-src"), Some(&vec!["'self'"]));
    assert_eq!(app_csp.get("object-src"), Some(&vec!["'none'"]));
    assert_eq!(app_csp.get("base-uri"), Some(&vec!["'self'"]));
    assert_eq!(app_csp.get("form-action"), Some(&vec!["'self'"]));
    assert_eq!(app_csp.get("frame-src"), Some(&vec!["'none'"]));
    assert_eq!(app_csp.get("frame-ancestors"), Some(&vec!["'none'"]));
    for (name, values) in &app_csp {
        for value in values {
            assert!(
                !value.contains('*')
                    && !value.starts_with("http:")
                    && !value.starts_with("https:")
                    && !value.starts_with("ws:")
                    && !value.starts_with("wss:")
                    && *value != "'unsafe-eval'",
                "daemon CSP directive {name} must stay same-origin only, found {value}"
            );
        }
    }

    // Stored assets keep their stricter sandbox policy (not overwritten by the SPA policy).
    let asset = daemon
        .state()
        .workspaces
        .open(&workspace_dir)
        .await?
        .asset_store()
        .put_bytes(
            b"hello",
            "hello.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("producer_node"),
        )
        .await?;
    let (asset_status, asset_headers, _) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/assets/{}", asset.hash))
            .header(header::HOST, &host)
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(asset_status, StatusCode::OK);
    assert_eq!(
        asset_headers
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("sandbox")
    );

    // /api/* 404 stays an API response without the SPA policy.
    let (api_status, api_headers, _) = send_request(
        &daemon,
        Request::builder()
            .method(Method::GET)
            .uri("/api/unknown-route")
            .header(header::HOST, &host)
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(api_status, StatusCode::NOT_FOUND);
    assert!(api_headers.get(header::CONTENT_SECURITY_POLICY).is_none());

    // Tauri fallback CSP is non-null, carries the same directives, and allows loopback only.
    let tauri_conf: serde_json::Value =
        serde_json::from_str(include_str!("../../flow-tauri/tauri.conf.json"))?;
    let tauri_csp_str = tauri_conf["app"]["security"]["csp"]
        .as_str()
        .ok_or("crates/flow-tauri/tauri.conf.json app.security.csp must be a string")?;
    let tauri_csp = parse_csp_directives(tauri_csp_str);
    for (dir, required) in [
        ("default-src", &["'self'"][..]),
        ("style-src", &["'self'", "'unsafe-inline'"][..]),
        ("img-src", &["'self'", "data:", "blob:"][..]),
        ("font-src", &["'self'", "data:"][..]),
        ("media-src", &["'self'", "blob:"][..]),
        ("connect-src", &["'self'"][..]),
        ("object-src", &["'none'"][..]),
        ("base-uri", &["'self'"][..]),
        ("form-action", &["'self'"][..]),
        ("frame-src", &["'none'"][..]),
    ] {
        let actual = tauri_csp
            .get(dir)
            .ok_or_else(|| format!("tauri.conf.json CSP missing {dir}"))?;
        for token in required {
            assert!(
                actual.contains(token),
                "tauri.conf.json CSP {dir} missing {token}: {actual:?}"
            );
        }
    }
    for (name, values) in &tauri_csp {
        for value in values {
            assert_ne!(*value, "'unsafe-eval'", "tauri CSP {name}");
            assert!(!value.starts_with("https:"), "tauri CSP {name}: {value}");
            assert!(!value.starts_with("wss:"), "tauri CSP {name}: {value}");
            if let Some(rest) = value
                .strip_prefix("http://")
                .or_else(|| value.strip_prefix("ws://"))
            {
                assert!(
                    rest == "127.0.0.1:*" || rest == "localhost:*",
                    "tauri CSP {name} allows non-loopback source {value}"
                );
            } else {
                assert!(
                    !value.contains('*'),
                    "tauri CSP {name} contains wildcard {value}"
                );
            }
        }
    }

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn static_dir_serves_favicon_and_apple_touch_icons_as_images() -> TestResult {
    let tmp = TempDir::new()?;
    let static_dir = tmp.path().join("static-dist");
    tokio::fs::create_dir_all(&static_dir).await?;
    tokio::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><body>Prometheon SPA</body></html>",
    )
    .await?;

    let public_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/canvas/public");
    let expected_icons = [
        ("favicon.svg", "image/svg+xml"),
        ("favicon.ico", "image/"),
        ("favicon-16x16.png", "image/png"),
        ("favicon-32x32.png", "image/png"),
        ("apple-touch-icon.png", "image/png"),
    ];
    for (filename, _) in expected_icons {
        let bytes = tokio::fs::read(public_dir.join(filename)).await?;
        tokio::fs::write(static_dir.join(filename), bytes).await?;
    }

    let daemon = start_test_daemon(&tmp.path().join("data"), Some(static_dir)).await?;
    let host = daemon.addr().to_string();

    for (filename, expected_mime_prefix) in expected_icons {
        let expected_bytes = tokio::fs::read(public_dir.join(filename)).await?;
        let (status, headers, body) = send_request(
            &daemon,
            Request::builder()
                .method(Method::GET)
                .uri(format!("/{filename}"))
                .header(header::HOST, &host)
                .body(Body::empty())?,
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "icon {filename}");
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            content_type.starts_with(expected_mime_prefix),
            "expected {filename} Content-Type starting with {expected_mime_prefix}, got {content_type:?}"
        );
        assert_eq!(
            body.as_slice(),
            expected_bytes.as_slice(),
            "icon {filename} bytes"
        );
    }

    daemon.shutdown().await;
    Ok(())
}
