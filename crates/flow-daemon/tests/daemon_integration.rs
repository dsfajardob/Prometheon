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
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ApiErrorResponse, AssetHandle, AssetKind, AssetStore, Blake3Hash, BreakReason,
    CancelRunResponse, DataPredicate, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, FlowSummary,
    FlowValue, GitSnapshot, LogStream, LoopPolicy, NodeId, NodeKind, NodePosition, NodeRunStatus,
    PortDataType, PortId, QuotaStatus, RunDetailsResponse, RunEvent, RunId, RunStatus,
    StartRunResponse, TokenUsage, ValidationError, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, DaemonError, DirLockError, LOCK_FILE_NAME, LOCK_OWNER_FILE_NAME,
    LockOwner, RunningDaemon, acquire_dir_lock, start_daemon,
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
    })
}

async fn start_test_daemon(
    data_dir: &Path,
    static_dir: Option<PathBuf>,
) -> TestResult<RunningDaemon> {
    let daemon = start_daemon(DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 4,
        static_dir,
        allowed_origins: Vec::new(),
    })
    .await?;
    Ok(daemon)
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
/// WebSocket upgrade handshakes and framed `RunEvent` streaming without extra dependencies.
async fn collect_ws_run_events_stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    host: &str,
    path: &str,
) -> TestResult<Vec<RunEvent>> {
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
                    let event: RunEvent = serde_json::from_slice(&payload)?;
                    events.push(event);
                } else {
                    fragmented_text.clear();
                    fragmented_text.extend_from_slice(&payload);
                }
            }
            0x0 => {
                fragmented_text.extend_from_slice(&payload);
                if fin {
                    let event: RunEvent = serde_json::from_slice(&fragmented_text)?;
                    fragmented_text.clear();
                    events.push(event);
                }
            }
            0x8 => break,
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

async fn collect_ws_run_events(
    daemon: &RunningDaemon,
    path: &str,
    timeout: Duration,
) -> TestResult<Vec<RunEvent>> {
    let addr = daemon.addr();
    let host = addr.to_string();
    tokio::time::timeout(timeout, async move {
        match TcpStream::connect(addr).await {
            Ok(stream) => collect_ws_run_events_stream(stream, &host, path).await,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                let (stream, server) = connect_duplex_server(daemon.router()).await?;
                let result = collect_ws_run_events_stream(stream, &host, path).await;
                server.abort();
                let _ = server.await;
                result
            }
            Err(err) => Err(err.into()),
        }
    })
    .await?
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
    }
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
            make_node(
                "worker",
                NodeKind::Harness {
                    cli_bin: "fake-harness".to_owned(),
                    args_template: Vec::new(),
                    prompt_template: String::new(),
                    output_globs: Vec::new(),
                },
            ),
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
            make_node(
                "node_a",
                NodeKind::Harness {
                    cli_bin: "fake-harness".to_owned(),
                    args_template: Vec::new(),
                    prompt_template: String::new(),
                    output_globs: Vec::new(),
                },
            ),
            make_node(
                "node_b",
                NodeKind::Harness {
                    cli_bin: "fake-harness".to_owned(),
                    args_template: Vec::new(),
                    prompt_template: String::new(),
                    output_globs: Vec::new(),
                },
            ),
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
    assert_eq!(health_json, serde_json::json!({"status": "ok"}));

    // Verify SQLite WAL mode and all 5 SPEC-001 tables
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(daemon.state().db.pool())
        .await?;
    assert_eq!(journal_mode.to_lowercase(), "wal");

    let table_names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name ASC")
            .fetch_all(daemon.state().db.pool())
            .await?;
    for expected in ["assets", "flows", "node_runs", "runs", "worktree_leases"] {
        assert!(
            table_names.iter().any(|t| t == expected),
            "expected SQLite table '{expected}' in {table_names:?}"
        );
    }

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
            make_node(
                "agent_1",
                NodeKind::Harness {
                    cli_bin: "fake-harness".to_owned(),
                    args_template: vec!["--prompt".to_owned(), "{{prompt}}".to_owned()],
                    prompt_template: "{{prompt}}".to_owned(),
                    output_globs: Vec::new(),
                },
            ),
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
        .run_manager
        .asset_store_for_workspace(&workspace_dir)
        .await?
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
    let fake_bin = fake_harness_bin()?;

    let daemon = start_test_daemon(&data_dir, None).await?;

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
            make_node(
                "branch_a",
                NodeKind::Harness {
                    cli_bin: fake_bin.clone(),
                    args_template: vec![
                        "--edit".to_owned(),
                        "branch_a.txt".to_owned(),
                        "--content".to_owned(),
                        "hello from branch A\n".to_owned(),
                        "--write-artifact".to_owned(),
                        "report_a.txt".to_owned(),
                        "--artifact-content".to_owned(),
                        "artifact payload A".to_owned(),
                        "--tokens-in".to_owned(),
                        "120".to_owned(),
                        "--tokens-out".to_owned(),
                        "30".to_owned(),
                        "--log-burst".to_owned(),
                        "40".to_owned(),
                    ],
                    prompt_template: "Branch A".to_owned(),
                    output_globs: vec!["report_a.txt".to_owned()],
                },
            ),
            make_node(
                "branch_b",
                NodeKind::Harness {
                    cli_bin: fake_bin,
                    args_template: vec![
                        "--edit".to_owned(),
                        "branch_b.txt".to_owned(),
                        "--content".to_owned(),
                        "hello from branch B\n".to_owned(),
                        "--tokens-in".to_owned(),
                        "80".to_owned(),
                        "--tokens-out".to_owned(),
                        "20".to_owned(),
                    ],
                    prompt_template: "Branch B".to_owned(),
                    output_globs: Vec::new(),
                },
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

    let branches = run_git(&repo_dir, &["branch", "--format=%(refname:short)"]).await?;
    assert_eq!(branches.trim(), "main");
    assert!(!repo_dir.join("branch_a.txt").exists());
    assert!(!repo_dir.join("branch_b.txt").exists());

    // Verify zero lingering worktree leases and no run/worktree/cas folders under data_dir
    assert!(
        list_leases_for_run(daemon.state().db.pool(), &run_id)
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

    assert!(
        daemon
            .state()
            .db
            .get_asset_metadata(&diff_asset.hash)
            .await?
            .is_some()
    );
    assert!(
        daemon
            .state()
            .db
            .get_asset_metadata(&log_asset_a.hash)
            .await?
            .is_some()
    );
    assert!(
        daemon
            .state()
            .db
            .get_asset_metadata(&captured_asset_a.hash)
            .await?
            .is_some()
    );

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
    let fake_bin = fake_harness_bin()?;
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
                    },
                },
            ),
            make_node(
                "worker",
                NodeKind::Harness {
                    cli_bin: fake_bin.clone(),
                    args_template: vec![
                        "--edit".to_owned(),
                        "iter.txt".to_owned(),
                        "--content".to_owned(),
                        "pass-iter={{iteration}}\n".to_owned(),
                        "--pass-on-iteration".to_owned(),
                        "2".to_owned(),
                        "--tokens-in".to_owned(),
                        "40".to_owned(),
                        "--tokens-out".to_owned(),
                        "10".to_owned(),
                    ],
                    prompt_template: "Refine".to_owned(),
                    output_globs: Vec::new(),
                },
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
                    },
                },
            ),
            make_node(
                "worker",
                NodeKind::Harness {
                    cli_bin: fake_bin,
                    args_template: vec![
                        "--edit".to_owned(),
                        "iter.txt".to_owned(),
                        "--content".to_owned(),
                        "quota-iter={{iteration}}\n".to_owned(),
                        "--quota-exhausted-on-iteration".to_owned(),
                        "3".to_owned(),
                        "--tokens-in".to_owned(),
                        "30".to_owned(),
                        "--tokens-out".to_owned(),
                        "5".to_owned(),
                    ],
                    prompt_template: "Keep iterating".to_owned(),
                    output_globs: Vec::new(),
                },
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

    assert!(
        list_leases_for_run(daemon.state().db.pool(), &run_b.run_id)
            .await?
            .is_empty()
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cancel_active_run_kills_grandchild_within_2s_and_clears_leases() -> TestResult {
    let tmp = TempDir::new()?;
    let repo_dir = tmp.path().join("repo-cancel");
    let data_dir = tmp.path().join("data");
    let pid_file = tmp.path().join("grandchild.pid");
    let initial_snap = init_temp_git_repo(&repo_dir).await?;
    let fake_bin = fake_harness_bin()?;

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
            make_node(
                "sleeper",
                NodeKind::Harness {
                    cli_bin: fake_bin,
                    args_template: vec![
                        "--spawn-grandchild-sleep".to_owned(),
                        "30000".to_owned(),
                        "--pid-file".to_owned(),
                        pid_file.to_string_lossy().into_owned(),
                    ],
                    prompt_template: "Sleep until cancelled".to_owned(),
                    output_globs: Vec::new(),
                },
            ),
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
    let wait_deadline = Instant::now() + Duration::from_secs(10);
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
    assert!(
        !list_leases_for_run(daemon.state().db.pool(), &run_id)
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

    // Wait briefly if OS is still reaping the grandchild, enforcing strict < 2000 ms budget
    while is_process_alive(grandchild_pid)
        && cancel_started.elapsed() < Duration::from_millis(2_000)
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let elapsed_ms = cancel_started.elapsed().as_millis();
    assert!(
        !is_process_alive(grandchild_pid),
        "grandchild pid {grandchild_pid} still alive after {elapsed_ms} ms"
    );
    assert!(
        elapsed_ms < 2_000,
        "expected process tree termination within 2000 ms, took {elapsed_ms} ms"
    );

    let remaining_leases = list_leases_for_run(daemon.state().db.pool(), &run_id).await?;
    assert!(
        remaining_leases.is_empty(),
        "expected worktree_leases cleared after cancel, found: {remaining_leases:?}"
    );

    let (details_status, details): (StatusCode, RunDetailsResponse) =
        send_json(&daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
    assert_eq!(details_status, StatusCode::OK);
    assert_eq!(details.summary.status, RunStatus::Cancelled);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn start_daemon_prunes_expired_worktree_leases_on_boot() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo");
    let snap = init_temp_git_repo(&repo_dir).await?;

    let stale_wt_dir = flow_contracts::WorkspacePaths::of(&repo_dir)
        .run_worktree(&RunId::from("stale-run"), &NodeId::from("stale-node"))
        .ok_or("invalid stale worktree path")?;
    tokio::fs::create_dir_all(&stale_wt_dir).await?;
    tokio::fs::write(stale_wt_dir.join("leftover.txt"), "stale").await?;

    {
        let db = DaemonDb::connect(&data_dir).await?;
        let stale_lease = WorktreeLease {
            id: "stale-run:stale-node".to_owned(),
            run_id: RunId::from("stale-run"),
            node_id: NodeId::from("stale-node"),
            repo_root: snap.repo_root,
            worktree_path: stale_wt_dir.clone(),
            pid: 999_999,
            created_at_ms: 1,
            expires_at_ms: 2,
        };
        upsert_lease(db.pool(), &stale_lease).await?;
        assert_eq!(list_all_leases(db.pool()).await?.len(), 1);
        db.pool().close().await;
    }

    let daemon = start_test_daemon(&data_dir, None).await?;
    assert!(
        list_all_leases(daemon.state().db.pool()).await?.is_empty(),
        "expired worktree lease should be pruned during daemon boot"
    );
    assert!(
        !stale_wt_dir.exists(),
        "stale worktree directory should be removed during daemon boot"
    );

    // Also verify invalid Blake3Hash returns 400 and unused import check stays clean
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

    let args = [
        "--prompt",
        "check-ws",
        "--edit",
        "touched.txt",
        "--content",
        "workspace-ok\n",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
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
            make_node(
                "worker",
                NodeKind::Harness {
                    cli_bin: fake_harness_bin()?,
                    args_template: args,
                    prompt_template: "check-ws".to_owned(),
                    output_globs: Vec::new(),
                },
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

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(*byte));
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[tokio::test]
async fn asset_routes_resolve_blobs_by_workspace_and_hash() -> TestResult {
    use flow_contracts::WorkspacePaths;

    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_a = tmp.path().join("ws-a");
    let ws_b = tmp.path().join("ws-b");
    let unknown_ws = tmp.path().join("unknown-ws");
    for dir in [&ws_a, &ws_b, &unknown_ws] {
        tokio::fs::create_dir_all(dir).await?;
    }

    let daemon = start_test_daemon(&data_dir, None).await?;
    let blob_a = daemon
        .state()
        .run_manager
        .asset_store_for_workspace(&ws_a)
        .await?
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
        .run_manager
        .asset_store_for_workspace(&ws_b)
        .await?
        .put_bytes(
            b"blob-from-b",
            "b.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("n_b"),
        )
        .await?;

    for (ws, hash) in [(&ws_a, &blob_a.hash), (&ws_b, &blob_b.hash)] {
        let h = hash.as_str();
        assert!(
            WorkspacePaths::of(ws)
                .assets
                .join("blobs")
                .join(&h[0..2])
                .join(&h[2..4])
                .join(h)
                .is_file()
        );
    }
    assert!(!data_dir.join("cas").exists());

    let qa = encode_query_component(&ws_a.to_string_lossy());
    let qb = encode_query_component(&ws_b.to_string_lossy());
    let qu = encode_query_component(&unknown_ws.to_string_lossy());

    let cases: [(&str, String, StatusCode, Option<&[u8]>); 8] = [
        (
            "hash_a default",
            format!("/api/assets/{}", blob_a.hash),
            StatusCode::OK,
            Some(b"blob-from-a"),
        ),
        (
            "hash_b default",
            format!("/api/assets/{}", blob_b.hash),
            StatusCode::OK,
            Some(b"blob-from-b"),
        ),
        (
            "hash_a in ws_a",
            format!("/api/assets/{}?workspace={qa}", blob_a.hash),
            StatusCode::OK,
            Some(b"blob-from-a"),
        ),
        (
            "hash_a in ws_b",
            format!("/api/assets/{}?workspace={qb}", blob_a.hash),
            StatusCode::NOT_FOUND,
            None,
        ),
        (
            "hash_b in ws_b",
            format!("/api/assets/{}?workspace={qb}", blob_b.hash),
            StatusCode::OK,
            Some(b"blob-from-b"),
        ),
        (
            "hash_b in ws_a",
            format!("/api/assets/{}?workspace={qa}", blob_b.hash),
            StatusCode::NOT_FOUND,
            None,
        ),
        (
            "unknown workspace",
            format!("/api/assets/{}?workspace={qu}", blob_a.hash),
            StatusCode::NOT_FOUND,
            None,
        ),
        (
            "relative workspace",
            format!("/api/assets/{}?workspace=relative%2Fdir", blob_a.hash),
            StatusCode::BAD_REQUEST,
            None,
        ),
    ];

    for (label, uri, expected_status, expected_body) in cases {
        let (status, _, body) = send_request(
            &daemon,
            Request::builder()
                .method(Method::GET)
                .uri(&uri)
                .header(header::HOST, daemon.addr().to_string())
                .body(Body::empty())?,
        )
        .await?;
        assert_eq!(status, expected_status, "case '{label}' ({uri})");
        if let Some(expected) = expected_body {
            assert_eq!(body.as_slice(), expected, "case '{label}' body");
        }
    }

    assert!(!data_dir.join("cas").exists());
    daemon.shutdown().await;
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
            make_node(
                "worker",
                NodeKind::Harness {
                    cli_bin: fake_harness_bin()?,
                    args_template: Vec::new(),
                    prompt_template: "noop".to_owned(),
                    output_globs: Vec::new(),
                },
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
    let fake_bin = fake_harness_bin()?;

    for (slug, maybe_root) in [
        ("no-workspace", None),
        ("relative-dot", Some(PathBuf::from("."))),
        ("empty-root", Some(PathBuf::new())),
    ] {
        let mut nodes = vec![
            make_node("start", NodeKind::Start {}),
            make_node(
                "worker",
                NodeKind::Harness {
                    cli_bin: fake_bin.clone(),
                    args_template: Vec::new(),
                    prompt_template: "noop".to_owned(),
                    output_globs: Vec::new(),
                },
            ),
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
    let daemon = start_daemon(DaemonConfig {
        data_dir: tmp.path().join("data"),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 2,
        static_dir: None,
        allowed_origins: vec![dev_origin.to_owned()],
    })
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
    let lingering = std::sync::Arc::clone(&first.state().dir_lock);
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
