#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::PathBuf;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    ApiErrorResponse, FlowGraph, FlowId, FlowNode, FlowValue, NodeId, NodeKind, NodePosition,
    StartRunResponse, default_ports_for_kind,
};
use flow_daemon::{DaemonConfig, RunningDaemon, TAURI_APP_ORIGINS, start_daemon};
use tempfile::TempDir;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 4 * 1024 * 1024;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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

async fn send_raw_wire_stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    method: &str,
    path: &str,
    host: &str,
    extra_headers: &[(&str, &str)],
) -> TestResult<(u16, String, Vec<u8>)> {
    let has_connection = extra_headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("connection"));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    if !has_connection {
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

    if status_code == 101 || status_code == 204 {
        return Ok((status_code, head, Vec::new()));
    }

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

async fn send_wire_request(
    daemon: &RunningDaemon,
    method: &str,
    path: &str,
    host_override: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> TestResult<(u16, String, Vec<u8>)> {
    let addr = daemon.addr();
    let default_host = addr.to_string();
    let host = host_override.unwrap_or(&default_host);

    match TcpStream::connect(addr).await {
        Ok(stream) => send_raw_wire_stream(stream, method, path, host, extra_headers).await,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            let (stream, server) = connect_duplex_server(daemon.router()).await?;
            let result = send_raw_wire_stream(stream, method, path, host, extra_headers).await;
            server.abort();
            result
        }
        Err(err) => Err(err.into()),
    }
}

async fn send_router_request(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    host: Option<&str>,
    origin: Option<&str>,
    json_body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(h) = host {
        builder = builder.header(header::HOST, h);
    }
    if let Some(o) = origin {
        builder = builder.header(header::ORIGIN, o);
    }
    let request = match json_body {
        Some(payload) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&payload)?))?,
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    Ok((status, headers, bytes.to_vec()))
}

fn minimal_flow(flow_id: &str) -> FlowGraph {
    let kind = NodeKind::Input {
        value: FlowValue::Text("hello".to_owned()),
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowGraph {
        id: FlowId::from(flow_id),
        name: format!("Flow {flow_id}"),
        description: "Origin boundary test flow".to_owned(),
        nodes: vec![FlowNode {
            id: NodeId::from("input_1"),
            label: "Input".to_owned(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }],
        edges: Vec::new(),
        ui_meta: None,
    }
}

async fn seed_flow_and_run(daemon: &RunningDaemon, flow_id: &str) -> TestResult<String> {
    let host = daemon.addr().to_string();
    let origin = daemon.origin();
    let flow = minimal_flow(flow_id);

    let (put_status, _, _) = send_router_request(
        daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        Some(&host),
        Some(&origin),
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    let (run_status, _, run_body) = send_router_request(
        daemon,
        Method::POST,
        &format!("/api/flows/{flow_id}/runs"),
        Some(&host),
        Some(&origin),
        None,
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);
    let started: StartRunResponse = serde_json::from_slice(&run_body)?;
    Ok(started.run_id.to_string())
}

fn assert_no_acao_and_forbidden(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> TestResult {
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
        "forbidden response must never emit Access-Control-Allow-Origin: {headers:?}"
    );
    let err: ApiErrorResponse = serde_json::from_slice(body)?;
    assert_eq!(err.code, "ORIGIN_FORBIDDEN");
    Ok(())
}

#[tokio::test]
async fn allowed_origins_succeed_for_http_preflight_state_change_and_websocket() -> TestResult {
    let tmp = TempDir::new()?;
    let configured_dev_origin = "http://127.0.0.1:5173";
    let mut allowed_origins: Vec<String> = TAURI_APP_ORIGINS
        .iter()
        .map(|origin| (*origin).to_owned())
        .collect();
    allowed_origins.push(configured_dev_origin.to_owned());

    let daemon = start_daemon(DaemonConfig {
        data_dir: tmp.path().join("data"),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 2,
        static_dir: None,
        allowed_origins,
    })
    .await?;

    let host = daemon.addr().to_string();
    let daemon_origin = daemon.origin();
    let localhost_host = format!("localhost:{}", daemon.addr().port());
    let localhost_origin = format!("http://{localhost_host}");

    let run_id = seed_flow_and_run(&daemon, "origin-allowed").await?;
    let ws_path = format!("/api/runs/{run_id}/ws");

    // 1. Bound address origin (`127.0.0.1:<port>`) and matching `localhost:<port>` succeed on HTTP
    for (req_host, req_origin) in [
        (host.as_str(), daemon_origin.as_str()),
        (localhost_host.as_str(), localhost_origin.as_str()),
    ] {
        let (status, headers, _) = send_router_request(
            &daemon,
            Method::GET,
            "/api/health",
            Some(req_host),
            Some(req_origin),
            None,
        )
        .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(req_origin)
        );
        assert!(
            headers
                .get(header::VARY)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.to_ascii_lowercase().contains("origin"))
        );
    }

    // 2. Same-origin, Tauri app origins, and configured dev server succeed for HTTP, preflight,
    //    state-changing PUT, and WebSocket upgrade
    let expected_allowed = [
        daemon_origin.as_str(),
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
        configured_dev_origin,
    ];

    for origin in expected_allowed {
        let (preflight_status, preflight_headers, _) = send_router_request(
            &daemon,
            Method::OPTIONS,
            "/api/flows/origin-allowed",
            Some(&host),
            Some(origin),
            None,
        )
        .await?;
        assert_eq!(
            preflight_status,
            StatusCode::NO_CONTENT,
            "preflight should succeed for {origin}"
        );
        assert_eq!(
            preflight_headers
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );

        let flow_payload = serde_json::to_value(minimal_flow("origin-allowed"))?;
        let (put_status, put_headers, _) = send_router_request(
            &daemon,
            Method::PUT,
            "/api/flows/origin-allowed",
            Some(&host),
            Some(origin),
            Some(flow_payload),
        )
        .await?;
        assert_eq!(put_status, StatusCode::OK, "PUT should succeed for {origin}");
        assert_eq!(
            put_headers
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );

        let (ws_code, ws_head, _) = send_wire_request(
            &daemon,
            "GET",
            &ws_path,
            None,
            &[
                ("Origin", origin),
                ("Upgrade", "websocket"),
                ("Connection", "Upgrade"),
                ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("Sec-WebSocket-Version", "13"),
            ],
        )
        .await?;
        assert_eq!(
            ws_code, 101,
            "WebSocket upgrade should succeed for {origin}; response head:\n{ws_head}"
        );
    }

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn foreign_local_port_and_hostile_origins_are_refused_on_http_and_websocket() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_daemon(DaemonConfig {
        data_dir: tmp.path().join("data"),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 2,
        static_dir: None,
        allowed_origins: Vec::new(),
    })
    .await?;

    let host = daemon.addr().to_string();
    let daemon_port = daemon.addr().port();
    let foreign_port = if daemon_port == 9999 { 9998 } else { 9999 };
    let foreign_local_origin = format!("http://127.0.0.1:{foreign_port}");
    let localhost_same_port = format!("http://localhost:{daemon_port}");
    let dns_rebind_host = format!("evil.example:{daemon_port}");
    let dns_rebind_origin = format!("http://{dns_rebind_host}");

    let run_id = seed_flow_and_run(&daemon, "seed-foreign").await?;
    let ws_path = format!("/api/runs/{run_id}/ws");

    // 1. Foreign local port (e.g., an agent preview server) refused across GET, PUT, POST, OPTIONS
    let (get_status, get_headers, get_body) = send_router_request(
        &daemon,
        Method::GET,
        "/api/health",
        Some(&host),
        Some(&foreign_local_origin),
        None,
    )
    .await?;
    assert_no_acao_and_forbidden(get_status, &get_headers, &get_body)?;

    let (put_status, put_headers, put_body) = send_router_request(
        &daemon,
        Method::PUT,
        "/api/flows/blocked-foreign",
        Some(&host),
        Some(&foreign_local_origin),
        Some(serde_json::to_value(minimal_flow("blocked-foreign"))?),
    )
    .await?;
    assert_no_acao_and_forbidden(put_status, &put_headers, &put_body)?;
    assert!(
        daemon
            .state()
            .db
            .get_flow(&FlowId::from("blocked-foreign"))
            .await?
            .is_none(),
        "refused PUT must not mutate database state"
    );

    let (post_status, post_headers, post_body) = send_router_request(
        &daemon,
        Method::POST,
        "/api/flows/seed-foreign/runs",
        Some(&host),
        Some(&foreign_local_origin),
        None,
    )
    .await?;
    assert_no_acao_and_forbidden(post_status, &post_headers, &post_body)?;

    let (opt_status, opt_headers, opt_body) = send_router_request(
        &daemon,
        Method::OPTIONS,
        "/api/flows/seed-foreign",
        Some(&host),
        Some(&foreign_local_origin),
        None,
    )
    .await?;
    assert_no_acao_and_forbidden(opt_status, &opt_headers, &opt_body)?;

    // 2. Foreign local port refused on WebSocket upgrade before 101 Switching Protocols
    let (ws_code, ws_head, ws_body) = send_wire_request(
        &daemon,
        "GET",
        &ws_path,
        None,
        &[
            ("Origin", foreign_local_origin.as_str()),
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("Sec-WebSocket-Version", "13"),
        ],
    )
    .await?;
    assert_eq!(ws_code, 403, "expected 403 on foreign WS origin:\n{ws_head}");
    assert!(
        !ws_head
            .to_ascii_lowercase()
            .contains("access-control-allow-origin"),
        "refused WS must not emit Access-Control-Allow-Origin:\n{ws_head}"
    );
    let ws_err: ApiErrorResponse = serde_json::from_slice(&ws_body)?;
    assert_eq!(ws_err.code, "ORIGIN_FORBIDDEN");

    // 3. Unconfigured dev server, external origin, opaque `null`, wildcard `*`, host mismatch,
    //    and DNS rebinding are all refused
    let hostile_cases = [
        (host.as_str(), "http://127.0.0.1:5173"),
        (host.as_str(), "https://evil.example"),
        (host.as_str(), "null"),
        (host.as_str(), "*"),
        (host.as_str(), localhost_same_port.as_str()),
        (dns_rebind_host.as_str(), dns_rebind_origin.as_str()),
    ];
    for (req_host, req_origin) in hostile_cases {
        let (status, headers, body) = send_router_request(
            &daemon,
            Method::GET,
            "/api/flows",
            Some(req_host),
            Some(req_origin),
            None,
        )
        .await?;
        assert_no_acao_and_forbidden(status, &headers, &body)?;
    }

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn missing_origin_is_refused_on_state_changing_routes_and_websocket_but_allowed_on_safe_get()
-> TestResult {
    let tmp = TempDir::new()?;
    let static_dir: PathBuf = tmp.path().join("static-dist");
    tokio::fs::create_dir_all(&static_dir).await?;
    tokio::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><body>Prometheon</body></html>",
    )
    .await?;

    let daemon = start_daemon(DaemonConfig {
        data_dir: tmp.path().join("data"),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 2,
        static_dir: Some(static_dir),
        allowed_origins: Vec::new(),
    })
    .await?;

    let host = daemon.addr().to_string();
    let run_id = seed_flow_and_run(&daemon, "seed-missing").await?;

    // 1. Safe GET routes (SPA document + health) succeed without Origin and emit no wildcard CORS
    for path in ["/", "/api/health"] {
        let (status, headers, _) =
            send_router_request(&daemon, Method::GET, path, Some(&host), None, None).await?;
        assert_eq!(status, StatusCode::OK, "safe GET {path} must succeed");
        assert!(
            headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
            "missing-Origin GET must not emit Access-Control-Allow-Origin"
        );
    }

    // 2. Missing Origin on state-changing HTTP routes (PUT, POST, PATCH, DELETE, OPTIONS) -> 403
    let (put_status, put_headers, put_body) = send_router_request(
        &daemon,
        Method::PUT,
        "/api/flows/should-not-persist",
        Some(&host),
        None,
        Some(serde_json::to_value(minimal_flow("should-not-persist"))?),
    )
    .await?;
    assert_no_acao_and_forbidden(put_status, &put_headers, &put_body)?;
    assert!(
        daemon
            .state()
            .db
            .get_flow(&FlowId::from("should-not-persist"))
            .await?
            .is_none(),
        "missing-Origin PUT must not persist flow"
    );

    let (post_status, post_headers, post_body) = send_router_request(
        &daemon,
        Method::POST,
        "/api/flows/seed-missing/runs",
        Some(&host),
        None,
        None,
    )
    .await?;
    assert_no_acao_and_forbidden(post_status, &post_headers, &post_body)?;

    let (patch_status, patch_headers, patch_body) = send_router_request(
        &daemon,
        Method::PATCH,
        "/api/sessions/ses_missing",
        Some(&host),
        None,
        Some(serde_json::json!({ "status": "Paused" })),
    )
    .await?;
    assert_no_acao_and_forbidden(patch_status, &patch_headers, &patch_body)?;

    let (del_status, del_headers, del_body) = send_router_request(
        &daemon,
        Method::DELETE,
        "/api/flows/seed-missing",
        Some(&host),
        None,
        None,
    )
    .await?;
    assert_no_acao_and_forbidden(del_status, &del_headers, &del_body)?;
    assert!(
        daemon
            .state()
            .db
            .get_flow(&FlowId::from("seed-missing"))
            .await?
            .is_some(),
        "missing-Origin DELETE must not remove flow"
    );

    let (opt_status, opt_headers, opt_body) = send_router_request(
        &daemon,
        Method::OPTIONS,
        "/api/flows/seed-missing",
        Some(&host),
        None,
        None,
    )
    .await?;
    assert_no_acao_and_forbidden(opt_status, &opt_headers, &opt_body)?;

    // 3. Missing Origin on WebSocket upgrade -> 403
    let (ws_code, ws_head, ws_body) = send_wire_request(
        &daemon,
        "GET",
        &format!("/api/runs/{run_id}/ws"),
        None,
        &[
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("Sec-WebSocket-Version", "13"),
        ],
    )
    .await?;
    assert_eq!(ws_code, 403, "expected 403 on missing WS origin:\n{ws_head}");
    let ws_err: ApiErrorResponse = serde_json::from_slice(&ws_body)?;
    assert_eq!(ws_err.code, "ORIGIN_FORBIDDEN");

    daemon.shutdown().await;
    Ok(())
}
