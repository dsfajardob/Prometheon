#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The questions agents ask the person, over a daemon with no CLI at all: rows written through
//! `record_asking` survive a restart with their pending list, one question of one node for one
//! scope is one row, every event is committed before it is broadcast and comes in the order of
//! the rows, the answer routes are all or nothing (404, 409, 400, 422), and a paused session
//! takes answers and starts nothing while an ended one answers 409. The decisions route reads
//! what agents decided from their stored outputs, oldest first and bounded.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentDecisionRecord, AgentId, AnswerQuestionsResponse, CardId, EventPayload, EventStore,
    NodeId, QUESTION_ID_PREFIX, QuestionAnswerMode, QuestionAnsweredBy, QuestionId,
    RecordedDecision, Session, SessionDecisionsResponse, SessionEvent, SessionQuestionsResponse,
    SessionStatus, StoredEvent, SubmitOutputPayload, SubmittedOutput, TurnId, UserQuestion,
    generate_prefixed_ulid,
};
use flow_daemon::{
    DaemonConfig, DaemonError, RunningDaemon,
    conversations_db::{DECISION_OUTPUTS_READ_MAX, DECISIONS_LIST_MAX},
    questions_db::{QuestionScope, record_answers, record_asking},
    workspace_stores::WorkspaceStore,
};
use flow_engine::question_dedup_key;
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
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok<T: serde::de::DeserializeOwned>(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<T> {
    let (status, value) = send(d, method, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {value}").into());
    }
    Ok(serde_json::from_value(value)?)
}

/// A session of a project on `ws` (made on the first call) with one card.
async fn new_session(d: &RunningDaemon, ws: &Path) -> TestResult<(Arc<WorkspaceStore>, Session)> {
    let projects: Vec<Value> = ok(d, Method::GET, "/api/projects", Value::Null).await?;
    let project = match projects.into_iter().next() {
        Some(project) => project,
        None => {
            let body = json!({ "name": "P", "description": "", "root_path": ws });
            ok(d, Method::POST, "/api/projects", body).await?
        }
    };
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let session: Session = ok(d, Method::POST, "/api/sessions", body).await?;
    let card = json!({ "title": "C", "brief": "", "column": "Backlog", "tags": [],
        "depends_on_codes": [] });
    let uri = format!("/api/sessions/{}/cards", session.id);
    let _: Session = ok(d, Method::POST, &uri, card).await?;
    let store = d.state().workspaces.open(ws).await?;
    let session = store
        .db()
        .get_session(&session.id, None)
        .await?
        .ok_or("no session")?;
    Ok((store, session))
}

/// A pending question `text` of `node`'s run `inv` in `session`, for `card` or for the turn.
fn asked(
    session: &Session,
    card: Option<&CardId>,
    node: &str,
    inv: &str,
    text: &str,
) -> UserQuestion {
    let turn_id = TurnId::from("trn_1");
    let node_id = NodeId::from(node);
    let scope = card.map_or(turn_id.as_str(), CardId::as_str);
    UserQuestion {
        id: QuestionId(generate_prefixed_ulid(QUESTION_ID_PREFIX)),
        session_id: session.id.clone(),
        turn_id: turn_id.clone(),
        card_id: card.cloned(),
        node_id: node_id.clone(),
        invocation_id: inv.to_owned(),
        round_number: 1,
        dedup_key: question_dedup_key(scope, &node_id, text),
        prompt_text: text.to_owned(),
        rationale: "It decides the schema.".to_owned(),
        choices: vec!["A".to_owned(), "B".to_owned()],
        default_answer: "A".to_owned(),
        asked_at_utc_ms: 1,
        answer: None,
        answer_mode: None,
        answered_by: None,
        answer_reason: None,
        attribution: None,
        answered_at_utc_ms: None,
        ask_more: None,
    }
}

/// What the next `n` question events said as they were broadcast: their seq, question, the
/// event itself, and whether the event and the row (answered, for an answer) were committed.
fn watch(
    store: &WorkspaceStore,
    n: usize,
) -> tokio::task::JoinHandle<Result<Vec<(StoredEvent, bool)>, String>> {
    let mut events = store.db().event_store().subscribe();
    let pool = store.db().pool().clone();
    tokio::spawn(async move {
        let mut seen = Vec::new();
        while seen.len() < n {
            let event = tokio::time::timeout(Duration::from_secs(30), events.recv())
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            let Some(question) = question_of(&event) else {
                continue;
            };
            let (id, answered) = (
                question.id.clone(),
                i64::from(question.answered_by.is_some()),
            );
            let committed: i64 = sqlx::query_scalar(
                "SELECT (SELECT COUNT(*) FROM events WHERE seq = ?1)
                      + (SELECT COUNT(*) FROM user_questions WHERE id = ?2
                         AND (?3 = 0 OR answered_by IS NOT NULL))",
            )
            .bind(i64::try_from(event.seq).map_err(|e| e.to_string())?)
            .bind(id.as_str())
            .bind(answered)
            .fetch_one(&pool)
            .await
            .map_err(|e| e.to_string())?;
            seen.push((event, committed == 2));
        }
        Ok(seen)
    })
}

fn question_of(event: &StoredEvent) -> Option<&UserQuestion> {
    if let EventPayload::Session(
        SessionEvent::QuestionAsked { question, .. }
        | SessionEvent::QuestionAnswered { question, .. },
    ) = &event.payload
    {
        question.as_deref()
    } else {
        None
    }
}

async fn listed(d: &RunningDaemon, uri: &str) -> TestResult<Vec<QuestionId>> {
    let listed: SessionQuestionsResponse = ok(d, Method::GET, uri, Value::Null).await?;
    Ok(listed.questions.into_iter().map(|q| q.id).collect())
}

/// Acceptance 1, 2, 3 and 6: an asking's rows and events are committed before they are
/// broadcast, in the order of the rows and scoped to them; the same question again is one row;
/// both GETs list oldest first; the rows and the pending list survive a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn askings_are_kept_across_a_restart_once_per_question_and_announced_after_commit()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let (store, session) = new_session(&d, ws.path()).await?;
    let card = session.cards.first().ok_or("no card")?.id.clone();
    let dev = AgentId::from("agt_dev");
    let turn = vec![
        asked(&session, None, "n_dev", "inv_1", "Which database?"),
        asked(&session, None, "n_dev", "inv_1", "Which port?"),
    ];
    let watcher = watch(&store, 2);
    assert_eq!(
        record_asking(&store, &session, &dev, turn.clone()).await?,
        turn
    );
    let seen = watcher.await??;
    for ((event, committed), row) in seen.iter().zip(&turn) {
        assert!(committed, "committed when broadcast");
        assert_eq!(question_of(event), Some(row));
        let scope = (
            event.turn_id.as_ref(),
            event.card_id.as_ref(),
            event.node_id.as_ref(),
            event.invocation_id.as_deref(),
        );
        assert_eq!(
            scope,
            (Some(&row.turn_id), None, Some(&row.node_id), Some("inv_1"))
        );
        let EventPayload::Session(SessionEvent::QuestionAsked { from, .. }) = &event.payload else {
            return Err("an asked event".into());
        };
        assert_eq!(
            from,
            &Actor::Agent {
                agent_id: dev.clone()
            }
        );
    }
    assert!(seen[0].0.seq < seen[1].0.seq);

    let on_card = asked(&session, Some(&card), "n_dev", "inv_2", "Which database?");
    record_asking(&store, &session, &dev, vec![on_card.clone()]).await?;
    // Asked again (any spacing or case) in a later run: known, not stored again, no event.
    let again = asked(&session, None, "n_dev", "inv_3", "  which   DATABASE? ");
    assert_eq!(
        record_asking(&store, &session, &dev, vec![again]).await?,
        []
    );
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM user_questions),
                (SELECT COUNT(*) FROM events WHERE kind = 'session.question_asked')",
    )
    .fetch_one(store.db().pool())
    .await?;
    assert_eq!(counts, (3, 3));

    let sid = &session.id;
    let all = vec![turn[0].id.clone(), turn[1].id.clone(), on_card.id.clone()];
    d.shutdown().await;
    let d = boot(data.path()).await?;
    assert_eq!(
        listed(&d, &format!("/api/sessions/{sid}/questions")).await?,
        all
    );
    let of_card = listed(&d, &format!("/api/sessions/{sid}/cards/{card}/questions")).await?;
    assert_eq!(of_card, std::slice::from_ref(&on_card.id));
    for uri in [
        "/api/sessions/ses_missing/questions".to_owned(),
        format!("/api/sessions/{sid}/cards/crd_missing/questions"),
    ] {
        assert_eq!(
            send(&d, Method::GET, &uri, Value::Null).await?.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    let store = d.state().workspaces.open(ws.path()).await?;
    let pending = store.db().list_pending_questions(None).await?;
    assert_eq!(
        pending.iter().map(|q| q.id.clone()).collect::<Vec<_>>(),
        all
    );
    let node = NodeId::from("n_dev");
    let of_turn = store
        .db()
        .questions_of_scope(sid, &QuestionScope::Turn(TurnId::from("trn_1")), &node)
        .await?;
    assert_eq!(of_turn, turn);
    d.shutdown().await;
    Ok(())
}

/// Acceptance 2, 4, 5 and 6: an answer is written with its event, committed before it is
/// broadcast, in the order given; a request with one bad answer writes nothing (404 unknown or
/// another session's question, 400 a broken mode, 422 a secret naming the field); an answer
/// given twice is 409; the card route covers only its card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answers_are_all_or_nothing_and_announced_in_order_after_commit() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let (store, session) = new_session(&d, ws.path()).await?;
    let (_, other) = new_session(&d, ws.path()).await?;
    let card = session.cards.first().ok_or("no card")?.id.clone();
    let dev = AgentId::from("agt_dev");
    let rows: Vec<UserQuestion> = ["One?", "Two?", "Three?"]
        .iter()
        .map(|t| asked(&session, None, "n_dev", "inv_1", t))
        .collect();
    record_asking(&store, &session, &dev, rows.clone()).await?;
    let on_card = asked(&session, Some(&card), "n_dev", "inv_2", "Four?");
    record_asking(&store, &session, &dev, vec![on_card.clone()]).await?;
    let theirs = asked(&other, None, "n_dev", "inv_9", "One?");
    record_asking(&store, &other, &dev, vec![theirs.clone()]).await?;
    let [one, two, three] = [&rows[0].id, &rows[1].id, &rows[2].id];

    let sid = &session.id;
    let uri = format!("/api/sessions/{sid}/questions/answer");
    let card_uri = format!("/api/sessions/{sid}/cards/{card}/questions/answer");
    let good = json!({ "question_id": one, "mode": "choice", "answer": "B" });
    let secret = "sk-live-a1a1a1a1a1a1a1a1a1a1a1a1";
    for (at, body, status, field) in [
        (
            &uri,
            json!({ "answers": [good, { "question_id": "qst_missing", "mode": "default" }] }),
            StatusCode::NOT_FOUND,
            "answers[1]",
        ),
        (
            &uri,
            json!({ "answers": [{ "question_id": theirs.id, "mode": "default" }] }),
            StatusCode::NOT_FOUND,
            "answers[0]",
        ),
        (
            &card_uri,
            json!({ "answers": [{ "question_id": one, "mode": "default" }] }),
            StatusCode::NOT_FOUND,
            "answers[0]",
        ),
        (
            &uri,
            json!({ "answers": [good, { "question_id": two, "mode": "choice", "answer": "C" }] }),
            StatusCode::BAD_REQUEST,
            "answers[1]",
        ),
        (
            &uri,
            json!({ "answers": [{ "question_id": one, "mode": "free_text" }] }),
            StatusCode::BAD_REQUEST,
            "answers[0]",
        ),
        (
            &uri,
            json!({ "answers": [{ "question_id": one, "mode": "default", "answer": "A" }] }),
            StatusCode::BAD_REQUEST,
            "answers[0]",
        ),
        (&uri, json!({}), StatusCode::BAD_REQUEST, "answers"),
        (
            &card_uri,
            json!({ "you_decide_rest": true, "ask_more": true }),
            StatusCode::BAD_REQUEST,
            "ask_more",
        ),
        (
            &uri,
            json!({ "answers": [{ "question_id": one, "mode": "free_text", "answer": format!("use {secret}") }] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "answers[0].answer",
        ),
        (
            &uri,
            json!({ "answers": [{ "question_id": one, "mode": "free_text", "answer": "a\u{0}b" }] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "answers[0].answer",
        ),
        (
            &uri,
            json!({ "answers": [good, { "question_id": one, "mode": "default" }] }),
            StatusCode::CONFLICT,
            "answers[1]",
        ),
    ] {
        let (got, err) = send(&d, Method::POST, at, body.clone()).await?;
        assert_eq!(
            (got, err["fields"][0]["field"].as_str()),
            (status, Some(field)),
            "{body}: {err}"
        );
        assert!(
            !err.to_string().contains("a1a1a1"),
            "the answer repeats the secret: {err}"
        );
    }
    let answered: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_questions WHERE answered_by IS NOT NULL")
            .fetch_one(store.db().pool())
            .await?;
    let events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'session.question_answered'")
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(
        (answered, events),
        (0, 0),
        "a refused request writes nothing"
    );

    let watcher = watch(&store, 2);
    let body =
        json!({ "answers": [{ "question_id": two, "mode": "default" }, good], "ask_more": true });
    let reply: AnswerQuestionsResponse = ok(&d, Method::POST, &uri, body).await?;
    let seen = watcher.await??;
    assert_eq!(reply.pending, 2);
    let got: Vec<_> = reply
        .answered
        .iter()
        .map(|q| {
            (
                &q.id,
                q.answer.as_deref(),
                q.answer_mode,
                q.answered_by,
                q.ask_more,
            )
        })
        .collect();
    let human = Some(QuestionAnsweredBy::Human);
    assert_eq!(
        got,
        [
            (
                two,
                Some("A"),
                Some(QuestionAnswerMode::Default),
                human,
                Some(true)
            ),
            (
                one,
                Some("B"),
                Some(QuestionAnswerMode::Choice),
                human,
                Some(true)
            ),
        ]
    );
    for ((event, committed), row) in seen.iter().zip(&reply.answered) {
        assert!(committed, "committed when broadcast");
        assert_eq!(question_of(event), Some(row));
        let EventPayload::Session(SessionEvent::QuestionAnswered { by, .. }) = &event.payload
        else {
            return Err("an answered event".into());
        };
        assert_eq!(by, &Actor::User);
    }
    assert!(seen[0].0.seq < seen[1].0.seq);

    let again = json!({ "answers": [{ "question_id": one, "mode": "default" }] });
    assert_eq!(
        send(&d, Method::POST, &uri, again).await?.0,
        StatusCode::CONFLICT
    );
    // The card route answers its own card's questions only, never the turn's `three`.
    let reply: AnswerQuestionsResponse = ok(
        &d,
        Method::POST,
        &card_uri,
        json!({ "you_decide_rest": true }),
    )
    .await?;
    let got: Vec<_> = reply
        .answered
        .iter()
        .map(|q| (&q.id, q.answer.as_deref(), q.answer_mode, q.ask_more))
        .collect();
    assert_eq!(
        got,
        [(&on_card.id, None, Some(QuestionAnswerMode::YouDecide), None)]
    );
    assert_eq!(reply.pending, 1);
    let pending = store.db().list_pending_questions(Some(sid)).await?;
    assert_eq!(pending.iter().map(|q| &q.id).collect::<Vec<_>>(), [three]);
    d.shutdown().await;
    Ok(())
}

/// Ruling: a paused session takes answers and starts nothing (no driver is woken, it stays
/// paused); an ended session answers 409 and its question stays pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_session_takes_answers_and_starts_nothing_an_ended_one_answers_409() -> TestResult
{
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let dev = AgentId::from("agt_dev");
    for (control, expected) in [("pause", StatusCode::OK), ("cancel", StatusCode::CONFLICT)] {
        let (store, session) = new_session(&d, ws.path()).await?;
        let sid = session.id.clone();
        let (st, _) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/{control}"),
            json!({}),
        )
        .await?;
        assert_eq!(st, StatusCode::ACCEPTED, "{control}");
        let session = store
            .db()
            .get_session(&sid, None)
            .await?
            .ok_or("no session")?;
        // The wakes of the card and the pause have settled: no driver of the session lives.
        for _ in 0..500 {
            if !d.state().session_drivers.driving(&sid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let question = asked(&session, None, "n_dev", "inv_1", "Which database?");
        record_asking(&store, &session, &dev, vec![question.clone()]).await?;
        let body = json!({ "answers": [{ "question_id": question.id, "mode": "default" }] });
        let (st, _) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/questions/answer"),
            body,
        )
        .await?;
        assert_eq!(st, expected, "{control}");
        let read = store
            .db()
            .get_session(&sid, None)
            .await?
            .ok_or("no session")?;
        let pending = store.db().list_pending_questions(Some(&sid)).await?.len();
        if control == "pause" {
            assert_eq!(
                (read.status, read.pause_reason.is_some(), pending),
                (SessionStatus::Paused, true, 0)
            );
            assert!(
                !d.state().session_drivers.driving(&sid),
                "an answer woke a paused session"
            );
        } else {
            assert_eq!((read.status, pending), (SessionStatus::Cancelled, 1));
            // The workspace's pending list leaves out the questions of an ended session.
            assert_eq!(store.db().list_pending_questions(None).await?, []);
        }
    }
    d.shutdown().await;
    Ok(())
}

/// Review fixes 1 and 2: the store itself refuses a secret or a control character in an agent's
/// question and in an answer or its reason (422 naming the field, nothing written), keeps a
/// line break in an answer, lets one answer win (a batch with an answered question is a
/// conflict and writes nothing), and leaves out a row it cannot read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_store_refuses_bad_texts_and_a_second_answer_itself() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let (store, session) = new_session(&d, ws.path()).await?;
    let dev = AgentId::from("agt_dev");
    let (a, b) = (
        asked(&session, None, "n_dev", "inv_1", "One?"),
        asked(&session, None, "n_dev", "inv_1", "Two?"),
    );
    record_asking(&store, &session, &dev, vec![a.clone(), b.clone()]).await?;
    let answered = |q: &UserQuestion, text: &str| UserQuestion {
        answer: Some(text.to_owned()),
        answer_mode: Some(QuestionAnswerMode::FreeText),
        answered_by: Some(QuestionAnsweredBy::Human),
        answered_at_utc_ms: Some(2),
        ..q.clone()
    };
    let secret = "sk-live-a1a1a1a1a1a1a1a1a1a1a1a1";
    let mut in_choice = asked(&session, None, "n_dev", "inv_2", "Three?");
    in_choice.choices[1] = format!("use {secret}");
    let reason = UserQuestion {
        answer_reason: Some(format!("key {secret}")),
        ..answered(&a, "A")
    };
    for (result, field, code) in [
        (
            record_asking(&store, &session, &dev, vec![in_choice]).await,
            "questions[0].choices[1]",
            "forbidden_secret",
        ),
        (
            record_asking(
                &store,
                &session,
                &dev,
                vec![asked(&session, None, "n_dev", "inv_3", "Fo\u{0}ur?")],
            )
            .await,
            "questions[0].prompt_text",
            "control_characters",
        ),
        (
            record_answers(&store, &session, vec![reason]).await,
            "answers[0].answer_reason",
            "forbidden_secret",
        ),
        (
            record_answers(&store, &session, vec![answered(&a, "A\u{7}")]).await,
            "answers[0].answer",
            "control_characters",
        ),
    ] {
        let Err(DaemonError::FieldValidation(fields)) = &result else {
            return Err(format!("{field}: {result:?}").into());
        };
        let got = fields.first().map(|f| {
            (
                f.field.as_str(),
                f.code.as_str(),
                f.message.contains("a1a1a1"),
            )
        });
        assert_eq!(got, Some((field, code, false)));
    }
    let count = |kind: &'static str| {
        let pool = store.db().pool().clone();
        async move {
            let sql = "SELECT COUNT(*) FROM events WHERE kind = ?1";
            sqlx::query_scalar::<_, i64>(sql)
                .bind(kind)
                .fetch_one(&pool)
                .await
        }
    };
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_questions")
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!((rows, count("session.question_asked").await?), (2, 2));
    assert_eq!(count("session.question_answered").await?, 0);

    let multi_line = answered(&a, "First this,\nthen\tthat.");
    assert_eq!(
        record_answers(&store, &session, vec![multi_line.clone()]).await?,
        [multi_line]
    );
    // `a` is answered already: the batch is refused whole, `b` stays pending, no second event.
    let raced = record_answers(
        &store,
        &session,
        vec![answered(&b, "B"), answered(&a, "again")],
    )
    .await;
    assert!(
        matches!(raced, Err(DaemonError::Conflict { .. })),
        "{raced:?}"
    );
    assert_eq!(
        store.db().list_pending_questions(Some(&session.id)).await?,
        std::slice::from_ref(&b)
    );
    assert_eq!(count("session.question_answered").await?, 1);

    sqlx::query("UPDATE user_questions SET choices_json = 'not json' WHERE id = ?1")
        .bind(b.id.as_str())
        .execute(store.db().pool())
        .await?;
    let listed = store.db().list_session_questions(&session.id).await?;
    assert_eq!(listed.iter().map(|q| &q.id).collect::<Vec<_>>(), [&a.id]);
    d.shutdown().await;
    Ok(())
}

/// An output with the decisions `made` (summary, rationale).
fn decided(made: &[(&str, Option<&str>)]) -> SubmitOutputPayload {
    let decisions = made.iter().map(|(summary, rationale)| RecordedDecision {
        summary: (*summary).to_owned(),
        rationale: rationale.map(str::to_owned),
    });
    SubmitOutputPayload {
        output: SubmittedOutput::Text {
            text: "Done.".to_owned(),
        },
        decisions: Some(decisions.collect()).filter(|d: &Vec<_>| !d.is_empty()),
    }
}

/// An invocation `inv` of `node` for `session` (turn `trn_1`, on `card` or the step) that ran
/// from `start` for `took` ms, with `output` stored as the runner stores it.
async fn ran(
    store: &WorkspaceStore,
    (session, card): (&Session, Option<&CardId>),
    (inv, node): (&str, &str),
    (start, took): (i64, i64),
    output: Option<&SubmitOutputPayload>,
) -> TestResult {
    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, duration_ms,
            session_id, turn_id, card_id) VALUES (?1, 'run_1', ?2, 'agt_dev', ?3, ?4, ?5, 'trn_1', ?6)",
    )
    .bind(inv)
    .bind(node)
    .bind(start)
    .bind(took)
    .bind(session.id.as_str())
    .bind(card.map(CardId::as_str))
    .execute(store.db().pool())
    .await?;
    if let Some(output) = output {
        store.db().record_invocation_output(inv, output).await?;
    }
    Ok(())
}

async fn decisions_of(
    d: &RunningDaemon,
    session: &Session,
) -> TestResult<Vec<AgentDecisionRecord>> {
    let uri = format!("/api/sessions/{}/decisions", session.id);
    let listed: SessionDecisionsResponse = ok(d, Method::GET, &uri, Value::Null).await?;
    Ok(listed.decisions)
}

/// QUESTIONS-03B: the decisions route reads each invocation's stored output (no table of its
/// own), one record per decision, oldest first by the end of the deciding run. No output, an
/// output that is no JSON or no payload gives no record and no error; another session's are not
/// answered; the records answered and the outputs read are bounded; an unknown session is 404.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decisions_are_read_from_the_stored_outputs_oldest_first_and_bounded() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let (store, session) = new_session(&d, ws.path()).await?;
    let card = session.cards.first().ok_or("no card")?.id.clone();
    let (_, other) = new_session(&d, ws.path()).await?;
    let (_, long) = new_session(&d, ws.path()).await?;
    let (_, quiet) = new_session(&d, ws.path()).await?;
    // Another session's decision, the oldest of all.
    let theirs = decided(&[("Theirs", None)]);
    ran(
        &store,
        (&other, None),
        ("inv_o", "n_dev"),
        (0, 1),
        Some(&theirs),
    )
    .await?;
    let on_card = decided(&[("Used SQLite", Some("One file.")), ("Kept port 80", None)]);
    ran(
        &store,
        (&session, Some(&card)),
        ("inv_a", "n_dev"),
        (10, 40),
        Some(&on_card),
    )
    .await?;
    let on_step = decided(&[("Split the step", Some("Two parts."))]);
    ran(
        &store,
        (&session, None),
        ("inv_b", "n_lead"),
        (20, 10),
        Some(&on_step),
    )
    .await?;
    ran(&store, (&session, None), ("inv_c", "n_dev"), (30, 1), None).await?;
    for (inv, output) in [
        ("inv_d", "not json"),
        (
            "inv_e",
            r#"{"output":{"kind":"nope"},"decisions":[{"summary":"Hidden"}]}"#,
        ),
    ] {
        ran(&store, (&session, None), (inv, "n_dev"), (40, 1), None).await?;
        sqlx::query("UPDATE invocations SET output_json = ?2 WHERE id = ?1")
            .bind(inv)
            .bind(output)
            .execute(store.db().pool())
            .await?;
    }
    let record = |(inv, node): (&str, &str),
                  on: Option<&CardId>,
                  (summary, why): (&str, Option<&str>),
                  at| {
        AgentDecisionRecord {
            session_id: session.id.clone(),
            turn_id: TurnId::from("trn_1"),
            card_id: on.cloned(),
            node_id: NodeId::from(node),
            invocation_id: inv.to_owned(),
            summary: summary.to_owned(),
            rationale: why.map(str::to_owned),
            decided_at_utc_ms: at,
        }
    };
    // `inv_b` started later but ended first.
    let expected = vec![
        record(
            ("inv_b", "n_lead"),
            None,
            ("Split the step", Some("Two parts.")),
            30,
        ),
        record(
            ("inv_a", "n_dev"),
            Some(&card),
            ("Used SQLite", Some("One file.")),
            50,
        ),
        record(("inv_a", "n_dev"), Some(&card), ("Kept port 80", None), 50),
    ];
    assert_eq!(decisions_of(&d, &session).await?, expected);
    let missing = send(
        &d,
        Method::GET,
        "/api/sessions/ses_missing/decisions",
        Value::Null,
    )
    .await?;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);

    // The bounds: the newest DECISIONS_LIST_MAX records of the newest outputs, oldest first.
    let names: Vec<String> = (0..=DECISIONS_LIST_MAX).map(|i| format!("d{i}")).collect();
    let many: Vec<(&str, Option<&str>)> = names.iter().map(|n| (n.as_str(), None)).collect();
    ran(
        &store,
        (&long, None),
        ("inv_many", "n_dev"),
        (0, 1),
        Some(&decided(&many)),
    )
    .await?;
    let listed = decisions_of(&d, &long).await?;
    let summaries: Vec<_> = listed.iter().map(|r| r.summary.clone()).collect();
    assert_eq!(summaries, names[1..]);
    let old = decided(&[("Too old", None)]);
    ran(
        &store,
        (&quiet, None),
        ("inv_old", "n_dev"),
        (0, 1),
        Some(&old),
    )
    .await?;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2)
         INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, session_id,
             turn_id, output_json)
         SELECT 'inv_quiet_' || i, 'run_1', 'n_dev', 'agt_dev', i, ?1, 'trn_1', ?3 FROM n",
    )
    .bind(quiet.id.as_str())
    .bind(i64::from(DECISION_OUTPUTS_READ_MAX))
    .bind(serde_json::to_string(&decided(&[]))?)
    .execute(store.db().pool())
    .await?;
    let late = decided(&[("Newest", None)]);
    ran(
        &store,
        (&quiet, None),
        ("inv_late", "n_dev"),
        (5_000, 1),
        Some(&late),
    )
    .await?;
    let listed = decisions_of(&d, &quiet).await?;
    let summaries: Vec<_> = listed.iter().map(|r| r.summary.as_str()).collect();
    assert_eq!(summaries, ["Newest"]);
    d.shutdown().await;
    Ok(())
}
