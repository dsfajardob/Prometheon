#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Triggers over a daemon with hand-written-turn launches (no CLI runs): schedule slots fire,
//! queue behind a session still going and are logged when missed; a daily ceiling holds; a
//! caller's key and a dropped file fire once, also across a restart and through the CLI; a
//! launch whose checks fail waits in Needs you.

use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, TriggerConfig, now_utc_ms};
use flow_daemon::{
    DaemonConfig, RunningDaemon, start_daemon_with_detector, triggers_service::tick,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoClis;

#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

async fn call(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let bytes = to_bytes(d.router().oneshot(req).await?.into_body(), 4 << 20).await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(config, Arc::new(NoClis)).await?)
}

/// A trigger of `project` with this kind, ceiling and overlap; `flow` launches a flow.
async fn trigger(
    d: &RunningDaemon,
    project: &Value,
    kind: Value,
    ceiling: u32,
    flow: Option<&str>,
) -> TestResult<TriggerConfig> {
    let turn = json!({"title": "x", "round": 1, "requires": "", "output_spec": {"requirement": "Optional",
        "expected_kind": null, "description": ""}, "human_gate": false, "loop_label": null, "agent_names": []});
    let turns = if flow.is_some() {
        json!([])
    } else {
        json!([turn])
    };
    let body = json!({"name": "T", "enabled": true, "kind": kind, "daily_ceiling": ceiling, "overlap": "queue",
        "launch": {"project_id": null, "project_name": null, "flow_id": flow, "title": "Run {time} {file.name}",
            "brief": "{call}", "yolo_enabled": false, "turns": turns}});
    let uri = format!(
        "/api/projects/{}/triggers",
        project["id"].as_str().unwrap_or_default()
    );
    Ok(serde_json::from_value(
        call(d, Method::POST, &uri, body).await?,
    )?)
}

/// The trigger's runs, oldest first, as `(outcome, session id)`.
async fn runs(d: &RunningDaemon, t: &TriggerConfig) -> TestResult<Vec<(String, String)>> {
    let all = call(
        d,
        Method::GET,
        &format!("/api/triggers/{}/runs?limit=30", t.id),
        Value::Null,
    )
    .await?;
    let pick = |r: &Value| {
        (
            r["outcome"].as_str().unwrap_or("").to_owned(),
            r["session_id"].as_str().unwrap_or("").to_owned(),
        )
    };
    Ok(all
        .as_array()
        .map(|a| a.iter().rev().map(pick).collect())
        .unwrap_or_default())
}

#[tokio::test]
async fn schedules_fire_queue_log_missed_starts_and_hold_at_the_ceiling() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    let every_minute = json!({"kind": "schedule", "schedule": {"every": "interval", "minutes": 1}});
    let t = trigger(&d, &project, every_minute, 3, None).await?;
    let at = |minutes: i64, s: i64| t.updated_at_utc_ms + minutes * 60_000 + s * 1000;
    // (now, outcomes so far): a slot starts, the next queues behind it, a third is skipped.
    for (now, want) in [
        (at(1, 1), vec!["started"]),
        (at(2, 1), vec!["started", "queued"]),
        (at(3, 1), vec!["started", "queued", "skipped_overlap"]),
    ] {
        tick(d.state(), now).await;
        let got = runs(&d, &t).await?;
        assert_eq!(
            got.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
            want,
            "{now}"
        );
    }
    // The first session ends: the queued firing starts.
    let first = runs(&d, &t).await?[0].1.clone();
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{first}/cancel"),
        json!({}),
    )
    .await?;
    tick(d.state(), at(3, 2)).await;
    let second = runs(&d, &t).await?[1].clone();
    assert_eq!(second.0, "started");
    let session = call(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", second.1),
        Value::Null,
    )
    .await?;
    assert_eq!(session["trigger_attribution"]["trigger_id"], t.id.as_str());
    // A third start reaches the ceiling of three; the slots after it are held.
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", second.1),
        json!({}),
    )
    .await?;
    tick(d.state(), at(4, 1)).await;
    let third = runs(&d, &t).await?[3].1.clone();
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{third}/cancel"),
        json!({}),
    )
    .await?;
    tick(d.state(), at(5, 1)).await;
    assert_eq!(runs(&d, &t).await?[4].0, "blocked_ceiling");
    // Twenty minutes on: the slots older than the grace are logged as missed, not started.
    tick(d.state(), at(20, 0)).await;
    let all = call(
        &d,
        Method::GET,
        &format!("/api/triggers/{}/runs?limit=30", t.id),
        Value::Null,
    )
    .await?;
    let missed = all.as_array().map_or(0, |a| {
        a.iter()
            .filter(|r| {
                r["detail"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Missed"))
            })
            .count()
    });
    assert_eq!(missed, 12, "slots 6 to 17 missed");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn calls_and_files_fire_once_across_restarts_and_blocked_launches_need_you() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    // A caller's key: the call, its retry and the CLI with the same key start one session.
    let local = trigger(&d, &project, json!({"kind": "local_call"}), 5, None).await?;
    let uri = format!("/api/triggers/{}/run", local.id);
    let first = call(
        &d,
        Method::POST,
        &uri,
        json!({"idempotency_key": "k1", "input": "hi"}),
    )
    .await?;
    let again = call(&d, Method::POST, &uri, json!({"idempotency_key": "k1"})).await?;
    let (id, dir) = (local.id.to_string(), data.path().to_path_buf());
    let cli = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
            .env_remove("FLOW_DATA_DIR")
            .args(["trigger-run", &id, "--key", "k1", "--data-dir"])
            .arg(dir)
            .output()
    })
    .await??;
    let printed: Value = serde_json::from_slice(&cli.stdout)?;
    assert_eq!(
        (
            first["outcome"].as_str(),
            &again["session_id"],
            &printed["session_id"]
        ),
        (Some("started"), &first["session_id"], &first["session_id"])
    );
    assert_eq!(runs(&d, &local).await?.len(), 1);
    // A launch of a missing flow fails its checks and waits in Needs you.
    let blocked = trigger(
        &d,
        &project,
        json!({"kind": "local_call"}),
        5,
        Some("flw_missing"),
    )
    .await?;
    let held = call(
        &d,
        Method::POST,
        &format!("/api/triggers/{}/run", blocked.id),
        json!({}),
    )
    .await?;
    assert_eq!(held["outcome"], "blocked_preflight");
    let attention = call(&d, Method::GET, "/api/attention", Value::Null).await?;
    let needs_you = attention
        .as_array()
        .is_some_and(|a| a.iter().any(|i| i["kind"] == "BlockedTrigger"));
    assert!(needs_you, "{attention}");
    // A file there before the trigger is left alone; one dropped after fires once settled.
    std::fs::create_dir_all(ws.path().join("inbox"))?;
    std::fs::write(ws.path().join("inbox/old.txt"), "old")?;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let watch = trigger(
        &d,
        &project,
        json!({"kind": "file_watch", "folder": "inbox"}),
        5,
        None,
    )
    .await?;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    std::fs::write(ws.path().join("inbox/new.txt"), "new")?;
    let now = now_utc_ms() + 60_000;
    for s in [0, 6_000] {
        tick(d.state(), now + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 1);
    d.shutdown().await;
    // After a restart the same file, by its content, does not fire again.
    let d = boot(data.path()).await?;
    let now = now_utc_ms() + 120_000;
    for s in [0, 6_000] {
        tick(d.state(), now + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 1);
    d.shutdown().await;
    Ok(())
}
