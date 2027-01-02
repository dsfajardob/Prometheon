#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! REVIEW-03: a card's review history is read from the decisions of the gates that name it,
//! with an approval's merge commit from the log, the same after a restart, and the read
//! changes nothing.

mod support;

use std::{num::NonZeroU32, path::Path};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, CardId, EventStore as _, GateDecision, GateDecisionRecord, GateId, GateKind,
    MergeOutcome, NewEvent, NodeId, OpenGate, SessionEvent, SessionId, WorkspacePaths, now_utc_ms,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceDb};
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
        .header(header::CONTENT_TYPE, "application/json");
    let req = req.body(if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A new session of `project` with one card: the session's id and the card's id.
async fn session_with_card(d: &RunningDaemon, project: &Value) -> TestResult<(String, String)> {
    let body = json!({"project_id": project["id"], "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": []});
    let (_, session) = send(d, Method::POST, "/api/sessions", body).await?;
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();
    let card = json!({"title": "One", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    let (status, saved) =
        send(d, Method::POST, &format!("/api/sessions/{sid}/cards"), card).await?;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let card_id = saved["cards"][0]["id"]
        .as_str()
        .ok_or("no card id")?
        .to_owned();
    Ok((sid, card_id))
}

/// Opens a gate of `kind` naming the card and decides it at `at`, with its opening logged in
/// `round`.
async fn decide(
    db: &WorkspaceDb,
    (sid, card): (&SessionId, &CardId),
    (gate, kind, round): (&str, GateKind, u32),
    (decision, by, at): (GateDecision, Actor, i64),
) -> TestResult {
    let gate_id = GateId::new(gate);
    let node_id = (kind == GateKind::NodeHumanReview).then(|| NodeId::new("review"));
    let open = OpenGate {
        gate_id: gate_id.clone(),
        session_id: sid.clone(),
        kind,
        version: NonZeroU32::MIN,
        prompt: "Review".to_owned(),
        turn_id: None,
        card_id: Some(card.clone()),
        node_id,
        opened_at_utc_ms: at - 1,
        closed_note: None,
        run_id: None,
        sends_back: None,
    };
    db.open_gate(&open).await?;
    for event in [
        SessionEvent::RoundStarted { round },
        SessionEvent::GateOpened {
            gate_id: gate_id.clone(),
            kind,
            turn_id: None,
            card_id: Some(card.clone()),
            prompt: open.prompt.clone(),
        },
    ] {
        db.event_store()
            .append(NewEvent::session(sid.clone(), None, event))
            .await?;
    }
    let record = GateDecisionRecord {
        gate_id,
        session_id: sid.clone(),
        version: NonZeroU32::MIN,
        decision,
        by,
        decided_at_utc_ms: at,
    };
    assert!(db.decide_gate(&record, &[]).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_cards_history_survives_a_restart_and_reading_it_changes_nothing() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    let (sid, card) = session_with_card(&d, &project).await?;
    let (other_sid, other_card) = session_with_card(&d, &project).await?;
    d.shutdown().await;

    // A send back at the card's gate, then an approval at a review node's gate naming the
    // card, and the card's merge logged after it (another card's merge is not its).
    let db = WorkspaceDb::connect(&WorkspacePaths::of(ws.path()).store_db).await?;
    let (s, c) = (SessionId::new(sid.as_str()), CardId::new(card.as_str()));
    let back = GateDecision::SendBack {
        note: "Cover the empty case".to_owned(),
    };
    let t = now_utc_ms() - 10_000;
    decide(
        &db,
        (&s, &c),
        ("gat_1", GateKind::ApproveCard, 1),
        (back, Actor::User, t),
    )
    .await?;
    let approve = (GateDecision::Approve, Actor::System, t + 1_000);
    decide(
        &db,
        (&s, &c),
        ("gat_2", GateKind::NodeHumanReview, 2),
        approve,
    )
    .await?;
    for (card_id, commit) in [(other_card.as_str(), "fff111"), (card.as_str(), "abc123")] {
        let outcome = MergeOutcome::Merged {
            commit: commit.to_owned(),
        };
        let event = SessionEvent::CardMerged {
            card_id: CardId::new(card_id),
            outcome,
        };
        db.event_store()
            .append(NewEvent::session(s.clone(), None, event))
            .await?;
    }
    db.pool().close().await;

    let d = boot(data.path()).await?;
    let uri = format!("/api/sessions/{sid}/cards/{card}/reviews");
    let session_uri = format!("/api/sessions/{sid}");
    let (_, before) = send(&d, Method::GET, &session_uri, Value::Null).await?;
    let (status, history) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(
        history,
        json!([
            {"gate_id": "gat_1", "round": 1, "decided_at_utc_ms": t, "by": {"kind": "user"},
                "decision": {"decision": "send_back", "note": "Cover the empty case"}},
            {"gate_id": "gat_2", "round": 2, "decided_at_utc_ms": t + 1_000, "by": {"kind": "system"},
                "decision": {"decision": "approve"}, "merge_commit": "abc123"},
        ])
    );
    let (_, after) = send(&d, Method::GET, &session_uri, Value::Null).await?;
    assert_eq!(before["updated_at_utc_ms"], after["updated_at_utc_ms"]);

    // A card with no decision answers an empty list; a card of another session, an unknown
    // session: 404.
    let cases = [
        (
            format!("/api/sessions/{other_sid}/cards/{other_card}/reviews"),
            StatusCode::OK,
        ),
        (
            format!("/api/sessions/{sid}/cards/{other_card}/reviews"),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/api/sessions/ses_missing/cards/{card}/reviews"),
            StatusCode::NOT_FOUND,
        ),
    ];
    for (uri, expected) in cases {
        let (status, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(status, expected, "{uri}: {body}");
        if expected == StatusCode::OK {
            assert_eq!(body, json!([]));
        }
    }
    d.shutdown().await;
    Ok(())
}
