#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! PROJECTDASH-03: a finished session's numbers are kept (a pin's too, after it is removed);
//! the Dashboard filters by flow, splits a name by unit and flow version, keeps one scale per
//! tile and exports CSV; tiles are created, changed and removed.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{HomeStripResponse, ProjectDashboardResponse, SessionId};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(support::accepted(config)).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Vec<u8>, String)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let kind = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    Ok((
        status,
        to_bytes(resp.into_body(), 16 << 20).await?.to_vec(),
        kind,
    ))
}

async fn json_of(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, bytes, _) = send(d, method, uri, body).await?;
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert!(status.is_success(), "{uri}: {status} {value}");
    Ok(value)
}

#[tokio::test]
async fn the_dashboard_keeps_session_numbers_filters_splits_and_exports() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = json_of(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    let pid = project["id"].as_str().ok_or("no project id")?.to_owned();
    let session =
        json!({"project_id": pid, "title": "S", "brief": "b", "yolo_enabled": false, "turns": []});
    let session = json_of(&d, Method::POST, "/api/sessions", session).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);

    // A pin with a value in round 1; the session finishes, then the pin is removed.
    json_of(
        &d,
        Method::PUT,
        &format!("/api/sessions/{sid}/pins"),
        json!({"pin_name": "coverage", "pinned": true, "unit": "%"}),
    )
    .await?;
    // A pin with a built-in measure's name keeps its own number (it shares no key with it).
    json_of(
        &d,
        Method::PUT,
        &format!("/api/sessions/{sid}/pins"),
        json!({"pin_name": "tokens", "pinned": true}),
    )
    .await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    sqlx::query(
        "INSERT INTO dashboard_points (session_id, round, pin_name, value_json, value_kind, unit, flow_version_id, recorded_at_utc_ms)
         VALUES (?1, 1, 'coverage', '80', 'number', '%', NULL, 1),
                (?1, 1, 'tokens', '7', 'number', NULL, NULL, 1)",
    )
    .bind(sid.as_str())
    .execute(store.db().pool())
    .await?;
    let (status, body, _) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/finish"),
        Value::Null,
    )
    .await?;
    assert!(
        status.is_success(),
        "{status} {}",
        String::from_utf8_lossy(&body)
    );
    json_of(
        &d,
        Method::PUT,
        &format!("/api/sessions/{sid}/pins"),
        json!({"pin_name": "coverage", "pinned": false}),
    )
    .await?;
    let kept: Vec<(String, f64)> = sqlx::query_as(
        "SELECT name, value FROM session_measures WHERE session_id = ?1 ORDER BY name",
    )
    .bind(sid.as_str())
    .fetch_all(store.db().pool())
    .await?;
    assert!(
        kept.contains(&("coverage".to_owned(), 80.0)),
        "the removed pin's number is kept: {kept:?}"
    );
    assert!(kept.iter().any(|(n, _)| n == "succeeded"), "{kept:?}");
    let tokens: Vec<(i64, f64)> = sqlx::query_as(
        "SELECT from_pin, value FROM session_measures WHERE session_id = ?1 AND name = 'tokens' ORDER BY from_pin",
    )
    .bind(sid.as_str())
    .fetch_all(store.db().pool())
    .await?;
    assert_eq!(
        tokens,
        [(0, 0.0), (1, 7.0)],
        "the built-in tokens and the pin named tokens"
    );

    // Earlier sessions of two flows, in another unit and another flow version.
    let ended: i64 = sqlx::query_scalar(
        "SELECT ended_at_utc_ms FROM session_measures WHERE session_id = ?1 LIMIT 1",
    )
    .bind(sid.as_str())
    .fetch_one(store.db().pool())
    .await?;
    let rows = [
        ("ses_a", "%", "flw_a", "v1", 60.0),
        ("ses_b", "%", "flw_a", "v2", 90.0),
        ("ses_c", "lines", "flw_b", "v2", 1200.0),
    ];
    for (session, unit, flow, version, value) in rows {
        sqlx::query(
            "INSERT INTO session_measures (session_id, name, from_pin, value_kind, unit, flow_id, flow_version_id, trigger_id, value, ended_at_utc_ms)
             VALUES (?1, 'coverage', 1, 'number', ?2, ?3, ?4, NULL, ?5, ?6)",
        )
        .bind(session)
        .bind(unit)
        .bind(flow)
        .bind(version)
        .bind(value)
        .bind(ended - 86_400_000)
        .execute(store.db().pool())
        .await?;
    }

    // Tiles: created, changed, removed.
    let tiles = format!("/api/projects/{pid}/dashboard/tiles");
    let pin_tile = json_of(&d, Method::POST, &tiles, json!({"title": "Coverage", "source": {"kind": "pin", "pin_name": "coverage"}, "mode": "line"})).await?;
    let done = json_of(&d, Method::POST, &tiles, json!({"title": "Finished", "source": {"kind": "measure", "measure": "succeeded"}, "mode": "big_number"})).await?;
    let pin_id = pin_tile["id"].as_str().ok_or("no tile id")?;
    let done_id = done["id"].as_str().ok_or("no tile id")?;
    let changed = json_of(
        &d,
        Method::PATCH,
        &format!("{tiles}/{pin_id}"),
        json!({"mode": "table"}),
    )
    .await?;
    assert_eq!(changed["mode"], "table");
    assert_eq!(
        send(
            &d,
            Method::DELETE,
            &format!("{tiles}/{done_id}"),
            Value::Null
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(
            &d,
            Method::DELETE,
            &format!("{tiles}/{done_id}"),
            Value::Null
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );
    let refused = send(
        &d,
        Method::POST,
        &tiles,
        json!({"title": " ", "source": {"kind": "measure", "measure": "tokens"}, "mode": "bars"}),
    )
    .await?;
    assert_eq!(refused.0, StatusCode::UNPROCESSABLE_ENTITY);

    // One scale per tile, split by flow version; the other unit is named, not drawn.
    let dashboard: ProjectDashboardResponse = serde_json::from_value(
        json_of(
            &d,
            Method::GET,
            &format!("/api/projects/{pid}/dashboard"),
            Value::Null,
        )
        .await?,
    )?;
    let [view] = dashboard.tiles.as_slice() else {
        return Err("one tile expected".into());
    };
    assert_eq!(view.unit.as_deref(), Some("%"));
    let versions: Vec<_> = view
        .series
        .iter()
        .map(|s| s.flow_version_id.as_deref())
        .collect();
    assert_eq!(versions, [None, Some("v1"), Some("v2")]);
    assert_eq!(view.other_units, ["lines"]);
    assert!(
        view.series[0].points.iter().any(|p| p.value.is_none()),
        "a day with no session is a gap"
    );
    assert_eq!(
        dashboard
            .flows
            .iter()
            .map(|f| f.id.as_str())
            .collect::<Vec<_>>(),
        ["flw_a", "flw_b"]
    );

    let only_b: ProjectDashboardResponse = serde_json::from_value(
        json_of(
            &d,
            Method::GET,
            &format!("/api/projects/{pid}/dashboard?flow_id=flw_b"),
            Value::Null,
        )
        .await?,
    )?;
    assert_eq!(only_b.tiles[0].unit.as_deref(), Some("lines"));
    assert!(only_b.tiles[0].other_units.is_empty());

    let (status, csv, kind) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{pid}/dashboard/csv?flow_id=flw_a"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(kind.starts_with("text/csv"), "{kind}");
    let csv = String::from_utf8(csv)?;
    assert!(
        csv.starts_with("tile,series,unit,flow_version,bucket_start_utc_ms,value,sessions\r\n"),
        "{csv}"
    );
    assert!(
        csv.contains("Coverage,coverage,%,v2,") && !csv.contains("lines"),
        "{csv}"
    );

    let strip: HomeStripResponse = serde_json::from_value(
        json_of(&d, Method::GET, "/api/dashboard/home-strip", Value::Null).await?,
    )?;
    assert_eq!(strip.days.len(), 30);
    assert_eq!(strip.sessions, 1, "only sessions with a kept outcome count");
    assert_eq!(
        strip.tokens, 0,
        "a pin named tokens is not the runs' tokens"
    );

    // A Dashboard holds at most 24 tiles.
    let tiles = format!("/api/projects/{pid}/dashboard/tiles");
    let have = json_of(&d, Method::GET, &tiles, Value::Null).await?;
    let have = have.as_array().map_or(0, Vec::len);
    let tile =
        json!({"title": "T", "source": {"kind": "measure", "measure": "tokens"}, "mode": "line"});
    for _ in have..24 {
        json_of(&d, Method::POST, &tiles, tile.clone()).await?;
    }
    let (status, _, _) = send(&d, Method::POST, &tiles, tile).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    Ok(())
}
