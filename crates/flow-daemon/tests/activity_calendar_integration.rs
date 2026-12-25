#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! CALENDAR-02: the activity calendar's days add up the stored sessions, deliveries and run
//! tokens, and a day's drill-down lists exactly the sessions behind its numbers.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{ActivityCalendarResponse, ActivityDayDetail, now_utc_ms};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const DAY_MS: i64 = 86_400_000;

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(support::accepted(config)).await?)
}

async fn call(
    d: &RunningDaemon,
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
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, value) = call(d, method, uri, body).await?;
    assert!(status.is_success(), "{uri}: {status} {value}");
    Ok(value)
}

fn iso(at: i64) -> String {
    flow_engine::activity_calendar::day_iso(at.div_euclid(DAY_MS))
}

#[tokio::test]
async fn calendar_days_reconcile_with_their_drill_down() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = ok(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    let pid = project["id"].as_str().ok_or("no project id")?.to_owned();
    let mut ids = Vec::new();
    for title in ["Today", "Yesterday"] {
        let body = json!({"project_id": pid, "title": title, "brief": "b", "yolo_enabled": false, "turns": []});
        let s = ok(&d, Method::POST, "/api/sessions", body).await?;
        ids.push(s["id"].as_str().ok_or("no session id")?.to_owned());
    }
    // Midday of today and of yesterday (UTC), so the two dates are told apart.
    let today = now_utc_ms().div_euclid(DAY_MS) * DAY_MS + DAY_MS / 2;
    let (today, yesterday) = (today.min(now_utc_ms()), today - DAY_MS);
    let store = d.state().workspaces.open(ws.path()).await?;
    let pool = store.db().pool();
    let (s_today, s_yesterday) = (ids[0].as_str(), ids[1].as_str());
    for (sid, at) in [(s_today, today), (s_yesterday, yesterday)] {
        sqlx::query("UPDATE sessions SET created_at_utc_ms = ?2 WHERE id = ?1")
            .bind(sid)
            .bind(at)
            .execute(pool)
            .await?;
    }
    for (id, sid, at, input, output) in [
        ("inv_a", s_today, today, 100, 20),
        ("inv_b", s_today, today, 5, 5),
        ("inv_c", s_yesterday, yesterday, 300, 0),
    ] {
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, session_id, input_tokens, output_tokens)
             VALUES (?1, 'run_x', 'node_x', 'agent_x', ?2, ?3, ?4, ?5)",
        )
        .bind(id).bind(at).bind(sid).bind(input).bind(output)
        .execute(pool).await?;
    }
    sqlx::query("INSERT INTO deliveries (delivery_id, session_id, folder_id, delivered_at_utc_ms, record_json) VALUES ('dlv_1', ?1, NULL, ?2, ?3)")
        .bind(s_yesterday).bind(yesterday).bind(json!({"cards": ["card_1", "card_2", "card_3"]}).to_string())
        .execute(pool).await?;

    let cal: ActivityCalendarResponse = serde_json::from_value(
        ok(
            &d,
            Method::GET,
            "/api/activity/calendar?months=2",
            Value::Null,
        )
        .await?,
    )?;
    assert_eq!(cal.months, 2);
    assert_eq!(cal.days.len() % 7, 0, "whole weeks");
    for (at, sessions, cards, tokens) in [(today, 1, 0, 130), (yesterday, 1, 3, 300)] {
        let day = cal
            .days
            .iter()
            .find(|x| x.day_iso == iso(at))
            .ok_or("day missing")?;
        assert_eq!(
            (day.sessions, day.delivered_cards, day.tokens),
            (sessions, cards, tokens),
            "{}",
            day.day_iso
        );
        assert!(day.in_range && day.levels.sessions > 0);
        let detail: ActivityDayDetail = serde_json::from_value(
            ok(
                &d,
                Method::GET,
                &format!("/api/activity/calendar/{}", iso(at)),
                Value::Null,
            )
            .await?,
        )?;
        assert_eq!(detail.day, *day);
        assert_eq!(detail.sessions.len(), 1);
        assert_eq!(
            u32::from(detail.sessions.iter().any(|s| s.started)),
            detail.day.sessions
        );
        assert_eq!(
            detail
                .sessions
                .iter()
                .map(|s| s.delivered_cards)
                .sum::<u32>(),
            detail.day.delivered_cards
        );
        assert_eq!(
            detail.sessions.iter().map(|s| s.tokens).sum::<u64>(),
            detail.day.tokens
        );
    }
    let (status, _) = call(
        &d,
        Method::GET,
        "/api/activity/calendar/2026-02-30",
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    Ok(())
}
