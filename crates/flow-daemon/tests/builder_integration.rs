#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AgentRuntimeConfig, CliProviderDetector, FlowGraph, HarnessDetection, HarnessId,
    LoginState, OutputContract, Project,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::agent_config_path, flow_configs::flow_config_path,
    start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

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

trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}

async fn connect_ws(
    daemon: &RunningDaemon,
    path: &str,
) -> TestResult<(Box<dyn AsyncStream>, Option<tokio::task::JoinHandle<()>>)> {
    let addr = daemon.addr();
    let host = addr.to_string();
    let (mut stream, srv): (Box<dyn AsyncStream>, Option<tokio::task::JoinHandle<()>>) =
        match TcpStream::connect(addr).await {
            Ok(s) => (Box::new(s), None),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let (client, server_io) = tokio::io::duplex(64 * 1024);
                let (tx, rx) = tokio::sync::mpsc::channel(1);
                tx.send(server_io).await?;
                let router = daemon.router();
                let handle = tokio::spawn(async move {
                    let _ = axum::serve(DuplexListener { rx }, router).await;
                });
                (Box::new(client), Some(handle))
            }
            Err(e) => return Err(e.into()),
        };
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Upgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;
    let mut hdr = Vec::new();
    let mut b = [0_u8; 1];
    while !hdr.ends_with(b"\r\n\r\n") {
        if stream.read(&mut b).await? == 0 {
            return Err("EOF during WS handshake".into());
        }
        hdr.push(b[0]);
    }
    let s = String::from_utf8(hdr)?;
    if !s.starts_with("HTTP/1.1 101") {
        return Err(format!("WS handshake failed: {s}").into());
    }
    Ok((stream, srv))
}

/// Every CLI installed in `.0`, where the E2E child's fake `claude` is.
struct AllInstalledDetector(PathBuf);

#[async_trait]
impl CliProviderDetector for AllInstalledDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [
            ("ClaudeCode", "claude"),
            ("Codex", "codex"),
            ("Antigravity", "agy"),
            ("Pi", "pi"),
            ("Hermes", "hermes"),
            ("OpenCode", "opencode"),
        ]
        .into_iter()
        .map(|(id, bin)| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            resolved_path: Some(self.0.join(bin)),
            version: Some("1.0.0-fake".to_owned()),
            login: LoginState::Unknown,
            checked_versions: None,
            checked_version_notice: None,
        })
        .collect()
    }
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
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
    Ok((
        resp.status(),
        to_bytes(resp.into_body(), 8 * 1024 * 1024).await?.to_vec(),
    ))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let (st, bytes) = send_raw(daemon, method, uri, body).await?;
    let val = serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "{uri} ({st}): {e}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((st, val))
}

async fn read_ws_frame(stream: &mut (impl AsyncRead + Unpin)) -> TestResult<Value> {
    let mut head = [0_u8; 2];
    stream.read_exact(&mut head).await?;
    let len_ind = head[1] & 0x7f;
    let len: usize = if len_ind < 126 {
        usize::from(len_ind)
    } else if len_ind == 126 {
        let mut ext = [0_u8; 2];
        stream.read_exact(&mut ext).await?;
        usize::from(u16::from_be_bytes(ext))
    } else {
        let mut ext = [0_u8; 8];
        stream.read_exact(&mut ext).await?;
        usize::try_from(u64::from_be_bytes(ext))?
    };
    let mut payload = vec![0_u8; len];
    stream.read_exact(&mut payload).await?;
    Ok(serde_json::from_slice(&payload)?)
}

fn sample_agent_cfg(id: &str, name: &str, model: &str, with_perms: bool) -> Value {
    json!({
        "schema_version": 1,
        "agent_id": id,
        "name": name,
        "role": "QA Engineer",
        "category": "Qa",
        "backing_kind": "ConfigFile",
        "harness_class": "ClaudeCodeHarness",
        "provider": "ClaudeCode",
        "model": model,
        "system_prompt": "Verify everything.",
        "main_prompt": "{{brief}}",
        "output_contract": if with_perms {
            json!({ "kind": "code", "check_command": "cargo test" })
        } else {
            json!({ "kind": "text", "expected_files": [] })
        },
        "tools": {
            "read": true,
            "edit": with_perms,
            "shell": with_perms,
            "web": with_perms,
            "library_item_ids": []
        },
        "fallback_models": [],
        "fallback_when_judging": false,
        "capabilities": ["slash-commands"],
        "budgets": { "timeout_secs": 120 }
    })
}

fn sample_flow_cfg(flow_id: &str, name: &str, agent_id: &str) -> Value {
    json!({
        "schema_version": 1,
        "flow_id": flow_id,
        "name": name,
        "description": "Drafted flow",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20.0, "y": 200.0 } },
        "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 768.0, "y": 200.0 } },
        "rounds": [],
        "turns": [
            {
                "id": "turn_1",
                "order_index": 1,
                "title": "1 Verify",
                "description": "Verify deliverables",
                "output_name": "result",
                "output_kind": "Code",
                "conversation_turns": null
            }
        ],
        "inputs": [
            {
                "node_id": "input-brief",
                "label": "Brief",
                "media_kind": "Text",
                "value": { "Text": "Run QA check" },
                "turn_id": null,
                "position": { "x": 164.0, "y": 200.0 }
            }
        ],
        "agents": [
            {
                "node_id": "node_qa",
                "label": "QA Node",
                "agent_id": agent_id,
                "output_kind": "Code",
                "turn_id": "turn_1",
                "round_id": null,
                "parent_loop_id": null,
                "gate_role": null,
                "consult_agent_names": null,
                "output_globs": [],
                "position": { "x": 420.0, "y": 200.0 }
            }
        ],
        "loops": [],
        "connections": [
            {
                "id": "edge-start-qa",
                "from_node": "node-start",
                "from_port": "out",
                "to_node": "node_qa",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "edge-brief-qa",
                "from_node": "input-brief",
                "from_port": "out",
                "to_node": "node_qa",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ]
    })
}

#[tokio::test]
async fn builder_end_to_end_draft_revert_hand_edit_conflicts_and_atomic_save() -> TestResult {
    if std::env::var_os("PROMETHEON_BUILDER_E2E_CHILD").is_none() {
        let tmp = TempDir::new()?;
        let bin_dir = tmp.path().join("bin");
        let token_file = tmp.path().join("captured_token.json");
        let bridge_dir = tmp.path().join("mcp_bridge");
        std::fs::create_dir_all(&bin_dir)?;
        std::fs::create_dir_all(&bridge_dir)?;
        let script = std::fs::canonicalize(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-builder-cli.mjs"),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let wrapper = bin_dir.join("claude");
            // Set by the fake CLI itself: a name like `*TOKEN*` is held back from what a CLI
            // inherits (ENVIRONMENT-04B).
            std::fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nFAKE_BUILDER_RECORD_TOKEN_FILE=\"{}\" exec node \"{}\" \"$@\"\n",
                    token_file.display(),
                    script.display()
                ),
            )?;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
        }
        let old_path = std::env::var_os("PATH").unwrap_or_default();
        let new_path = std::env::join_paths(
            std::iter::once(bin_dir.clone()).chain(std::env::split_paths(&old_path)),
        )?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "builder_end_to_end_draft_revert_hand_edit_conflicts_and_atomic_save",
                "--nocapture",
            ])
            .env("PATH", new_path)
            .env("PROMETHEON_BUILDER_E2E_BIN", &bin_dir)
            .env("PROMETHEON_BUILDER_E2E_CHILD", "1")
            .env("FAKE_BUILDER_RECORD_TOKEN_FILE", &token_file)
            .env("PROMETHEON_BUILDER_SANDBOX_BRIDGE_DIR", &bridge_dir)
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "builder E2E child failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        return Ok(());
    }
    if let Err(err) = run_e2e_child().await {
        eprintln!("CHILD_ERR: {err:?}");
        return Err(err);
    }
    Ok(())
}

async fn run_e2e_child() -> TestResult {
    let token_file = PathBuf::from(
        std::env::var_os("FAKE_BUILDER_RECORD_TOKEN_FILE")
            .ok_or("missing FAKE_BUILDER_RECORD_TOKEN_FILE")?,
    );
    let bridge_dir = PathBuf::from(
        std::env::var_os("PROMETHEON_BUILDER_SANDBOX_BRIDGE_DIR")
            .ok_or("missing PROMETHEON_BUILDER_SANDBOX_BRIDGE_DIR")?,
    );
    let tmp = TempDir::new()?;
    let (data_dir, ws_dir) = (tmp.path().join("data"), tmp.path().join("workspace"));
    tokio::fs::create_dir_all(&ws_dir).await?;

    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(AllInstalledDetector(PathBuf::from(
            std::env::var_os("PROMETHEON_BUILDER_E2E_BIN")
                .ok_or("missing PROMETHEON_BUILDER_E2E_BIN")?,
        ))),
    )
    .await?;
    let bridge_router = daemon.router();
    let bridge_host = daemon.addr().to_string();
    let bridge_task = tokio::spawn(async move {
        loop {
            if let Ok(mut rd) = tokio::fs::read_dir(&bridge_dir).await {
                while let Ok(Some(ent)) = rd.next_entry().await {
                    let name = ent.file_name().to_string_lossy().into_owned();
                    if name.starts_with("req_") && name.ends_with(".json") {
                        let req_path = ent.path();
                        let Ok(raw) = tokio::fs::read_to_string(&req_path).await else {
                            continue;
                        };
                        let _ = tokio::fs::remove_file(&req_path).await;
                        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                            continue;
                        };
                        let tok = v["token"].as_str().unwrap_or_default();
                        let body = v["body"].as_str().unwrap_or_default().to_owned();
                        let req = Request::builder()
                            .method(Method::POST)
                            .uri("/api/builder/mcp")
                            .header(header::HOST, &bridge_host)
                            .header(header::AUTHORIZATION, format!("Bearer {tok}"))
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(body));
                        let (status, text) = match req {
                            Ok(r) => match bridge_router.clone().oneshot(r).await {
                                Ok(resp) => {
                                    let st = resp.status().as_u16();
                                    let b = to_bytes(resp.into_body(), 4 * 1024 * 1024)
                                        .await
                                        .unwrap_or_default();
                                    (st, String::from_utf8_lossy(&b).into_owned())
                                }
                                Err(e) => match e {},
                            },
                            Err(e) => (500, e.to_string()),
                        };
                        let res_name = name.replacen("req_", "res_", 1);
                        let tmp_res = bridge_dir.join(format!("{res_name}.tmp"));
                        let final_res = bridge_dir.join(res_name);
                        if tokio::fs::write(
                            &tmp_res,
                            serde_json::json!({ "status": status, "text": text }).to_string(),
                        )
                        .await
                        .is_ok()
                        {
                            let _ = tokio::fs::rename(&tmp_res, &final_res).await;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    assert_eq!(daemon.state().detection_cache.get().await.len(), 6);

    let (st, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "BuilderWS", "description": "", "root_path": ws_dir })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, orch_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Builder Orchestrator",
            "role": "Architect",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "system_prompt": "Orch",
                "main_prompt": "{{brief}}",
                "tools": { "read": false, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "text", "expected_files": [] },
            "budgets": { "timeout_secs": 30 }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, non_mcp_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Non MCP Agent",
            "role": "Tester",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "Hermes",
                "model": "hermes-default",
                "system_prompt": "No MCP",
                "main_prompt": "{{brief}}",
                "tools": { "read": false, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "text", "expected_files": [] },
            "budgets": { "timeout_secs": 30 }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, chat_res): (_, Value) = send_json(
        &daemon,
        Method::POST,
        "/api/builder/chats",
        Some(json!({
            "title": "Build QA flow",
            "project_id": project.id,
            "orchestrator_agent_id": orch_agent.id
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let chat_id = chat_res["chat"]["id"]
        .as_str()
        .ok_or("missing chat id")?
        .to_owned();
    let draft_id = chat_res["draft"]["id"]
        .as_str()
        .ok_or("missing draft id")?
        .to_owned();

    // A harness without MCP (Hermes) is refused with HTTP 422 before anything runs.
    let (non_mcp_st, _) = send_raw(
        &daemon,
        Method::POST,
        &format!("/api/builder/chats/{chat_id}/messages"),
        Some(json!({ "content": "Hello", "orchestrator_agent_id": non_mcp_agent.id })),
    )
    .await?;
    assert_eq!(non_mcp_st, StatusCode::UNPROCESSABLE_ENTITY);

    let (mut ws, ws_srv) = connect_ws(
        &daemon,
        &format!("/api/builder/chats/{chat_id}/ws?project_id={}", project.id),
    )
    .await?;

    // Step 1: Draft agent via MCP.
    let draft_agent_args = json!({
        "agent_id": "agt_builder_qa",
        "config": sample_agent_cfg("agt_builder_qa", "Builder QA", "claude-sonnet-4-6", true),
        "rationale": "Dedicated QA check",
        "label": "Draft Builder QA agent"
    });
    let (st, msg1_res): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/chats/{chat_id}/messages"),
        Some(json!({ "content": format!("MCP_TOOL:draft_agent:{draft_agent_args}") })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        msg1_res["draft"]["current"]["agents"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        msg1_res["assistant_message"]["token_usage"]["input_tokens"],
        120
    );
    assert!(
        msg1_res["assistant_message"]["tool_summaries"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    let step1_id = msg1_res["draft"]["steps"][0]["step_id"]
        .as_str()
        .ok_or("missing step 1 id")?
        .to_owned();

    let mut seen_types = Vec::new();
    for _ in 0..10 {
        let Ok(Ok(frame)) =
            tokio::time::timeout(Duration::from_millis(500), read_ws_frame(&mut ws)).await
        else {
            break;
        };
        if let Some(t) = frame["type"].as_str() {
            seen_types.push(t.to_owned());
            if t == "message_complete" {
                break;
            }
        }
    }
    for expected in [
        "tool_summary",
        "draft_updated",
        "token_usage",
        "message_complete",
    ] {
        assert!(
            seen_types.iter().any(|t| t == expected),
            "missing WS frame {expected}: {seen_types:?}"
        );
    }

    // Ephemeral token must be revoked after turn completion; scratch dir not in data_dir & cleaned up.
    let cap: Value = serde_json::from_str(&std::fs::read_to_string(&token_file)?)?;
    let tok_str = cap["token"].as_str().ok_or("missing recorded token")?;
    let cwd_str = cap["cwd"].as_str().ok_or("missing recorded cwd")?;
    assert!(
        !Path::new(cwd_str).starts_with(&data_dir),
        "scratch dir must not be in FLOW_DATA_DIR"
    );
    assert!(
        !Path::new(cwd_str).exists(),
        "disposable scratch dir must be cleaned up"
    );
    let mcp_req = Request::builder()
        .method(Method::POST)
        .uri("/api/builder/mcp")
        .header(header::HOST, daemon.addr().to_string())
        .header(header::AUTHORIZATION, format!("Bearer {tok_str}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(
            &json!({ "jsonrpc": "2.0", "id": 99, "method": "ping" }),
        )?))?;
    let mcp_after = daemon.router().oneshot(mcp_req).await?;
    assert_eq!(mcp_after.status(), StatusCode::UNAUTHORIZED);

    // Step 2: Draft flow via MCP.
    let draft_flow_args = json!({
        "flow_id": "flw_builder_qa",
        "config": sample_flow_cfg("flw_builder_qa", "Builder QA Flow", "agt_builder_qa"),
        "label": "Draft QA flow"
    });
    let (st, msg2_res): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/chats/{chat_id}/messages"),
        Some(json!({ "content": format!("MCP_TOOL:draft_flow:{draft_flow_args}") })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        msg2_res["assistant_message"]["step_id_before"].as_str(),
        Some(step1_id.as_str())
    );
    let step2_id = msg2_res["draft"]["steps"][1]["step_id"]
        .as_str()
        .ok_or("missing step 2 id")?
        .to_owned();

    // Step revert: back to step 1 removes flow, then back to step 2 restores it.
    let (st, reverted): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/drafts/{draft_id}/revert/{step1_id}"),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        reverted["current"]["flows"].as_array().map(Vec::len),
        Some(0)
    );
    let (st, restored): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/drafts/{draft_id}/revert/{step2_id}"),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        restored["current"]["flows"].as_array().map(Vec::len),
        Some(1)
    );

    // Manual draft PUT hand-edit + one-shot edited_by_hand note delivery.
    let mut hand_snap = restored["current"].clone();
    hand_snap["agents"]
        .as_array_mut()
        .ok_or("agents array")?
        .push(json!({
            "agent_id": "agt_hand_added",
            "config": sample_agent_cfg("agt_hand_added", "Hand Added", "claude-sonnet-4-6", false),
            "is_new": true
        }));
    let (st, hand_res): (_, Value) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/builder/drafts/{draft_id}"),
        Some(hand_snap),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hand_res["edited_by_hand_pending_note"], true);

    let (st, after_hand_msg): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/chats/{chat_id}/messages"),
        Some(json!({ "content": "Review my manual edit" })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let asst_text = after_hand_msg["assistant_message"]["content"]
        .as_str()
        .ok_or("missing assistant content")?;
    assert!(asst_text.contains("ACK_EDITED_BY_HAND"), "got: {asst_text}");
    assert!(asst_text.contains("DRAFT_AGENTS=2"), "got: {asst_text}");
    assert_eq!(
        after_hand_msg["draft"]["edited_by_hand_pending_note"],
        false
    );

    // Next turn must NOT receive the one-shot note again.
    let (st, next_msg): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/chats/{chat_id}/messages"),
        Some(json!({ "content": "One more check" })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let next_text = next_msg["assistant_message"]["content"]
        .as_str()
        .ok_or("missing next content")?;
    assert!(
        !next_text.contains("ACK_EDITED_BY_HAND"),
        "note was not one-shot: {next_text}"
    );

    // Save preview + permission stripping + atomic disk/DB/history save.
    let (st, preview): (_, Value) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/builder/drafts/{draft_id}/save-preview"),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(preview["valid"], true);
    assert!(
        preview["proposed_permissions"]
            .as_array()
            .is_some_and(|p| p.len() >= 4)
    );

    let (st, save_res): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/drafts/{draft_id}/save"),
        Some(json!({
            "approved_permission_ids": ["agent:agt_builder_qa:web"],
            "conflict_resolutions": {}
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(
        save_res["saved_flow_ids"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "flw_builder_qa"))
    );

    let (st, saved_qa): (_, AgentProfile) =
        send_json(&daemon, Method::GET, "/api/agents/agt_builder_qa", None).await?;
    assert_eq!(st, StatusCode::OK);
    match &saved_qa.runtime {
        AgentRuntimeConfig::CliHarness { tools, .. } => {
            assert!(tools.web);
            assert!(!tools.shell && !tools.edit);
        }
        AgentRuntimeConfig::CustomProgram { .. } => return Err("unexpected CustomProgram".into()),
    }
    assert!(
        saved_qa
            .ui_meta
            .as_ref()
            .and_then(|m| m.plugins.as_ref())
            .is_none_or(|p| p.values().all(|o| o
                .switches
                .as_ref()
                .is_none_or(|s| s.0.values().all(|&v| !v))))
    );
    assert!(matches!(
        saved_qa.output_contract,
        OutputContract::Code {
            check_command: None
        }
    ));

    assert!(agent_config_path(&data_dir, &saved_qa.id).is_file());
    assert!(flow_config_path(&data_dir, &"flw_builder_qa".into()).is_file());
    let (st, saved_flow): (_, FlowGraph) =
        send_json(&daemon, Method::GET, "/api/flows/flw_builder_qa", None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(saved_flow.name, "Builder QA Flow");

    let hist_agent: Value = serde_json::from_str(&std::fs::read_to_string(
        data_dir.join("agents/.history/agt_builder_qa/1.json"),
    )?)?;
    assert_eq!(
        hist_agent["builder_chat_id"].as_str(),
        Some(chat_id.as_str())
    );
    let hist_flow: Value = serde_json::from_str(&std::fs::read_to_string(
        data_dir.join("flows/.history/flw_builder_qa/1.json"),
    )?)?;
    assert_eq!(
        hist_flow["builder_chat_id"].as_str(),
        Some(chat_id.as_str())
    );

    // Concurrent-edit conflict blocking (409) & resolution.
    let (st, _): (_, Value) = send_json(
        &daemon,
        Method::PUT,
        "/api/agents/agt_builder_qa",
        Some(json!({
            "name": "Builder QA",
            "role": "Updated Externally",
            "runtime": saved_qa.runtime,
            "output_contract": saved_qa.output_contract,
            "budgets": saved_qa.budgets,
            "ui_meta": saved_qa.ui_meta
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let conflict_args = json!({
        "agent_id": "agt_builder_qa",
        "config": sample_agent_cfg("agt_builder_qa", "Builder QA", "claude-sonnet-4-6", false),
        "base_revision": 1,
        "is_new": false,
        "label": "Stale edit"
    });
    let (st, _): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/chats/{chat_id}/messages"),
        Some(json!({ "content": format!("MCP_TOOL:draft_agent:{conflict_args}") })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let (conflict_st, _) = send_raw(
        &daemon,
        Method::POST,
        &format!("/api/builder/drafts/{draft_id}/save"),
        Some(json!({ "approved_permission_ids": [], "conflict_resolutions": {} })),
    )
    .await?;
    assert_eq!(conflict_st, StatusCode::CONFLICT);

    let (st, resolved_save): (_, Value) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/builder/drafts/{draft_id}/save"),
        Some(json!({
            "approved_permission_ids": [],
            "conflict_resolutions": {
                "agt_builder_qa": "save_as_copy",
                "agt_hand_added": "skip",
                "flw_builder_qa": "skip"
            }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "resolved_save={resolved_save}");
    assert!(
        resolved_save["saved_agent_ids"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );

    // Invalid draft must block save with 422. An empty model is valid (the CLI's own default),
    // an agent with no role is not.
    let mut no_role = sample_agent_cfg("agt_no_role", "Invalid", "", false);
    no_role["role"] = json!("");
    let (st, invalid_chat): (_, Value) = send_json(
        &daemon,
        Method::POST,
        "/api/builder/chats",
        Some(json!({ "title": "Invalid test", "project_id": project.id })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let invalid_draft_id = invalid_chat["draft"]["id"]
        .as_str()
        .ok_or("missing invalid draft id")?;
    let (st, _) = send_raw(
        &daemon,
        Method::PUT,
        &format!("/api/builder/drafts/{invalid_draft_id}"),
        Some(json!({
            "agents": [{
                "agent_id": "agt_no_role",
                "config": no_role,
                "is_new": true
            }],
            "flows": [],
            "rationales": []
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (invalid_save_st, _) = send_raw(
        &daemon,
        Method::POST,
        &format!("/api/builder/drafts/{invalid_draft_id}/save"),
        Some(json!({ "approved_permission_ids": [], "conflict_resolutions": {} })),
    )
    .await?;
    assert_eq!(invalid_save_st, StatusCode::UNPROCESSABLE_ENTITY);

    // A drafted flow step running a flow neither drafted nor saved is refused when saved.
    let mut runs_nowhere = sample_flow_cfg("flw_runs_nowhere", "Runs nowhere", "agt_builder_qa");
    runs_nowhere["subflow_nodes"] = json!([{ "node_id": "node_sub", "label": "Sub",
        "flow_id": "flw_nowhere", "output_kind": "Code", "turn_id": "turn_1",
        "position": { "x": 600.0, "y": 200.0 } }]);
    let draft = json!({ "agents": [], "rationales": [], "flows": [{
        "flow_id": "flw_runs_nowhere", "config": runs_nowhere, "is_new": true }] });
    let uri = format!("/api/builder/drafts/{invalid_draft_id}");
    assert_eq!(
        send_raw(&daemon, Method::PUT, &uri, Some(draft)).await?.0,
        StatusCode::OK
    );
    let save = json!({ "approved_permission_ids": [], "conflict_resolutions": {} });
    let (st, refused) = send_raw(&daemon, Method::POST, &format!("{uri}/save"), Some(save)).await?;
    let refused = String::from_utf8_lossy(&refused);
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(refused.contains("was not found"), "{refused}");
    let (st, _) = send_raw(&daemon, Method::GET, "/api/flows/flw_runs_nowhere", None).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Delete chat preserves saved agents & flows.
    let (del_st, _) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/builder/chats/{chat_id}"),
        None,
    )
    .await?;
    assert_eq!(del_st, StatusCode::NO_CONTENT);
    let (get_a, _) = send_raw(&daemon, Method::GET, "/api/agents/agt_builder_qa", None).await?;
    let (get_f, _) = send_raw(&daemon, Method::GET, "/api/flows/flw_builder_qa", None).await?;
    assert_eq!((get_a, get_f), (StatusCode::OK, StatusCode::OK));

    if let Some(h) = ws_srv {
        h.abort();
    }
    bridge_task.abort();
    daemon.shutdown().await;
    Ok(())
}
