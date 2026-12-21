#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Session chat over a daemon that has no CLI at all, not even a fake one: threads and messages
//! survive a restart in the order they were stored, listing stores nothing, a message's event is
//! committed before it is broadcast, and the limits answer 400 naming the field.

mod support;

use std::{path::Path, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ChatMessage, ChatMessagesResponse, ChatRole, ChatThread, EventPayload, EventStore,
    PostChatMessageResponse, SessionChatsResponse, SessionEvent,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde::de::DeserializeOwned;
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
    let bytes = to_bytes(resp.into_body(), 64 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok<T: DeserializeOwned>(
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

/// A project on `ws` and a session of it, launched with no flow.
async fn new_session(d: &RunningDaemon, ws: &Path) -> TestResult<String> {
    let body = json!({ "name": "P", "description": "", "root_path": ws });
    let project: Value = ok(d, Method::POST, "/api/projects", body).await?;
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let session: Value = ok(d, Method::POST, "/api/sessions", body).await?;
    Ok(session["id"]
        .as_str()
        .ok_or("session without id")?
        .to_owned())
}

async fn post(d: &RunningDaemon, chat: &str, body: Value) -> TestResult<PostChatMessageResponse> {
    ok(
        d,
        Method::POST,
        &format!("/api/chats/{chat}/messages"),
        body,
    )
    .await
}

async fn contents(d: &RunningDaemon, chat: &str) -> TestResult<Vec<String>> {
    let uri = format!("/api/chats/{chat}/messages");
    let listed: ChatMessagesResponse = ok(d, Method::GET, &uri, Value::Null).await?;
    Ok(listed.messages.into_iter().map(|m| m.content).collect())
}

/// What the workspace store holds of chats: threads, messages and chat events.
async fn stored(d: &RunningDaemon, ws: &Path) -> TestResult<[i64; 3]> {
    let store = d.state().workspaces.open(ws).await?;
    let mut counts = [0; 3];
    for (count, sql) in counts.iter_mut().zip([
        "SELECT COUNT(*) FROM chats",
        "SELECT COUNT(*) FROM chat_messages",
        "SELECT COUNT(*) FROM events WHERE kind = 'session.chat_message'",
    ]) {
        *count = sqlx::query_scalar(sql).fetch_one(store.db().pool()).await?;
    }
    Ok(counts)
}

/// Acceptance 1 and 5: the default thread is listed and read before it is stored without a
/// write, is stored with its first message, more threads are opened, and threads and messages
/// come back in order after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn threads_and_messages_survive_a_restart_and_listing_stores_nothing() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let sid = new_session(&d, ws.path()).await?;
    let default = format!("cht_default_{sid}");

    let before = stored(&d, ws.path()).await?;
    let listed: SessionChatsResponse = ok(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/chats"),
        Value::Null,
    )
    .await?;
    assert_eq!(contents(&d, &default).await?, Vec::<String>::new());
    assert_eq!(stored(&d, ws.path()).await?, before, "a GET stores nothing");
    assert_eq!(before, [0, 0, 0]);
    let [thread] = listed.chats.as_slice() else {
        return Err(format!("one virtual thread expected: {:?}", listed.chats).into());
    };
    assert_eq!(
        (thread.id.as_str(), thread.is_default),
        (default.as_str(), true)
    );
    assert!(listed.mention_targets.is_empty());
    assert_eq!(listed.limits.max_chars, 20_000);

    for (uri, method) in [
        ("/api/sessions/ses_missing/chats", Method::GET),
        ("/api/chats/cht_missing/messages", Method::GET),
        ("/api/chats/cht_default_ses_missing/messages", Method::GET),
        ("/api/chats/cht_missing/messages", Method::POST),
        ("/api/sessions/ses_missing/chats", Method::POST),
    ] {
        let (status, _) = send(&d, method.clone(), uri, json!({ "content": "hi" })).await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
    }

    let uri = format!("/api/sessions/{sid}/chats");
    let (status, second) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::CREATED);
    let second: ChatThread = serde_json::from_value(second)?;
    let third: ChatThread = ok(&d, Method::POST, &uri, json!({ "title": "  Plans " })).await?;
    assert_eq!(
        (second.title.as_str(), third.title.as_str()),
        ("Chat 2", "Plans")
    );
    for text in ["one", "two", "three"] {
        let posted = post(&d, &default, json!({ "content": text })).await?;
        assert_eq!(
            (posted.message.role, posted.dispatched),
            (ChatRole::User, false)
        );
    }
    post(
        &d,
        second.id.as_str(),
        json!({ "content": " as written \n" }),
    )
    .await?;
    assert_eq!(stored(&d, ws.path()).await?, [3, 4, 4]);

    d.shutdown().await;
    let d = boot(data.path()).await?;
    let listed: SessionChatsResponse = ok(&d, Method::GET, &uri, Value::Null).await?;
    let titles: Vec<_> = listed
        .chats
        .iter()
        .map(|c| (c.title.as_str(), c.is_default))
        .collect();
    assert_eq!(
        titles,
        [("Chat", true), ("Chat 2", false), ("Plans", false)]
    );
    assert_eq!(contents(&d, &default).await?, ["one", "two", "three"]);
    assert_eq!(contents(&d, second.id.as_str()).await?, [" as written \n"]);
    assert_eq!(contents(&d, third.id.as_str()).await?, Vec::<String>::new());
    d.shutdown().await;
    Ok(())
}

/// Acceptance 2 and 3: a refused message answers 400 naming its field and stores nothing; a
/// stored one is in the store, with its event, by the time its event is broadcast.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limits_answer_400_and_a_message_event_is_committed_before_it_is_broadcast() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let sid = new_session(&d, ws.path()).await?;
    let default = format!("cht_default_{sid}");
    let file = json!({ "name": "a.txt", "path": "aGk=", "kind": "Text" });
    let uri = format!("/api/chats/{default}/messages");
    for (body, field, code) in [
        (json!({ "content": "" }), "content", "empty_message"),
        (json!({ "content": " \n\t" }), "content", "empty_message"),
        (
            json!({ "content": "é".repeat(20_001) }),
            "content",
            "message_too_long",
        ),
        (
            json!({ "content": "hi", "attachments": vec![file; 11] }),
            "attachments",
            "too_many_attachments",
        ),
    ] {
        let (status, err) = send(&d, Method::POST, &uri, body).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert_eq!(
            (
                err["fields"][0]["field"].as_str(),
                err["fields"][0]["code"].as_str()
            ),
            (Some(field), Some(code))
        );
    }
    assert_eq!(
        stored(&d, ws.path()).await?,
        [0, 0, 0],
        "a refused message stores nothing"
    );

    let store = d.state().workspaces.open(ws.path()).await?;
    let mut events = store.db().event_store().subscribe();
    let posted = post(&d, &default, json!({ "content": "é".repeat(20_000) })).await?;
    let event = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let event = events.recv().await?;
            if let EventPayload::Session(SessionEvent::ChatMessage { message }) = &event.payload {
                return Ok::<_, tokio::sync::broadcast::error::RecvError>((
                    event.clone(),
                    message.clone(),
                ));
            }
        }
    })
    .await??;
    let (event, message): (_, ChatMessage) = event;
    assert_eq!(message, posted.message);
    assert_eq!(
        event.session_id.as_ref().map(|s| s.as_str()),
        Some(sid.as_str())
    );
    let seq = i64::try_from(event.seq)?;
    let committed: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM events WHERE seq = ?1 AND kind = 'session.chat_message'),
                (SELECT COUNT(*) FROM chat_messages WHERE id = ?2)",
    )
    .bind(seq)
    .bind(message.id.as_str())
    .fetch_one(store.db().pool())
    .await?;
    assert_eq!(committed, (1, 1));
    d.shutdown().await;
    Ok(())
}
