#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! FTR-LOCAL: app settings over PATCH, the local model server check, the per-run OpenCode
//! config and the classification of a run whose local server does not answer.

mod support;

use std::{collections::BTreeMap, path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderDetector, ConversationMode, HarnessAdapter,
    HarnessCommandLine, HarnessDetection, HarnessRequest, LocalServerProbe, NodeId, QuotaStatus,
    RunId, ToolPermissions,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_harnesses::{HeadlessHarnessAdapter, OpenCodeHarness, runner::LOCAL_MODEL_SERVER_URL_VAR};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoDetector;

#[async_trait]
impl CliProviderDetector for NoDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

async fn boot(data_dir: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(NoDetector)).await?)
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let body = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&v)?)
        }
        None => Body::empty(),
    };
    let resp = daemon.router().oneshot(builder.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await?;
    Ok((status, serde_json::from_slice(&bytes)?))
}

/// A one-request-at-a-time OpenAI-compatible server answering `GET /v1/models`.
async fn mock_models_server() -> TestResult<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0_u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body =
                r#"{"object":"list","data":[{"id":"qwen3-coder"},{"id":"nomic-embed-text"}]}"#;
            let status = if request.starts_with("GET /v1/models ") {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let reply = format!(
                "HTTP/1.0 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    Ok(format!("http://{addr}/v1"))
}

async fn closed_url() -> TestResult<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    drop(listener);
    Ok(format!("http://{addr}/v1"))
}

#[tokio::test]
async fn settings_patch_updates_only_named_keys_and_refuses_secrets() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = boot(tmp.path()).await?;
    let file = tmp.path().join("settings.json");
    std::fs::write(&file, r#"{"workspace_root":"/tmp/ws","future_flag":1}"#)?;

    let cases: [(Value, StatusCode, Option<&str>); 7] = [
        (
            json!({ "local_model_server_url": " http://127.0.0.1:1234/v1/ " }),
            StatusCode::OK,
            None,
        ),
        (
            json!({ "local_model_server_url": "http://user:pw@127.0.0.1:1234/v1" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("embedded_credentials"),
        ),
        (
            json!({ "legacy_code_check_command": "sk-ant-a1a1a1a1a1a1a1a1a1a1a1a1" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("forbidden_secret"),
        ),
        (
            json!({ "api_key": "x" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("unknown_setting"),
        ),
        (json!({ "workspace_root": null }), StatusCode::OK, None),
        // The stall warning must come before the stop, both positive.
        (
            json!({ "stall_warn_minutes": 15, "stall_stop_minutes": 15 }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("out_of_range"),
        ),
        (
            json!({ "stall_stop_minutes": 0 }),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("invalid_field"),
        ),
    ];
    for (patch, want, code) in cases {
        let (status, body) =
            send(&daemon, Method::PATCH, "/api/settings", Some(patch.clone())).await?;
        assert_eq!(status, want, "{patch}: {body}");
        if let Some(code) = code {
            assert_eq!(body["fields"][0]["code"], code, "{patch}: {body}");
            let named = patch.as_object().is_some_and(|p| {
                p.contains_key(body["fields"][0]["field"].as_str().unwrap_or_default())
            });
            assert!(named || code == "unknown_setting" || code == "forbidden_secret");
        }
    }
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert_eq!(
        on_disk,
        json!({
            "local_model_server_url": "http://127.0.0.1:1234/v1", "future_flag": 1,
            "schema_version": flow_contracts::SETTINGS_SCHEMA_VERSION,
            "app_version": env!("CARGO_PKG_VERSION"),
        })
    );
    let (_, got) = send(&daemon, Method::GET, "/api/settings", None).await?;
    assert_eq!(
        got,
        json!({ "local_model_server_url": "http://127.0.0.1:1234/v1" })
    );
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_model_check_splits_models_and_reports_a_silent_server() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = boot(tmp.path()).await?;
    let check = "/api/local-models/check";

    let (status, probe) = send(&daemon, Method::POST, check, None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_value::<LocalServerProbe>(probe)?,
        LocalServerProbe::NotConfigured
    );

    let live = mock_models_server().await?;
    let (_, probe) = send(&daemon, Method::POST, check, Some(json!({ "url": live }))).await?;
    assert_eq!(
        serde_json::from_value::<LocalServerProbe>(probe)?,
        LocalServerProbe::Reachable {
            chat_models: vec!["qwen3-coder".to_owned()],
            embedding_models: vec!["nomic-embed-text".to_owned()],
        }
    );

    // The saved address is used when the body names none.
    let dead = closed_url().await?;
    send(
        &daemon,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "local_model_server_url": dead })),
    )
    .await?;
    let (_, probe) = send(&daemon, Method::POST, check, None).await?;
    let LocalServerProbe::Unreachable { message } = serde_json::from_value(probe)? else {
        return Err("a closed port must be unreachable".into());
    };
    assert!(
        message
            .to_lowercase()
            .contains("the local model server does not answer")
    );
    daemon.shutdown().await;
    Ok(())
}

#[test]
fn opencode_writes_the_local_server_into_its_private_run_config() -> TestResult {
    let scratch = Path::new("/ws/.prometheon/runs/r1/scratch/n1");
    let mut cmd = OpenCodeHarness.build_invocation(&AgentInvocation {
        read_only_dirs: None,
        model: Some("local/qwen3-coder".to_owned()),
        effort: None,
        system_prompt: String::new(),
        prompt: "hi".to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: true,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        working_dir: "/ws".into(),
        extra_dirs: Vec::new(),
        mcp_servers: Vec::new(),
        scratch_dir: scratch.to_path_buf(),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    });
    OpenCodeHarness.attach_local_model_server(
        &mut cmd,
        scratch,
        "http://127.0.0.1:1234/v1",
        "qwen3-coder",
    );

    assert!(
        cmd.args
            .windows(2)
            .any(|w| w == ["--model", "local/qwen3-coder"])
    );
    let [file] = cmd.scratch_files.as_slice() else {
        return Err("exactly one opencode.json".into());
    };
    let cfg: Value = serde_json::from_str(&file.contents)?;
    let local = &cfg["provider"]["local"];
    assert_eq!(
        local["options"],
        json!({ "baseURL": "http://127.0.0.1:1234/v1" })
    );
    assert!(local["models"]["qwen3-coder"].is_object());
    assert_eq!(
        cfg["permission"]["edit"], "deny",
        "the read-only rules stay"
    );
    assert!(
        !file.contents.to_lowercase().contains("key"),
        "no key field"
    );
    assert_eq!(
        cmd.env.set.get("OPENCODE_CONFIG").map(String::as_str),
        scratch.join("opencode.json").to_str()
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_run_on_a_silent_local_server_is_not_a_rate_limit() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new()?;
    let cli = tmp.path().join("fake-local-cli.sh");
    std::fs::write(
        &cli,
        "#!/bin/sh\necho 'Error: 429 Too Many Requests' >&2\nexit 1\n",
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let dead = closed_url().await?;
    let adapter = HeadlessHarnessAdapter::default();

    for marked in [true, false] {
        let mut command_line = HarnessCommandLine {
            program: cli.to_string_lossy().into_owned(),
            ..HarnessCommandLine::default()
        };
        if marked {
            command_line
                .env
                .set
                .insert(LOCAL_MODEL_SERVER_URL_VAR.to_owned(), dead.clone());
        }
        let req = HarnessRequest {
            run_id: RunId::from("run-local"),
            node_id: NodeId::from("node-local"),
            iteration: 1,
            harness_id: None,
            command_line,
            output_globs: Vec::new(),
            workdir: tmp.path().to_path_buf(),
            scratch_dir: tmp.path().join("scratch"),
            log_file: tmp.path().join("logs/run.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, _log_rx) = mpsc::channel(64);
        let outcome = adapter.execute(req, log_tx, CancellationToken::new()).await;
        if marked {
            let err = outcome
                .err()
                .ok_or("a silent local server must fail the run")?;
            assert!(
                err.to_string().contains("local_server_unreachable"),
                "{err}"
            );
        } else {
            let quota = outcome?.quota_status;
            assert!(matches!(quota, QuotaStatus::Exhausted { .. }), "{quota:?}");
        }
    }
    Ok(())
}
