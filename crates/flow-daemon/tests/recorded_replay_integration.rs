#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A daemon run of every registered harness on its recorded `usage` stream (QUALITY-01): each
//! CLI is the fake CLI replaying `tests/fixtures/recordings/<harness id>/usage`. The run must
//! succeed with the tokens the recording reports, log what the CLI printed byte for byte, and
//! replay the same events from the workspace store, before and after the daemon restarts.
//! No real CLI runs and nothing touches the network.

mod support;

use std::{
    num::NonZeroU32,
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
    AgentId, AgentProfile, AgentRuntimeConfig, CliProviderDetector, EdgeKind, EventPayload,
    FlowEdge, FlowGraph, FlowId, FlowNode, FlowValue, GitSnapshot, HarnessDetection, HarnessId,
    HarnessRegistry, InvocationBudgets, LogStream, LoginState, NodeId, NodeKind, NodePosition,
    OutputContract, PortId, QuotaStatus, RunDetailsResponse, RunEvent, RunStatus, StartRunResponse,
    StoredEvent, ToolPermissions, default_ports_for_kind, ports,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_harnesses::DefaultHarnessRegistry;
use serde_json::Value;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

/// Every harness installed at its shim in `bin`.
struct Shims(PathBuf);

#[async_trait]
impl CliProviderDetector for Shims {
    async fn detect(&self) -> Vec<HarnessDetection> {
        (DefaultHarnessRegistry::default().all().iter())
            .map(|h| HarnessDetection {
                harness_id: h.harness_id(),
                installed: true,
                version: None,
                resolved_path: Some(self.0.join(h.binary_name())),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

async fn boot(data: &Path, bin: &Path) -> TestResult<RunningDaemon> {
    let config = support::accepted(DaemonConfig {
        data_dir: data.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    });
    Ok(start_daemon_with_detector(config, Arc::new(Shims(bin.to_path_buf()))).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin());
    let req = match body {
        Some(v) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))?,
        None => req.body(Body::empty())?,
    };
    let response = d.router().oneshot(req).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Every event of `run_id` from `/api/runs/{id}/ws` until the daemon closes it (it closes after
/// the run's terminal event). The bound only guards against a hang.
async fn run_events(d: &RunningDaemon, run_id: &str) -> TestResult<Vec<StoredEvent>> {
    let read = async {
        let mut ws = TcpStream::connect(d.addr()).await?;
        let host = d.addr().to_string();
        let upgrade = format!(
            "GET /api/runs/{run_id}/ws HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        ws.write_all(upgrade.as_bytes()).await?;
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(ws.read_u8().await?);
        }
        assert!(
            head.starts_with(b"HTTP/1.1 101"),
            "{}",
            String::from_utf8_lossy(&head)
        );
        let mut events = Vec::new();
        loop {
            let (op, len) = (ws.read_u8().await? & 0x0f, ws.read_u8().await? & 0x7f);
            let len = match len {
                126 => usize::from(ws.read_u16().await?),
                127 => usize::try_from(ws.read_u64().await?)?,
                short => usize::from(short),
            };
            let mut payload = vec![0_u8; len];
            ws.read_exact(&mut payload).await?;
            match op {
                0x1 => events.push(serde_json::from_slice(&payload)?),
                0x8 => return Ok::<_, Box<dyn std::error::Error>>(events),
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(300), read).await?
}

fn node(id: &str, kind: NodeKind) -> FlowNode {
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

fn agent(id: &AgentId, provider: HarnessId, model: String) -> AgentProfile {
    let tools = ToolPermissions {
        read: true,
        edit: true,
        shell: true,
        web: false,
        library_item_ids: Vec::new(),
    };
    AgentProfile {
        id: id.clone(),
        project_id: None,
        name: format!("Replay {}", provider.as_str()),
        role: "Engineer".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort: None,
            system_prompt: String::new(),
            main_prompt: "Replay the recording.".to_owned(),
            tools,
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::new(120).unwrap_or(NonZeroU32::MIN),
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

#[cfg(unix)]
#[tokio::test]
async fn every_harness_runs_its_recorded_stream_through_the_daemon_and_replays_it_durably()
-> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let (data, bin, ws) = (
        tmp.path().join("data"),
        tmp.path().join("bin"),
        tmp.path().join("ws"),
    );
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fake = fixtures().join("fake-cli-provider.mjs").canonicalize()?;
    let registry = DefaultHarnessRegistry::default();
    let daemon = boot(&data, &bin).await?;
    let ws_in = GitSnapshot {
        repo_root: ws.clone(),
        commit_sha: String::new(),
        hidden_ref: String::new(),
        diff_asset: None,
        folder_heads: None,
    };
    let mut nodes = vec![node(
        "ws_in",
        NodeKind::Input {
            value: FlowValue::Workspace(ws_in),
        },
    )];
    let (mut edges, mut expected) = (Vec::new(), Vec::new());
    for harness in registry.all() {
        let id = harness.harness_id();
        let case = fixtures()
            .join("recordings")
            .join(id.as_str())
            .canonicalize()?
            .join("usage");
        let shim = bin.join(harness.binary_name());
        let script = format!(
            "#!/bin/sh\nexec node '{}' --provider {} --replay '{}' \"$@\"\n",
            fake.display(),
            harness.binary_name(),
            case.display()
        );
        std::fs::write(&shim, script)?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        let descriptor =
            (daemon.state().harness_registry.descriptor(&id)).ok_or("no descriptor")?;
        // A CLI whose descriptor lists no model lists them at run time: any id names one.
        let model = (descriptor.default_model.clone())
            .or_else(|| descriptor.models.first().map(|m| m.id.clone()))
            .unwrap_or_else(|| "recorded-model".to_owned());
        let agent_id = AgentId::new(format!("agt_replay_{}", id.as_str().to_lowercase()));
        let profile = agent(&agent_id, id.clone(), model);
        flow_daemon::agent_configs::persist_global_agent_profile_file_first(
            &daemon.state().db,
            &data,
            &profile,
            daemon.state().harness_registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|err| format!("{err:?}"))?;
        let node_id = format!("replay_{}", id.as_str().to_lowercase());
        let kind = NodeKind::Agent {
            agent_id: Some(agent_id),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        nodes.push(node(&node_id, kind));
        edges.push(FlowEdge {
            id: format!("e_{node_id}"),
            source_node: NodeId::from("ws_in"),
            source_port: PortId::from(ports::INPUT_OUT),
            target_node: NodeId::from(node_id.as_str()),
            target_port: PortId::from(ports::HARNESS_IN_WORKSPACE),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
        let expect: Value = serde_json::from_str(&std::fs::read_to_string(
            case.with_extension("expect.json"),
        )?)?;
        let stdout = std::fs::read_to_string(case.with_extension("stdout"))?;
        expected.push((node_id, expect, stdout));
    }
    let flow = FlowGraph {
        id: FlowId::from("flw_replay"),
        name: "Recorded replay".to_owned(),
        description: String::new(),
        nodes,
        edges,
        ui_meta: None,
    };
    let (st, body) = send(
        &daemon,
        Method::PUT,
        "/api/flows/flw_replay",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = send(&daemon, Method::POST, "/api/flows/flw_replay/runs", None).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let run_id = serde_json::from_value::<StartRunResponse>(body)?.run_id;

    let live = run_events(&daemon, run_id.as_str()).await?;
    let (st, body) = send(&daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
    assert_eq!(st, StatusCode::OK);
    let details: RunDetailsResponse = serde_json::from_value(body)?;
    assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:#?}");
    for (node_id, expect, stdout) in &expected {
        let snap = (details.nodes.iter())
            .find(|n| n.node_id.as_str() == node_id)
            .ok_or("no node")?;
        assert_eq!(snap.quota_status, QuotaStatus::Healthy, "{node_id}");
        for (field, got) in [
            ("input_tokens", snap.token_usage.input_tokens),
            ("output_tokens", snap.token_usage.output_tokens),
        ] {
            if let Some(want) = expect[field].as_u64() {
                assert_eq!(got, want, "{node_id} {field}");
            }
        }
        let logged: String = (live.iter())
            .filter_map(|e| match &e.payload {
                EventPayload::Run(RunEvent::NodeLogChunk {
                    node_id: n,
                    stream: LogStream::Stdout,
                    text,
                    ..
                }) if n.as_str() == node_id => Some(text.as_str()),
                EventPayload::Run(_) | EventPayload::Session(_) => None,
            })
            .collect();
        assert_eq!(
            &logged, stdout,
            "{node_id}: the logged stdout is not what the CLI printed"
        );
    }
    // Durable replay: the same events, in the same order, from the store, then after a restart.
    assert_eq!(run_events(&daemon, run_id.as_str()).await?, live);
    daemon.shutdown().await;
    let restarted = boot(&data, &bin).await?;
    assert_eq!(run_events(&restarted, run_id.as_str()).await?, live);
    restarted.shutdown().await;
    Ok(())
}
