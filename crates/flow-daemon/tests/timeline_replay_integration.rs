#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! TIMELINE-02: the turn line, the session timeline, a card's timeline and the replay are read
//! from the workspace store's rows on each request, and reading them starts nothing and
//! changes nothing.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    BoardColumn, CardId, CardTimelineEntryKind, CardTimelineResponse, EventStore as _, NewEvent,
    NodeId, ReplayFrameKind, SessionEvent, SessionId, SessionReplayResponse,
    SessionTimelineResponse, TimelineSpanKind, TurnLineResponse,
    session_runtime::{Actor, InvocationKind},
};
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

async fn get<T: serde::de::DeserializeOwned>(d: &RunningDaemon, uri: &str) -> TestResult<T> {
    let (status, body) = send(d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    Ok(serde_json::from_value(body)?)
}

#[tokio::test]
async fn the_timeline_routes_read_stored_rows_and_start_nothing() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    let session = json!({"project_id": project["id"], "title": "S", "brief": "b",
        "yolo_enabled": false, "turns": []});
    let (status, session) = send(&d, Method::POST, "/api/sessions", session).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);
    let card =
        json!({"title": "T", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    let (status, with_card) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        card,
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{with_card}");
    let cid = CardId::new(with_card["cards"][0]["id"].as_str().ok_or("no card id")?);

    let store = d.state().workspaces.open(ws.path()).await?;
    let (dev, qa) = (NodeId::new("dev"), NodeId::new("qa"));
    let rows = [
        ("i1", "dev", 1, 1, 1_000, None, None, None),
        ("i2", "dev", 2, 0, 2_000, None, None, None),
        ("i3", "dev", 2, 1, 3_000, None, None, None),
        ("i4", "qa", 1, 1, 4_000, Some("consult"), None, None),
        (
            "i5",
            "qa",
            1,
            1,
            5_000,
            None,
            Some(r#"{"reason":"silence"}"#),
            None,
        ),
        ("i6", "qa", 1, 1, 6_000, None, None, Some("rate_limit")),
    ];
    for (id, node, iteration, ok, start, kind, stuck, moved) in rows {
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, iteration, agent_id, is_demo, succeeded,
                started_at_utc_ms, duration_ms, input_tokens, output_tokens, cost_usd, session_id,
                card_id, kind, stuck_json, moved_reason, meant_harness_id, agent_snapshot_json)
             VALUES (?1, 'run1', ?2, ?3, ?2, 0, ?4, ?5, 100, 10, 5, NULL, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .bind(id)
        .bind(node)
        .bind(iteration)
        .bind(ok)
        .bind(start)
        .bind(sid.as_str())
        .bind((node == "dev").then_some(cid.as_str()))
        .bind(kind.unwrap_or("work"))
        .bind(stuck)
        .bind(moved)
        .bind(moved.map(|_| "first"))
        .bind(moved.map(|_| r#"{"provider":"second","model":"m2"}"#))
        .execute(store.db().pool())
        .await?;
    }
    let events = store.db().event_store();
    let moved = |to| SessionEvent::CardMoved {
        card_id: cid.clone(),
        from: BoardColumn::Backlog,
        to,
        by: Actor::System,
        previous_branch_head: None,
        reason: None,
        comment: None,
    };
    let started = |id: &str, iteration| SessionEvent::InvocationStarted {
        invocation_id: id.into(),
        kind: InvocationKind::Work,
        run_id: "run1".into(),
        node_id: dev.clone(),
        agent_id: "dev".into(),
        turn_id: None,
        card_id: Some(cid.clone()),
        iteration,
        harness_id: "h".into(),
        model: None,
        expected_output: None,
    };
    let finished = |id: &str, succeeded| SessionEvent::InvocationFinished {
        invocation_id: id.into(),
        run_id: "run1".into(),
        node_id: dev.clone(),
        succeeded,
        duration_ms: 100,
        error_class: None,
        output_summary: None,
    };
    let log = [
        SessionEvent::RoundStarted { round: 1 },
        moved(BoardColumn::InProgress),
        started("i1", 1),
        finished("i1", true),
        SessionEvent::ConsultAsked {
            conversation_id: "c".into(),
            thread_id: "t1".into(),
            from_node: dev.clone(),
            to_node: qa.clone(),
            from_invocation_id: Some("i1".into()),
            consult_invocation_id: Some("i4".into()),
            preview: "why?".into(),
        },
        SessionEvent::ConsultAnswered {
            conversation_id: "c".into(),
            thread_id: "t1".into(),
            from_node: qa.clone(),
            to_node: dev.clone(),
            consult_invocation_id: Some("i4".into()),
            preview: "because".into(),
        },
        SessionEvent::RoundStarted { round: 2 },
        started("i2", 2),
        finished("i2", false),
        started("i3", 2),
        finished("i3", true),
        moved(BoardColumn::Done),
    ];
    for event in log {
        events
            .append(NewEvent::session(sid.clone(), None, event))
            .await?;
    }
    let before = events
        .replay(
            &flow_contracts::EventFilter {
                session_id: Some(sid.clone()),
                run_id: None,
            },
            0,
            1000,
        )
        .await?;

    let timeline: SessionTimelineResponse =
        get(&d, &format!("/api/sessions/{sid}/timeline")).await?;
    let kinds = |lane: &str| -> Vec<TimelineSpanKind> {
        (timeline.lanes.iter().find(|l| l.name == lane))
            .map_or_else(Vec::new, |l| l.spans.iter().map(|s| s.kind).collect())
    };
    assert_eq!(
        kinds("dev"),
        [
            TimelineSpanKind::Work,
            TimelineSpanKind::Work,
            TimelineSpanKind::Retry
        ]
    );
    assert_eq!(
        kinds("qa"),
        [
            TimelineSpanKind::QuestionAnswer,
            TimelineSpanKind::Stuck,
            TimelineSpanKind::FallbackModel
        ]
    );
    let arrow = timeline.arrows.first().ok_or("a consult arrow")?;
    assert_eq!(
        (arrow.from_lane.as_str(), arrow.to_lane.as_str()),
        ("dev", "qa")
    );
    assert!(arrow.answered_at_utc_ms.is_some());
    assert_eq!(
        timeline.marks.len(),
        2,
        "one mark per round: {:?}",
        timeline.marks
    );

    let card: CardTimelineResponse = get(&d, &format!("/api/cards/{cid}/timeline")).await?;
    let shape: Vec<(u32, Vec<CardTimelineEntryKind>)> = (card.iterations.iter())
        .map(|i| (i.iteration, i.entries.iter().map(|e| e.kind).collect()))
        .collect();
    use CardTimelineEntryKind as E;
    assert_eq!(
        shape,
        [
            (1, vec![E::Moved, E::Invocation, E::Consult]),
            (2, vec![E::Invocation, E::Invocation, E::Moved])
        ]
    );

    let replay: SessionReplayResponse = get(&d, &format!("/api/sessions/{sid}/replay")).await?;
    let rounds: Vec<(ReplayFrameKind, u32)> =
        replay.frames.iter().map(|f| (f.kind, f.round)).collect();
    assert_eq!(
        rounds,
        [
            (ReplayFrameKind::CardMoved, 1),
            (ReplayFrameKind::CardMoved, 2)
        ]
    );

    let line: TurnLineResponse = get(&d, &format!("/api/sessions/{sid}/turn-line")).await?;
    assert_eq!(line.last_seq, before.last().map_or(0, |e| e.seq));
    let (status, _) = send(
        &d,
        Method::GET,
        "/api/sessions/ses_missing/timeline",
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let after = events
        .replay(
            &flow_contracts::EventFilter {
                session_id: Some(sid.clone()),
                run_id: None,
            },
            0,
            1000,
        )
        .await?;
    assert_eq!(before.len(), after.len(), "reading wrote no event");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invocations")
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!(count, 6, "reading started no invocation");
    d.shutdown().await;
    Ok(())
}
