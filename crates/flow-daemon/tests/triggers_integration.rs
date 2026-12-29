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
//! launch whose checks fail waits in Needs you until the trigger is turned off; a file held by
//! the ceiling starts the next day; only this computer runs a trigger; the emergency stop's
//! hold outlives a restart; a session becomes a trigger without what was its own. The daemon
//! reads a test clock at local noon (no summer time), so no test depends on the computer's day;
//! one pins it at 23:59:30 and one at the start of summer time.

mod support;

use std::{net::SocketAddr, path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, HarnessDetection, TriggerConfig, TriggerRunOutcome, WorkspacePaths,
    now_utc_ms,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, acquire_dir_lock, start_daemon_with_clock,
    triggers_service::{TestClock, fire, tick},
};
use flow_engine::{TriggerRenderContext, ZoneOffsets};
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

/// A request from this computer (the router is called directly, so the test says so).
async fn call(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let loopback = SocketAddr::from(([127, 0, 0, 1], 50_000));
    Ok(send(d, Some(loopback), method, uri, body).await?.1)
}

/// A request from `peer`; `None` is a request no socket carried.
async fn send(
    d: &RunningDaemon,
    peer: Option<SocketAddr>,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = match peer {
        Some(peer) => d.router().layer(MockConnectInfo(peer)).oneshot(req).await?,
        None => d.router().oneshot(req).await?,
    };
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn new_project(d: &RunningDaemon, root: &Path) -> TestResult<Value> {
    let body = json!({"name": "P", "description": "", "root_path": root});
    call(d, Method::POST, "/api/projects", body).await
}

/// Whether Needs you lists a held trigger.
async fn trigger_needs_you(d: &RunningDaemon) -> TestResult<bool> {
    let attention = call(d, Method::GET, "/api/attention", Value::Null).await?;
    Ok(attention["items"]
        .as_array()
        .is_some_and(|a| a.iter().any(|i| i["kind"] == "BlockedTrigger")))
}

const DAY: i64 = 86_400_000;

/// The computer's time in a fixed offset that makes it local noon, far from midnight and from
/// any change of summer time.
fn noon_clock() -> TestClock {
    let now = now_utc_ms();
    let minutes = (DAY / 2 - now.rem_euclid(DAY)).div_euclid(60_000);
    TestClock::new(now, ZoneOffsets::Fixed(i32::try_from(minutes).unwrap_or(0)))
}

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    boot_at(data, noon_clock()).await
}

async fn boot_at(data: &Path, clock: TestClock) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let config = support::accepted(config);
    Ok(start_daemon_with_clock(config, Arc::new(NoClis), Arc::new(clock)).await?)
}

/// The time the daemon's triggers read.
fn clock_now(d: &RunningDaemon) -> i64 {
    d.state().triggers.now_utc_ms()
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
        .map_or_default(|a| a.iter().rev().map(pick).collect()))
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
    assert!(trigger_needs_you(&d).await?);
    // Turned off, it asks nothing of the person any more.
    let mut off = serde_json::to_value(&blocked)?;
    off["enabled"] = json!(false);
    let blocked_put = format!("/api/triggers/{}", blocked.id);
    assert_eq!(
        call(&d, Method::PUT, &blocked_put, off).await?["enabled"],
        false
    );
    assert!(!trigger_needs_you(&d).await?);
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
    let now = clock_now(&d) + 60_000;
    for s in [0, 6_000] {
        tick(d.state(), now + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 2);
    d.shutdown().await;
    // After a restart the same file, by its content, does not fire again.
    let d = boot(data.path()).await?;
    let now = clock_now(&d) + 120_000;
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
        assert!(!session.is_empty(), "{first}");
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
        let (status, body) = send(
            &d,
            Some(SocketAddr::from(([127, 0, 0, 1], 50_000))),
            Method::POST,
            &format!("/api/sessions/{session}/cancel"),
            json!({}),
        )
        .await?;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        // The cancel ends the session asynchronously: tick until the queued launch moves on,
        // bounded, so a slow cancel never reads as a launch that stayed queued.
        let mut run = Value::Null;
        for _ in 0..100 {
            tick(d.state(), clock_now(&d)).await;
            let all = call(
                &d,
                Method::GET,
                &format!("/api/triggers/{}/runs", local.id),
                Value::Null,
            )
            .await?;
            run = (all.as_array().into_iter().flatten())
                .find(|r| r["idempotency_key"] == format!("call:key:{key}"))
                .cloned()
                .unwrap_or_default();
            if run["outcome"] != "queued" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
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
            let (status, body) = send(
                &d,
                Some(SocketAddr::from(([127, 0, 0, 1], 50_000))),
                Method::POST,
                &format!("/api/sessions/{sid}/cancel"),
                json!({}),
            )
            .await?;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        } else if want == "blocked_preflight" {
            let attention = call(&d, Method::GET, "/api/attention", Value::Null).await?;
            let needs_you = attention["items"]
                .as_array()
                .is_some_and(|a| a.iter().any(|i| i["kind"] == "BlockedTrigger"));
            assert!(needs_you, "{attention}");
        }
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn only_this_computer_runs_or_dry_runs_a_trigger() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let local = trigger(&d, &project, json!({"kind": "local_call"}), 5, None).await?;
    let (lan, here) = (
        SocketAddr::from(([10, 0, 0, 7], 50_000)),
        SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], 50_000)),
    );
    for route in ["dry-run", "run"] {
        let uri = format!("/api/triggers/{}/{route}", local.id);
        for (peer, want) in [
            (None, StatusCode::FORBIDDEN),
            (Some(lan), StatusCode::FORBIDDEN),
            (Some(here), StatusCode::OK),
        ] {
            let (status, body) = send(&d, peer, Method::POST, &uri, json!({})).await?;
            assert_eq!(status, want, "{route} from {peer:?}: {body}");
        }
    }
    assert_eq!(
        runs(&d, &local).await?.len(),
        1,
        "only the call from here fired"
    );
    d.shutdown().await;
    Ok(())
}

/// A start asked for before the disclaimer is accepted answers the refusal and writes no
/// firing: the same key starts the session once the person accepts.
#[tokio::test]
async fn start_now_without_acceptance_is_refused_and_records_no_firing() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let local = trigger(&d, &project, json!({"kind": "local_call"}), 5, None).await?;
    std::fs::write(data.path().join("settings.json"), "{}")?;
    let here = SocketAddr::from(([127, 0, 0, 1], 50_000));
    let uri = format!("/api/triggers/{}/run", local.id);
    let (status, body) = send(
        &d,
        Some(here),
        Method::POST,
        &uri,
        json!({"idempotency_key": "k1"}),
    )
    .await?;
    assert_eq!(
        (status, &body["fields"][0]["code"]),
        (StatusCode::CONFLICT, &json!("DISCLAIMER_REQUIRED")),
        "{body}"
    );
    assert!(
        runs(&d, &local).await?.is_empty(),
        "a refused start wrote a firing"
    );
    let shipped: Value =
        serde_json::from_str(include_str!("../../../definitions/disclaimer.json"))?;
    let accept = json!({"text_version": shipped["text_version"]});
    call(&d, Method::POST, "/api/disclaimer/accept", accept).await?;
    let fired = call(&d, Method::POST, &uri, json!({"idempotency_key": "k1"})).await?;
    assert_eq!(fired["outcome"], "started", "{fired}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_emergency_stop_holds_triggers_across_a_restart_until_they_are_turned_on() -> TestResult
{
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let local = trigger(&d, &project, json!({"kind": "local_call"}), 9, None).await?;
    let every_minute = json!({"kind": "schedule", "schedule": {"every": "interval", "minutes": 1}});
    let timed = trigger(&d, &project, every_minute, 9, None).await?;
    call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    d.shutdown().await;

    let d = boot(data.path()).await?;
    let uri = format!("/api/triggers/{}/run", local.id);
    let (status, _) = send(
        &d,
        Some(([127, 0, 0, 1], 1).into()),
        Method::POST,
        &uri,
        json!({}),
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT);
    tick(d.state(), timed.updated_at_utc_ms + 61_000).await;
    assert!(
        runs(&d, &timed).await?.is_empty(),
        "no schedule fires while held"
    );
    let banner = call(&d, Method::GET, "/api/recovery/banner", Value::Null).await?;
    assert_eq!(banner["triggers_suspended"], true, "{banner}");

    call(
        &d,
        Method::POST,
        "/api/emergency-stop/resume-triggers",
        json!({}),
    )
    .await?;
    d.shutdown().await;
    // Turned on again, they stay on after the next restart.
    let d = boot(data.path()).await?;
    assert_eq!(
        call(&d, Method::POST, &uri, json!({})).await?["outcome"],
        "started"
    );
    tick(d.state(), timed.updated_at_utc_ms + 61_000).await;
    assert_eq!(runs(&d, &timed).await?.len(), 1);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_file_held_by_the_ceiling_is_logged_once_a_day_and_starts_the_next_day() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    std::fs::create_dir_all(ws.path().join("inbox"))?;
    let watch = json!({"kind": "file_watch", "folder": "inbox"});
    let t = trigger(&d, &project, watch, 1, None).await?;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    std::fs::write(ws.path().join("inbox/a.txt"), "a")?;
    std::fs::write(ws.path().join("inbox/b.txt"), "b")?;
    // Local noon tomorrow, as the daemon's clock reckons local time.
    let (day, now) = (DAY, clock_now(&d));
    let offset = i64::from(d.state().triggers.clock().utc_offset_minutes(now).await) * 60_000;
    let noon = ((now + offset).div_euclid(day) + 1) * day + day / 2 - offset;
    // One file starts; the other is held by the ceiling of one, retried, and logged once.
    for s in [0, 6, 70, 140] {
        tick(d.state(), noon + s * 1000).await;
    }
    let today = runs(&d, &t).await?;
    let outcomes: Vec<&str> = today.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(outcomes, ["started", "blocked_ceiling"]);
    assert!(trigger_needs_you(&d).await?);
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", today[0].1),
        json!({}),
    )
    .await?;
    // The next day the held file starts, and the start clears Needs you.
    tick(d.state(), noon + day).await;
    let next = runs(&d, &t).await?;
    let outcomes: Vec<&str> = next.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(outcomes, ["started", "blocked_ceiling", "started"]);
    assert!(!trigger_needs_you(&d).await?);
    // Both files fired: neither starts again.
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", next[2].1),
        json!({}),
    )
    .await?;
    tick(d.state(), noon + 2 * day).await;
    assert_eq!(runs(&d, &t).await?.len(), 3);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_session_becomes_a_trigger_without_its_branches_or_stored_files() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let turn = json!({"title": "x", "round": 1, "requires": "", "output_spec": {"requirement": "Optional",
        "expected_kind": null, "description": ""}, "human_gate": false, "loop_label": null, "agent_names": []});
    let launch = json!({"project_id": project["id"], "project_name": null, "title": "By hand", "brief": "b",
        "yolo_enabled": false, "turns": [turn]});
    let session = call(&d, Method::POST, "/api/sessions", launch).await?;
    let sid = session["id"].as_str().unwrap_or_default().to_owned();
    let uri = format!("/api/sessions/{sid}/to-trigger");
    let ask = json!({"kind": {"kind": "local_call"}, "daily_ceiling": 1});
    // A session of hand-written turns repeats them.
    let made: TriggerConfig =
        serde_json::from_value(call(&d, Method::POST, &uri, ask.clone()).await?)?;
    assert_eq!((made.enabled, made.launch.turns.len()), (false, 1));
    assert_eq!(made.launch.turns[0].title, "x");

    // The same session as a flow launch with a stored file, a file given as content and a
    // folder on its own session branch.
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_t", "name": "T", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [], "inputs": [], "loops": [], "agents": [], "connections": []});
    let hash = "a".repeat(64);
    let snapshot = json!({"flow": flow, "skipped_step_ids": [], "max_rounds": 3, "launched_at_utc_ms": 1,
        "attachments": [
            {"name": "mock.png", "path": format!("/api/assets/{hash}"), "kind": "Image", "hash": hash},
            {"name": "note.txt", "path": "aGVsbG8=", "kind": "Text"}]});
    let store = d.state().workspaces.open(ws.path()).await?;
    sqlx::query(
        "UPDATE sessions SET session_json = json_set(session_json, '$.flow_id', 'flw_t'),
             launch_snapshot_json = ?1 WHERE id = ?2",
    )
    .bind(snapshot.to_string())
    .bind(&sid)
    .execute(store.db().pool())
    .await?;
    sqlx::query(
        "INSERT INTO session_folders (session_id, folder_id, target_branch, session_branch)
         VALUES (?1, 'fld_a', 'main', 'prometheon/session-old')",
    )
    .bind(&sid)
    .execute(store.db().pool())
    .await?;
    let made: TriggerConfig = serde_json::from_value(call(&d, Method::POST, &uri, ask).await?)?;
    let launch = &made.launch;
    assert_eq!(
        launch.flow_id.as_ref().map(flow_contracts::FlowId::as_str),
        Some("flw_t")
    );
    assert!(launch.turns.is_empty());
    assert_eq!(launch.max_rounds.map(std::num::NonZero::get), Some(3));
    let files: Vec<&str> = (launch.attachments.iter().flatten())
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(
        files,
        ["note.txt"],
        "a stored file cannot be read as content"
    );
    let bindings = launch.folder_bindings.clone().unwrap_or_default();
    let added = bindings.iter().find(|b| b.folder_id == "fld_a");
    assert_eq!(added.and_then(|b| b.target_branch.as_deref()), Some("main"));
    assert!(
        bindings.iter().all(|b| b.session_branch.is_none()),
        "{bindings:?}"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_daily_ceiling_turns_at_the_clocks_local_midnight() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    // 2026-07-15 23:59:30 at UTC+2, whatever the computer's own time and zone.
    let late = 20_649 * DAY + ((21 * 60 + 59) * 60 + 30) * 1000;
    let d = boot_at(data.path(), TestClock::new(late, ZoneOffsets::Fixed(120))).await?;
    let project = new_project(&d, ws.path()).await?;
    let local = trigger(&d, &project, json!({"kind": "local_call"}), 1, None).await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let ctx = TriggerRenderContext::default();
    // A ceiling of one: the second call before midnight is held, the one after it is not (it
    // queues behind the first session, still going).
    let mut outcomes = Vec::new();
    for (key, at) in [("a", late), ("b", late + 10_000), ("c", late + 40_000)] {
        let fired = fire(
            d.state(),
            &store,
            &local,
            format!("call:key:{key}"),
            &ctx,
            at,
        )
        .await?;
        outcomes.push(fired.map(|r| r.outcome));
    }
    let want = [
        TriggerRunOutcome::Started,
        TriggerRunOutcome::BlockedCeiling,
        TriggerRunOutcome::Queued,
    ];
    assert_eq!(outcomes, want.map(Some));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_daily_start_in_the_hour_summer_time_skips_fires_once_at_the_change() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    // 2027-03-28 01:00 UTC: 02:00 local at UTC+1 becomes 03:00 at UTC+2.
    let change = 20_905 * DAY + 3_600_000;
    let zone = ZoneOffsets::Change {
        before_minutes: 60,
        after_minutes: 120,
        at_utc_ms: change,
    };
    let d = boot_at(data.path(), TestClock::new(change - 3 * 3_600_000, zone)).await?;
    let project = new_project(&d, ws.path()).await?;
    let daily = json!({"kind": "schedule", "schedule": {"every": "daily", "at_local": "02:30"}});
    let t = trigger(&d, &project, daily, 5, None).await?;
    // (now, runs so far): not before the change, once at it, not again in the hour after.
    for (now, want) in [
        (change - 1_000, 0),
        (change + 1_000, 1),
        (change + 3_600_000, 1),
    ] {
        tick(d.state(), now).await;
        let got = runs(&d, &t).await?;
        assert_eq!(got.len(), want, "{now}: {got:?}");
    }
    assert_eq!(runs(&d, &t).await?[0].0, "started");
    d.shutdown().await;
    Ok(())
}

/// Whether a second daemon could write to the workspace at `root` now: it takes the folder
/// lock, then lets go of it.
fn lock_free(root: &Path) -> bool {
    acquire_dir_lock(&WorkspacePaths::of(root).root).is_ok()
}

/// Ticks at `now`, `now + 1`, … until the folder lock of `root` is free, for 30 s at most.
async fn tick_until_lock_free(d: &RunningDaemon, root: &Path, now: i64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    for step in 0_i64.. {
        tick(d.state(), now + step).await;
        if lock_free(root) || std::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    lock_free(root)
}

const HOUR: i64 = 3_600_000;

/// WORK-08: while nothing is due the tick reads each known workspace outside the store cache:
/// a workspace with an enabled trigger not due and one with none keep no store open and no
/// folder lock, so a second daemon could write to either.
#[tokio::test]
async fn a_tick_with_nothing_due_keeps_no_store_and_no_folder_lock() -> TestResult {
    let (data, with, without) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, with.path()).await?;
    new_project(&d, without.path()).await?;
    let hourly = json!({"kind": "schedule", "schedule": {"every": "interval", "minutes": 60}});
    let t = trigger(&d, &project, hourly, 9, None).await?;
    // The routes that made them opened both for writing: a restart would have none open.
    for ws in [&with, &without] {
        d.state().workspaces.evict(ws.path()).await;
    }
    for s in 1..=5 {
        tick(d.state(), t.updated_at_utc_ms + s * 1000).await;
    }
    assert!(d.state().workspaces.open_stores_snapshot().await.is_empty());
    for ws in [&with, &without] {
        assert!(lock_free(ws.path()), "{}", ws.path().display());
    }
    d.shutdown().await;
    Ok(())
}

/// WORK-08: a due trigger opens the store for writing to record its firing and lets go of it
/// once nothing holds it; while a run still holds the store the lock stays taken, and the
/// next tick lets go of it after the run does.
#[tokio::test]
async fn a_due_trigger_writes_under_the_lock_and_lets_go_once_nothing_holds_the_store() -> TestResult
{
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let hourly = json!({"kind": "schedule", "schedule": {"every": "interval", "minutes": 60}});
    let t = trigger(&d, &project, hourly, 9, None).await?;
    d.state().workspaces.evict(ws.path()).await;
    let slot = |n: i64| t.updated_at_utc_ms + n * HOUR + 1000;
    // (held by a run, outcome recorded): the second slot queues behind the first session.
    for (n, held, want) in [(1, false, "started"), (2, true, "queued")] {
        let run = if held {
            let id = flow_contracts::RunId::from("run-work08");
            Some(d.state().workspaces.open_for_run(ws.path(), id).await?)
        } else {
            None
        };
        tick(d.state(), slot(n)).await;
        let got = runs(&d, &t).await?;
        assert_eq!(got.last().map(|r| r.0.as_str()), Some(want), "{got:?}");
        if held {
            assert!(!lock_free(ws.path()), "the run's store keeps its lock");
        }
        drop(run);
        assert!(tick_until_lock_free(&d, ws.path(), slot(n) + 1).await);
    }
    d.shutdown().await;
    Ok(())
}

/// WORK-08: a workspace with no enabled trigger is read once and then skipped for a minute,
/// read again after it, and at once after a trigger there is turned on through its route,
/// whose due slot then fires. Each read marks it quiet until a minute after that tick.
#[tokio::test]
async fn a_workspace_with_no_enabled_trigger_is_skipped_for_a_minute_or_until_one_changes()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let id = flow_contracts::ProjectId::new(project["id"].as_str().unwrap_or_default());
    let hourly = json!({"kind": "schedule", "schedule": {"every": "interval", "minutes": 60}});
    let t = trigger(&d, &project, hourly, 9, None).await?;
    let mut body = serde_json::to_value(&t)?;
    body["enabled"] = json!(false);
    let put = format!("/api/triggers/{}", t.id);
    call(&d, Method::PUT, &put, body.clone()).await?;
    // Far past the daemon's own ticks, which then skip the workspace too.
    let at = clock_now(&d) + HOUR;
    // (tick at, quiet until after it): read, skipped, read again after the minute.
    for (now, until) in [(at, at), (at + 30_000, at), (at + 61_000, at + 61_000)] {
        tick(d.state(), now).await;
        assert_eq!(d.state().triggers.quiet_until(&id), Some(until + 60_000));
    }
    body["enabled"] = json!(true);
    let on: TriggerConfig = serde_json::from_value(call(&d, Method::PUT, &put, body).await?)?;
    assert_eq!(d.state().triggers.quiet_until(&id), None);
    // Its first slot is due long before the old mark would have run out.
    tick(d.state(), on.updated_at_utc_ms + HOUR + 1000).await;
    let fired: Vec<String> = runs(&d, &on).await?.into_iter().map(|r| r.0).collect();
    assert_eq!(fired, ["started"]);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn old_file_metadata_only_ctime_bump_does_not_fire_but_copied_file_does() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = new_project(&d, ws.path()).await?;
    let inbox = ws.path().join("inbox");
    std::fs::create_dir_all(&inbox)?;
    let old_path = inbox.join("old.txt");
    std::fs::write(&old_path, "old")?;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let watch = trigger(
        &d,
        &project,
        json!({"kind": "file_watch", "folder": "inbox"}),
        5,
        None,
    )
    .await?;
    // First tick records old.txt as preexisting without firing.
    let t0 = clock_now(&d) + 60_000;
    for s in [0, 6_000] {
        tick(d.state(), t0 + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 0);

    // Bump ctime only (chmod changes ctime, leaves mtime and size intact): must not fire.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    std::fs::set_permissions(&old_path, std::fs::Permissions::from_mode(0o640))?;
    let t1 = t0 + 20_000;
    for s in [0, 6_000] {
        tick(d.state(), t1 + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 0);

    // A newly created/copied file with an old mtime was never preexisting: still fires.
    let copied_path = inbox.join("copied.txt");
    std::fs::write(&copied_path, "copied")?;
    let an_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&copied_path)?
        .set_modified(an_hour_ago)?;
    let t2 = t1 + 20_000;
    for s in [0, 6_000] {
        tick(d.state(), t2 + s).await;
    }
    assert_eq!(runs(&d, &watch).await?.len(), 1);
    d.shutdown().await;
    Ok(())
}
