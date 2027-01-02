#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The local request boundary: loopback-only binding, and Host plus exact Origin on every
//! HTTP request and WebSocket upgrade, with no login or token.

mod support;

use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection};
use flow_daemon::{DaemonConfig, DaemonError, RunningDaemon, start_daemon_with_detector};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
/// (label, method, path, Host, Origin, extra headers, forbidden)
type Case<'a> = (
    &'a str,
    &'a Method,
    &'a str,
    &'a str,
    Option<&'a str>,
    &'a [(&'a str, &'a str)],
    bool,
);

/// Detects nothing, so no CLI is ever probed.
struct NoCliDetector;

#[async_trait]
impl CliProviderDetector for NoCliDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

fn config(tmp: &TempDir, host: &str) -> DaemonConfig {
    DaemonConfig {
        data_dir: tmp.path().join("data"),
        host: host.to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        git_config_global: support::test_git_config(),
        plugin_clone_dir: std::env::temp_dir(),
    }
}

async fn start(tmp: &TempDir) -> TestResult<RunningDaemon> {
    Ok(start_daemon_with_detector(
        support::accepted(config(tmp, "127.0.0.1")),
        Arc::new(NoCliDetector),
    )
    .await?)
}

#[tokio::test]
async fn non_loopback_bind_hosts_are_refused_before_anything_opens() -> TestResult {
    for host in ["0.0.0.0", "::", "192.168.1.20", "example.com"] {
        let tmp = TempDir::new()?;
        match start_daemon_with_detector(config(&tmp, host), Arc::new(NoCliDetector)).await {
            Err(DaemonError::NonLoopbackBind(refused)) => assert_eq!(refused, host),
            Err(other) => return Err(format!("{host}: unexpected error {other}").into()),
            Ok(daemon) => {
                daemon.shutdown().await;
                return Err(format!("{host}: daemon must not start").into());
            }
        }
        // Refused before the data directory, its lock or a socket was touched.
        assert!(
            !tmp.path().join("data").exists(),
            "{host}: data dir created"
        );
    }
    Ok(())
}

#[tokio::test]
async fn host_origin_and_cors_admit_only_the_exact_app_origin() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start(&tmp).await?;
    let app = daemon.origin();
    let host = daemon.addr().to_string();
    let port = daemon.addr().port();
    let other = if port == 4173 { 4174 } else { 4173 };
    // An agent's preview server on another local port, and other foreign origins.
    let preview = format!("http://127.0.0.1:{other}");
    let preview_localhost = format!("http://localhost:{other}");
    let other_port_host = format!("127.0.0.1:{other}");
    let (localhost_host, localhost_app) = (
        format!("localhost:{port}"),
        format!("http://localhost:{port}"),
    );
    let (evil_host, lan_host) = (
        format!("evil.example:{port}"),
        format!("192.168.1.20:{port}"),
    );
    let ws: &[(&str, &str)] = &[
        ("upgrade", "websocket"),
        ("connection", "Upgrade"),
        ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ("sec-websocket-version", "13"),
    ];
    let preflight: &[(&str, &str)] = &[("access-control-request-method", "POST")];
    let (get, post, options) = (Method::GET, Method::POST, Method::OPTIONS);
    let (health, refresh, run_ws) = (
        "/api/health",
        "/api/harnesses/refresh",
        "/api/runs/run-1/ws",
    );

    #[rustfmt::skip]
    let cases: Vec<Case<'_>> = vec![
        ("exact app GET", &get, health, &host, None, &[], false),
        ("exact app POST", &post, refresh, &host, Some(&app), &[], false),
        ("localhost host, same origin", &get, health, &localhost_host, Some(&localhost_app), &[], false),
        ("foreign Host (DNS rebinding)", &get, health, &evil_host, None, &[], true),
        ("LAN Host", &get, health, &lan_host, None, &[], true),
        ("Host on another local port", &get, health, &other_port_host, None, &[], true),
        ("foreign Origin POST", &post, refresh, &host, Some("https://evil.example"), &[], true),
        ("preview port Origin POST", &post, refresh, &host, Some(&preview), &[], true),
        ("preview port Origin GET", &get, health, &host, Some(&preview_localhost), &[], true),
        ("preview port WS handshake", &get, run_ws, &host, Some(&preview), ws, true),
        ("WS handshake without Origin", &get, run_ws, &host, None, ws, true),
        ("exact app WS handshake", &get, run_ws, &host, Some(&app), ws, false),
        ("preview port CORS preflight", &options, refresh, &host, Some(&preview), preflight, true),
        ("null Origin CORS preflight", &options, refresh, &host, Some("null"), preflight, true),
        ("exact app CORS preflight", &options, refresh, &host, Some(&app), preflight, false),
    ];

    for (label, method, path, host_header, origin, extra, forbidden) in cases {
        let mut req = Request::builder()
            .method(method.clone())
            .uri(path)
            .header(header::HOST, host_header);
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        for (name, value) in extra {
            req = req.header(*name, *value);
        }
        let res = daemon.router().oneshot(req.body(Body::empty())?).await?;
        let status = res.status();
        let allow_origin = res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        // CORS is never permissive: no wildcard, and only the exact app origin is echoed.
        assert_ne!(allow_origin.as_deref(), Some("*"), "{label}: wildcard CORS");
        if forbidden {
            assert_eq!(status, StatusCode::FORBIDDEN, "{label}");
            assert!(allow_origin.is_none(), "{label}: CORS header on a refusal");
        } else {
            assert_ne!(status, StatusCode::FORBIDDEN, "{label}");
            assert_eq!(
                allow_origin.is_some(),
                origin.is_some(),
                "{label}: CORS header"
            );
            if let Some(origin) = origin {
                assert_eq!(allow_origin.as_deref(), Some(origin), "{label}: exact echo");
            }
            if *method == Method::GET && path == health {
                assert_eq!(status, StatusCode::OK, "{label}: no token needed");
            }
        }
    }

    daemon.shutdown().await;
    Ok(())
}
