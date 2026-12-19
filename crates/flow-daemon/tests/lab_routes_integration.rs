#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The Prompt Lab's routes over a fake `claude`, never a real CLI: a closed gate on every route,
//! secret refusals naming the field, a start only from the current preflight and within limits,
//! a full run replayed over the WebSocket, marks beside a separately requested judge, and
//! Emergency Stop ending a lab paused on a hold.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, HarnessDetection, HarnessId, LabCellStatus, LabRunEvent,
    LabStopReason, LoginState, RunStatus, now_utc_ms,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::fallback::LimitWhy;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fake(PathBuf);

#[async_trait]
impl CliProviderDetector for Fake {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("2.1.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let resp = d
        .router()
        .oneshot(req.body(Body::from(body.to_string()))?)
        .await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Every event the experiment's socket sends, up to its close.
async fn progress(d: &RunningDaemon, path: &str) -> TestResult<Vec<LabRunEvent>> {
    let host = d.addr().to_string();
    let mut s = TcpStream::connect(d.addr()).await?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await?;
    let (mut head, mut byte) = (Vec::new(), [0_u8; 1]);
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).await?;
        head.push(byte[0]);
    }
    assert!(
        head.starts_with(b"HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&head)
    );
    let mut events = Vec::new();
    loop {
        let mut h = [0_u8; 2];
        tokio::time::timeout(Duration::from_secs(60), s.read_exact(&mut h)).await??;
        let len = match h[1] & 0x7f {
            126 => usize::from(s.read_u16().await?),
            127 => usize::try_from(s.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut payload = vec![0_u8; len];
        s.read_exact(&mut payload).await?;
        match h[0] & 0x0f {
            0x1 => events.push(serde_json::from_slice(&payload)?),
            0x8 => return Ok(events),
            _ => {}
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let sandbox = support::test_git_config().ok_or("git config")?;
    let mut cmd = std::process::Command::new("git");
    cmd.env("GIT_CONFIG_GLOBAL", sandbox)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.arg("-C").arg(dir).args(args).output()?;
    Ok(())
}

fn refusal(b: &Value) -> (&str, &str) {
    let code = b["plugin_refusal"]["code"].as_str().unwrap_or_default();
    (code, b["fields"][0]["code"].as_str().unwrap_or(code))
}

#[tokio::test]
async fn experiments_start_only_from_the_confirmed_preflight_behind_the_plugin_gate() -> TestResult
{
    let tmp = TempDir::new()?;
    let bin = tmp.path().join("claude");
    let fx = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let script = format!(
        "#!/bin/sh\nin=$(cat)\ncase \"$in\" in *SLOW*) sleep 30;; esac\n\
         printf '%s' \"$in\" | node '{}' --provider claude \"$@\"\n",
        fx.display()
    );
    std::fs::write(&bin, script)?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(Fake(bin))).await?;
    let pkg = tmp.path().join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let manifest = json!({"schema_version": 2, "plugin_id": "prompt-lab", "name": "Lab", "version": "1.0.0",
        "description": "Lab", "capabilities": [], "env_names": [], "settings_schema": [], "host_module": "prompt_lab"});
    std::fs::write(pkg.join("prometheon-plugin.json"), manifest.to_string())?;
    let source = json!({"kind": "local_folder", "path": pkg});
    let (_, shown) = call(&d, Method::POST, "/api/plugins/preview", source.clone()).await?;
    let install = json!({"source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"]});
    assert_eq!(
        call(&d, Method::POST, "/api/plugins/install", install)
            .await?
            .0,
        201
    );
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(ws.join("README.md"), "# mine\n")?;
    git(&ws, &["init", "-q"])?;
    git(&ws, &["add", "."])?;
    git(
        &ws,
        &[
            "-c",
            "user.name=u",
            "-c",
            "user.email=u@x",
            "commit",
            "-qm",
            "i",
        ],
    )?;
    let ws = std::fs::canonicalize(ws)?;
    let project = json!({"name": "p", "description": "", "root_path": ws});
    let (_, p) = call(&d, Method::POST, "/api/projects", project).await?;
    let tools =
        json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
    let agent = json!({"name": "Fixer", "role": "Engineer", "output_contract": {"kind": "any"},
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "system_prompt": "Be careful.", "main_prompt": "Fix it.", "tools": tools},
        "budgets": {"timeout_secs": 60}});
    let agent = call(&d, Method::POST, "/api/agents", agent).await?.1["id"].clone();
    let at = |path: &str| {
        format!(
            "/api/modules/prompt_lab{path}?project_id={}",
            p["id"].as_str().unwrap_or_default()
        )
    };
    let exp = |id: &str, case: &str, max_runs: u32| {
        json!({"experiment_id": id, "name": "N", "target": {"kind": "agent_main_prompt", "agent_id": agent},
            "variants": [], "cases": [{"case_id": "c0", "label": "L", "input": {"kind": "written", "text": case}}],
            "scoring": {"kind": "checks_only"}, "limits": {"max_runs": max_runs}, "created_at_utc_ms": 1})
    };
    let variant = |text: &str| json!({"variant_id": "v1", "label": "B", "text": text});
    let hash = |b: &Value| json!({"confirmed_preflight_hash": b["preflight_hash"]});
    let mark = json!({"cell": {"experiment_id": "lab_1", "case_id": "c0", "arm": {"kind": "baseline"}},
        "mark": "good", "marked_at_utc_ms": 1});

    // Closed gate: every route answers 404 plugin_not_enabled while the plugin is off here.
    let routes = [
        (
            Method::POST,
            "/experiments",
            exp("lab_1", "Fix the bug", 10),
        ),
        (Method::GET, "/experiments/lab_1", Value::Null),
        (Method::POST, "/experiments/lab_1/cases", Value::Null),
        (
            Method::POST,
            "/experiments/lab_1/variants",
            variant("Fix it fast."),
        ),
        (Method::POST, "/experiments/lab_1/preflight", Value::Null),
        (
            Method::POST,
            "/experiments/lab_1/start",
            json!({"confirmed_preflight_hash": "x"}),
        ),
        (Method::POST, "/experiments/lab_1/cancel", Value::Null),
        (Method::GET, "/experiments/lab_1/ws", Value::Null),
        (Method::PUT, "/experiments/lab_1/marks", mark.clone()),
        (
            Method::POST,
            "/experiments/lab_1/judge",
            json!({"judge_agent_id": agent}),
        ),
    ];
    for (m, path, body) in routes {
        let (s, b) = call(&d, m, &at(path), body).await?;
        assert_eq!((s, refusal(&b).0), (404, "plugin_not_enabled"), "{path}");
    }
    let on = json!({"scope": {"kind": "project", "workspace": ws}, "enabled": true});
    assert_eq!(
        call(&d, Method::PUT, "/api/plugins/prompt-lab/enablement", on)
            .await?
            .0,
        204
    );

    // Written texts pass the secret scan, a judge is never part of a create, and a start needs
    // the current preflight's hash and room within the limits.
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let mut judged = exp("lab_x", "One", 10);
    judged["scoring"] = json!({"kind": "blind_judge", "judge_agent_id": agent});
    let refused = [
        (
            "/experiments",
            exp("lab_x", key, 10),
            "cases[0].input.text",
            "forbidden_secret",
        ),
        ("/experiments", judged, "scoring", "judge_by_request"),
    ];
    for (path, body, field, code) in refused {
        let (s, b) = call(&d, Method::POST, &at(path), body).await?;
        assert_eq!(
            (s, b["fields"][0]["field"].as_str(), refusal(&b).1),
            (422, Some(field), code)
        );
    }
    assert_eq!(
        call(
            &d,
            Method::POST,
            &at("/experiments"),
            exp("lab_1", "Fix the bug", 10)
        )
        .await?
        .0,
        201
    );
    let (s, b) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_1/variants"),
        variant(key),
    )
    .await?;
    assert_eq!((s, b["fields"][0]["field"].as_str()), (422, Some("text")));
    let (_, before) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_1/preflight"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        call(
            &d,
            Method::POST,
            &at("/experiments/lab_1/variants"),
            variant("Fix it fast.")
        )
        .await?
        .0,
        200
    );
    let (s, b) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_1/start"),
        hash(&before),
    )
    .await?;
    assert_eq!((s, refusal(&b).1), (409, "preflight_changed"));
    call(
        &d,
        Method::POST,
        &at("/experiments"),
        exp("lab_big", "One", 1),
    )
    .await?;
    call(
        &d,
        Method::POST,
        &at("/experiments/lab_big/variants"),
        variant("Two"),
    )
    .await?;
    let (_, big) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_big/preflight"),
        Value::Null,
    )
    .await?;
    let (s, b) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_big/start"),
        hash(&big),
    )
    .await?;
    assert_eq!((s, refusal(&b).1), (422, "over_limit"));

    // A full fake run, replayed over the socket; a mark; then a judge asked for on its own, which
    // states its run count before it runs, and whose verdict sits beside the mark.
    let (_, pf) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_1/preflight"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (pf["runs"].as_array().map(Vec::len), &pf["judge_runs"]),
        (Some(2), &json!(0))
    );
    assert_eq!(
        call(&d, Method::POST, &at("/experiments/lab_1/start"), hash(&pf))
            .await?
            .0,
        202
    );
    let events = progress(&d, &at("/experiments/lab_1/ws")).await?;
    let finished = |e: Option<&LabRunEvent>| match e {
        Some(LabRunEvent::Finished {
            status, stopped, ..
        }) => Some((*status, stopped.clone())),
        Some(
            LabRunEvent::CellChanged { .. }
            | LabRunEvent::VerdictRecorded { .. }
            | LabRunEvent::Paused { .. },
        )
        | None => None,
    };
    assert_eq!(
        finished(events.last()),
        Some((RunStatus::Succeeded, None)),
        "{events:?}"
    );
    assert_eq!(
        call(
            &d,
            Method::PUT,
            &at("/experiments/lab_1/marks"),
            mark.clone()
        )
        .await?
        .0,
        200
    );
    let (s, pf) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_1/judge"),
        json!({"judge_agent_id": agent}),
    )
    .await?;
    assert_eq!((s, &pf["judge_runs"]), (200, &json!(1)), "{pf}");
    assert_eq!(
        call(&d, Method::POST, &at("/experiments/lab_1/start"), hash(&pf))
            .await?
            .0,
        202
    );
    progress(&d, &at("/experiments/lab_1/ws")).await?;
    let (_, view) = call(&d, Method::GET, &at("/experiments/lab_1"), Value::Null).await?;
    let ok = serde_json::to_value(LabCellStatus::Succeeded)?;
    assert!(
        view["cells"]
            .as_array()
            .is_some_and(|c| c.len() == 2 && c.iter().all(|c| c["status"] == ok)),
        "{view}"
    );
    assert_eq!(
        (&view["marks"], view["verdicts"].as_array().map(Vec::len)),
        (&json!([mark]), Some(1))
    );

    // Emergency Stop ends a lab paused on a hold, where no run is live to cut.
    let store = d.state().workspaces.open(&ws).await?;
    let (agent_id, claude) = (
        AgentId::new(agent.as_str().unwrap_or_default()),
        HarnessId::new("ClaudeCode"),
    );
    d.state()
        .limit_holds
        .record_hit(
            &store,
            &agent_id,
            &claude,
            LimitWhy::Outage,
            now_utc_ms(),
            None,
        )
        .await;
    call(
        &d,
        Method::POST,
        &at("/experiments"),
        exp("lab_2", "One", 10),
    )
    .await?;
    let (_, pf) = call(
        &d,
        Method::POST,
        &at("/experiments/lab_2/preflight"),
        Value::Null,
    )
    .await?;
    // Its one run ended on the held CLI, and nothing runs while it waits for the hold to clear.
    let trials = async || {
        store
            .db()
            .list_agent_trial_runs(&agent_id)
            .await
            .map(|t| t.len())
    };
    let before = trials().await?;
    assert_eq!(
        call(&d, Method::POST, &at("/experiments/lab_2/start"), hash(&pf))
            .await?
            .0,
        202
    );
    while trials().await? == before
        || !d
            .state()
            .run_manager
            .runs_outside_sessions()
            .await
            .is_empty()
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let stopped = Instant::now();
    call(&d, Method::POST, "/api/emergency-stop", Value::Null).await?;
    let events = progress(&d, &at("/experiments/lab_2/ws")).await?;
    assert!(stopped.elapsed() < Duration::from_secs(5));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, LabRunEvent::Paused { .. })),
        "{events:?}"
    );
    assert_eq!(
        finished(events.last()),
        Some((RunStatus::Cancelled, Some(LabStopReason::UserStopped)))
    );
    d.shutdown().await;
    Ok(())
}
