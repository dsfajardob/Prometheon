#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Comments on the lines of a step's change (CHANGES-04D): a step in a round with change sets
//! takes Draft comments on the commit one of them ends at, lists them as stored, edits, resolves
//! and deletes them; a card's comments and another round's stay apart; a commit the step did not
//! make there, a round without a change, the 201st comment and a key in the text are refused;
//! deleting the session deletes them. No CLI runs: the session and its change sets are stored
//! directly in the workspace store.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    CardId, ChangeSetRecord, ReviewComment, ReviewCommentId, ReviewCommentState, Session,
    SessionId, TurnId,
};
use flow_daemon::{DaemonConfig, RunningDaemon, sessions_db::CommentSubject};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn call(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status.as_u16(), body))
}

/// The key-shaped value of the masking tests: the first key shape of the shipped patterns.
fn key_value() -> TestResult<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = &doc["key_shapes"][0];
    let prefix = shape["prefix"].as_str().ok_or("no prefix")?;
    let len = usize::try_from(shape["min_length"].as_u64().ok_or("no min_length")?)?;
    let body: String = "a1B2c3D4e5".chars().cycle().take(len + 8).collect();
    Ok(format!("{prefix}{body}"))
}

#[tokio::test]
async fn a_steps_comments_are_kept_apart_bounded_and_deleted_with_its_session() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let outcome = comments(&d, &ws).await;
    d.shutdown().await;
    outcome
}

async fn comments(d: &RunningDaemon, ws: &Path) -> TestResult {
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = call(d, Method::POST, "/api/projects", req).await?;
    let store = d.state().workspaces.open(ws).await?;
    let sid = SessionId::new("ses_steps");
    let session: Session = serde_json::from_value(json!({
        "id": sid, "project_id": project["id"], "project_name": "P", "title": "t", "brief": "b",
        "status": "NeedsYou", "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
        "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName", "active_turn_id": null,
        "linked_run_id": null, "turns": [], "cards": [], "timeline": [], "assets": [],
        "created_at_utc_ms": 1, "updated_at_utc_ms": 2
    }))?;
    store.db().create_session(&session).await?;
    let (base, head1, head2) = ("c".repeat(40), "a".repeat(40), "b".repeat(40));
    for (id, round, head) in [("chs_one", 1, &head1), ("chs_two", 2, &head2)] {
        let row: ChangeSetRecord = serde_json::from_value(json!({
            "id": id, "session_id": sid, "turn_id": "trn_work", "round": round, "attempt": 1,
            "run_id": "run_a", "folder_id": "fld_one", "branch": "prometheon/session-0000aaaa",
            "base_sha": base, "head_sha": head, "review_base_sha": base, "node_ids": ["n_work"],
            "commits": [], "commit_count": 1, "summary": {"files": [], "insertions": 1, "deletions": 0},
            "diff": "stored", "recorded_at_utc_ms": 1
        }))?;
        assert!(store.db().insert_change_set(&row).await?, "{id}");
    }
    let at = |round: u32| format!("/api/sessions/{sid}/turns/trn_work/comments?round={round}");
    let new = |commit: &str, body: &str| {
        json!({"commit_sha": commit, "path": "src/a.rs", "side": "New", "start_line": 2,
            "end_line": 3, "line_text": "let a = 1;\nlet b = 2;", "body": body})
    };

    // Acceptance 1 and 4: a Draft of the turn and round with no card, listed as stored.
    let (status, made) = call(d, Method::POST, &at(1), new(&head1, "Name it")).await?;
    assert_eq!(status, 201, "{made}");
    let made: ReviewComment = serde_json::from_value(made)?;
    let subject = (
        made.card_id.as_ref(),
        made.turn_id.as_ref().map(TurnId::as_str),
    );
    assert_eq!(subject, (None, Some("trn_work")));
    assert_eq!(
        (made.round, made.state),
        (Some(1), ReviewCommentState::Draft)
    );
    assert_eq!(
        (made.folder_id.as_str(), made.start_line, made.end_line),
        ("fld_one", 2, 3)
    );
    // Acceptance 2: a card's comment and the step's comment of round 2 are not in the list.
    let card = CardId::new("crd_a");
    let others = [
        (Some(card.clone()), None, None),
        (None, Some(TurnId::new("trn_work")), Some(2)),
    ];
    for (card_id, turn_id, round) in others {
        let id = ReviewCommentId::generate();
        let other = ReviewComment {
            id,
            card_id,
            turn_id,
            round,
            ..made.clone()
        };
        store.db().insert_review_comment(&other).await?;
    }
    let (_, listed) = call(d, Method::GET, &at(1), Value::Null).await?;
    assert_eq!(
        serde_json::from_value::<Vec<ReviewComment>>(listed)?,
        std::slice::from_ref(&made)
    );
    let on_card = store.db().list_review_comments(&sid, &card).await?;
    assert_eq!(on_card.iter().map(|c| c.round).collect::<Vec<_>>(), [None]);

    // Acceptance 1: PATCH edits the text; a Draft is resolved once a send back opened it.
    let one = format!(
        "/api/sessions/{sid}/turns/trn_work/comments/{}?round=1",
        made.id
    );
    let (_, edited) = call(d, Method::PATCH, &one, json!({"body": "Name it well"})).await?;
    assert_eq!(edited["body"], "Name it well", "{edited}");
    let resolve = json!({"state": "Resolved"});
    assert_eq!(call(d, Method::PATCH, &one, resolve.clone()).await?.0, 422);
    let turn = TurnId::new("trn_work");
    let step = CommentSubject::Step {
        turn_id: &turn,
        round: 1,
    };
    assert_eq!(
        store
            .db()
            .promote_draft_review_comments(&sid, step, 5)
            .await?,
        1
    );
    let (_, resolved) = call(d, Method::PATCH, &one, resolve).await?;
    assert_eq!(resolved["state"], "Resolved", "{resolved}");

    // Acceptance 3: refusals, each with its sentence or its field.
    let not_made = "The comment names a commit this step did not make in this round.";
    let key = key_value()?;
    for (round, body, want, field, detail) in [
        (1, new(&base, "x"), 422, "commit_sha", not_made),
        (1, new(&head2, "x"), 422, "commit_sha", not_made),
        (
            3,
            new(&head1, "x"),
            404,
            "",
            "Step 'trn_work' has no change in round 3 to comment on.",
        ),
        (1, new(&head1, &format!("use {key}")), 422, "body", ""),
    ] {
        let (status, answer) = call(d, Method::POST, &at(round), body).await?;
        assert_eq!(status, want, "{answer}");
        assert_eq!(
            answer["fields"][0]["field"].as_str().unwrap_or(""),
            field,
            "{answer}"
        );
        assert!(
            answer["detail"]
                .as_str()
                .is_some_and(|t| t.contains(detail)),
            "{answer}"
        );
    }
    for _ in 1..200 {
        let id = ReviewCommentId::generate();
        let more = ReviewComment { id, ..made.clone() };
        store.db().insert_review_comment(&more).await?;
    }
    let (status, full) = call(d, Method::POST, &at(1), new(&head1, "x")).await?;
    let too_many = "This step already has 200 comments; delete one before adding another.";
    assert_eq!(
        (status, full["detail"].as_str()),
        (409, Some(too_many)),
        "{full}"
    );

    // Acceptance 1: DELETE removes it, once; acceptance 5: the session takes the rest with it.
    assert_eq!(call(d, Method::DELETE, &one, Value::Null).await?.0, 204);
    assert_eq!(call(d, Method::DELETE, &one, Value::Null).await?.0, 404);
    let left = store.db().list_review_comments(&sid, step).await?;
    assert!(left.len() == 199 && !left.iter().any(|c| c.id == made.id));
    let (status, _) = call(
        d,
        Method::DELETE,
        &format!("/api/sessions/{sid}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, 204);
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM review_comments WHERE session_id = ?1")
            .bind(sid.as_str())
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(count, 0);
    Ok(())
}
