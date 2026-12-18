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
    DaemonConfig, RunningDaemon, start_daemon_with_detector,
    triggers_service::{fire, tick},
};
use flow_engine::TriggerRenderContext;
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
    // Twenty minutes on: slots 6 to 18 (two minutes old or more) are one missed record.
    tick(d.state(), at(20, 0)).await;
    let all = call(
        &d,
        Method::GET,
        &format!("/api/triggers/{}/runs?limit=30", t.id),
        Value::Null,
    )
    .await?;
    let missed: Vec<&Value> = (all.as_array().into_iter().flatten())
        .filter(|r| r["outcome"] == "missed")
        .collect();
    assert_eq!(missed.len(), 1, "one record per wake");
    let detail = missed[0]["detail"].as_str().unwrap_or_default();
    assert!(detail.starts_with("Missed 13 starts"), "{detail}");
    assert_eq!(
        missed[0]["fired_at_utc_ms"],
        at(18, 0),
        "stamped with its slots"
    );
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
    // A repeated key answers the first firing without checking the launch again.
    let blocked_uri = format!("/api/triggers/{}/run", blocked.id);
    let key = json!({"idempotency_key": "b1"});
    let once = call(&d, Method::POST, &blocked_uri, key.clone()).await?;
    assert_eq!(call(&d, Method::POST, &blocked_uri, key).await?, once);
    assert_eq!(runs(&d, &blocked).await?.len(), 2);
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
    // A copy keeps its old modified time (`cp -p`, Finder): it is still a new file.
    std::fs::write(ws.path().join("inbox/copied.txt"), "copied")?;
    let an_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let copied = std::fs::File::options()
        .write(true)
        .open(ws.path().join("inbox/copied.txt"))?;
    copied.set_modified(an_hour_ago)?;
    let now = now_utc_ms() + 60_000;
    for s in [0, 6_000] {
        tick(d.state(), now + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 2);
    d.shutdown().await;
    // After a restart the same file, by its content, does not fire again.
    let d = boot(data.path()).await?;
    let now = now_utc_ms() + 120_000;
    for s in [0, 6_000] {
        tick(d.state(), now + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 2);
    // After an emergency stop nothing fires, also a firing that got past the route's check.
    call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let ctx = TriggerRenderContext::default();
    let late = fire(d.state(), &store, &local, "call:key:late".into(), &ctx, now).await?;
    let refused = call(&d, Method::POST, &uri, json!({"idempotency_key": "k9"})).await?;
    assert_eq!((late, refused["status"].as_u64()), (None, Some(409)));
    assert_eq!(runs(&d, &local).await?.len(), 1);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn queued_launches_survive_a_restart_and_are_checked_again_before_they_start() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let mut d = boot(data.path()).await?;
    let project = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    let local = trigger(&d, &project, json!({"kind": "local_call"}), 9, None).await?;
    let uri = format!("/api/triggers/{}/run", local.id);
    let missing_flow = json!({"project_id": project["id"], "project_name": null, "flow_id": "flw_missing",
        "title": "t", "brief": "", "yolo_enabled": false, "turns": []});
    // (launch the queued run is left with, outcome once the session before it ends): the one
    // rendered when it queued (across a restart), one whose checks now fail, none.
    for (round, (stored, want)) in [
        (None, "started"),
        (Some(missing_flow), "blocked_preflight"),
        (Some(Value::Null), "failed"),
    ]
    .into_iter()
    .enumerate()
    {
        let first = call(
            &d,
            Method::POST,
            &uri,
            json!({"idempotency_key": format!("a{round}")}),
        )
        .await?;
        let session = first["session_id"].as_str().unwrap_or_default().to_owned();
        let key = format!("q{round}");
        let queued = call(
            &d,
            Method::POST,
            &uri,
            json!({"idempotency_key": key, "input": "second"}),
        )
        .await?;
        assert_eq!(queued["outcome"], "queued");
        match &stored {
            None => {
                d.shutdown().await;
                d = boot(data.path()).await?;
            }
            Some(launch) => {
                let raw = (!launch.is_null()).then(|| launch.to_string());
                let store = d.state().workspaces.open(ws.path()).await?;
                sqlx::query("UPDATE trigger_runs SET launch_json = ?1 WHERE idempotency_key = ?2")
                    .bind(raw)
                    .bind(format!("call:key:{key}"))
                    .execute(store.db().pool())
                    .await?;
            }
        }
        call(
            &d,
            Method::POST,
            &format!("/api/sessions/{session}/cancel"),
            json!({}),
        )
        .await?;
        tick(d.state(), now_utc_ms()).await;
        let all = call(
            &d,
            Method::GET,
            &format!("/api/triggers/{}/runs", local.id),
            Value::Null,
        )
        .await?;
        let run = (all.as_array().into_iter().flatten())
            .find(|r| r["idempotency_key"] == format!("call:key:{key}"));
        let run = run.cloned().unwrap_or_default();
        assert_eq!(run["outcome"], want, "{run}");
        if want == "started" {
            let sid = run["session_id"].as_str().unwrap_or_default();
            let started = call(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
            )
            .await?;
            assert_eq!(started["brief"], "second");
            call(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/cancel"),
                json!({}),
            )
            .await?;
        } else if want == "blocked_preflight" {
            let attention = call(&d, Method::GET, "/api/attention", Value::Null).await?;
            let needs_you = attention
                .as_array()
                .is_some_and(|a| a.iter().any(|i| i["kind"] == "BlockedTrigger"));
            assert!(needs_you, "{attention}");
        }
    }
    d.shutdown().await;
    Ok(())
}
