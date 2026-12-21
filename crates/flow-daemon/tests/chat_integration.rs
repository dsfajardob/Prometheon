#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Session chat over a daemon that has no CLI at all, not even a fake one: threads and messages
//! survive a restart in the order they were stored, listing stores nothing, a message's event is
//! committed before it is broadcast, the limits answer 400 naming the field, files are
//! attachment artifacts of the thread, a mention of nobody gets a note and asks nobody, and a
//! registered dispatch hook is called once per message after the commit.

mod support;

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, ArtifactRecord, ArtifactType, AssetStore, CardId, ChatDispatchHook,
    ChatDispatchRequest, ChatMessage, ChatMessagesResponse, ChatRole, ChatRoute, ChatThread,
    ContractError, ContractResult, EventPayload, EventStore, NodeId, PostChatMessageResponse,
    SessionChatsResponse, SessionEvent,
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

async fn send_raw(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 64 << 20).await?.to_vec()))
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let (status, bytes) = send_raw(d, method, uri, body).await?;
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

/// Gives session `sid` a flow as launched, written where a launch writes it, whose agent nodes
/// are labelled `labels` and whose default responder is `agt_lead`; nothing is started.
async fn give_flow(d: &RunningDaemon, ws: &Path, sid: &str, labels: &[&str]) -> TestResult {
    let at = json!({ "x": 0.0, "y": 0.0 });
    let agents: Vec<Value> = (labels.iter())
        .map(|label| {
            json!({ "node_id": format!("n_{label}"), "label": label,
            "agent_id": format!("agt_{label}"), "position": at })
        })
        .collect();
    let anchor = |id: &str| json!({ "node_id": id, "label": id, "position": at });
    let flow = json!({ "schema_version": 1, "flow_id": "flw_chat", "name": "Chat",
        "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": anchor("start"), "end_node": anchor("end"), "turns": [], "inputs": [],
        "loops": [], "connections": [], "agents": agents,
        "default_responder_agent_id": "agt_lead" });
    let launch = json!({ "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1 });
    let store = d.state().workspaces.open(ws).await?;
    sqlx::query("UPDATE sessions SET launch_snapshot_json = ?1 WHERE id = ?2")
        .bind(launch.to_string())
        .bind(sid)
        .execute(store.db().pool())
        .await?;
    Ok(())
}

/// A dispatch hook that records each request with how many of its message's rows (the message
/// and its event) were committed when it was called. It fails on a message that says "fail".
struct Recorder {
    pool: sqlx::SqlitePool,
    calls: Mutex<Vec<(ChatDispatchRequest, i64)>>,
}

#[async_trait]
impl ChatDispatchHook for Recorder {
    async fn dispatch(&self, request: ChatDispatchRequest) -> ContractResult<bool> {
        let committed: i64 = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM chat_messages WHERE id = ?1)
                  + (SELECT COUNT(*) FROM events WHERE kind = 'session.chat_message'
                     AND instr(payload_json, ?1) > 0)",
        )
        .bind(request.message.id.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let fails = request.message.content.contains("fail");
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((request, committed));
        }
        if fails {
            return Err(ContractError::Other("the coordinator is away".to_owned()));
        }
        Ok(true)
    }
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

/// Acceptance 2: a message's files are attachment artifacts of its thread, their bytes in the
/// workspace's content-addressed store; a badly named, broken or oversized file answers 400
/// naming it and stores nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attachments_are_artifacts_of_the_thread_and_bad_files_answer_400() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let sid = new_session(&d, ws.path()).await?;
    let default = format!("cht_default_{sid}");
    let notes = json!({ "name": "notes.txt", "path": "data:text/plain;base64,aGVsbG8=",
        "kind": "Text" });
    let posted = post(
        &d,
        &default,
        json!({ "content": "", "attachments": [notes] }),
    )
    .await?;
    let [id] = posted.message.attachment_ids.as_slice() else {
        return Err(format!("one attachment expected: {:?}", posted.message).into());
    };
    let uri = format!("/api/artifacts?chat_id={default}");
    let listed: Vec<ArtifactRecord> = ok(&d, Method::GET, &uri, Value::Null).await?;
    let [record] = listed.as_slice() else {
        return Err(format!("one artifact expected: {listed:?}").into());
    };
    let seen = (
        record.artifact_type,
        record.producer.as_str(),
        record.turn_id.as_str(),
    );
    assert_eq!(
        (&record.id, seen),
        (id, (ArtifactType::Attachment, "user", ""))
    );
    assert_eq!((record.mime.as_str(), record.size_bytes), ("text/plain", 5));
    let uri = format!("/api/artifacts/{id}/content");
    let (status, body) = send_raw(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, b"hello".as_slice())
    );
    let store = d.state().workspaces.open(ws.path()).await?;
    let blob = store.asset_store().blob_path(&record.blake3_hash)?;
    assert!(
        blob.starts_with(&store.paths().workspace_root),
        "HC8: {}",
        blob.display()
    );

    for (name, path, field) in [
        ("../x.txt", "aGk=".to_owned(), "attachments.0.name"),
        ("x.bin", "!!".to_owned(), "attachments.0.path"),
        // 10 MiB and 2 bytes once decoded.
        ("big.bin", "A".repeat(13_981_016), "attachments.0.path"),
    ] {
        let file = json!({ "name": name, "path": path, "kind": "Binary" });
        let body = json!({ "content": "hi", "attachments": [file] });
        let (status, err) = send(
            &d,
            Method::POST,
            &format!("/api/chats/{default}/messages"),
            body,
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {err}");
        assert_eq!(err["fields"][0]["field"].as_str(), Some(field), "{name}");
    }
    assert_eq!(stored(&d, ws.path()).await?, [1, 1, 1]);
    d.shutdown().await;
    Ok(())
}

/// Acceptance 3 and 4: a leading mention of nobody in the session's flow gets a `System` note
/// listing its agents and asks nobody; any other message is handed to the registered hook once,
/// after its commit, and the hook's failure still answers 200 with `dispatched: false`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_mention_gets_a_note_and_the_hook_is_called_after_the_commit() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let sid = new_session(&d, ws.path()).await?;
    give_flow(&d, ws.path(), &sid, &["Dev", "Reviewer"]).await?;
    let default = format!("cht_default_{sid}");
    let uri = format!("/api/sessions/{sid}/chats");
    let listed: SessionChatsResponse = ok(&d, Method::GET, &uri, Value::Null).await?;
    let names: Vec<_> = listed
        .mention_targets
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(names, ["Dev", "Reviewer"]);
    assert_eq!(
        listed.default_responder_agent_id,
        Some(AgentId::from("agt_lead"))
    );
    let store = d.state().workspaces.open(ws.path()).await?;
    let pool = store.db().pool().clone();
    let recorder = Arc::new(Recorder {
        pool: pool.clone(),
        calls: Mutex::default(),
    });
    let hook: Arc<dyn ChatDispatchHook> = recorder.clone();
    d.state()
        .chat_dispatch
        .set(hook)
        .map_err(|_| "a hook was registered already")?;

    let unknown = post(&d, &default, json!({ "content": "@nobody hi" })).await?;
    let names = vec!["Dev".to_owned(), "Reviewer".to_owned()];
    assert_eq!(
        unknown.route,
        ChatRoute::UnknownMention {
            available_names: names
        }
    );
    assert!(!unknown.dispatched);
    let uri = format!("/api/chats/{default}/messages");
    let listed: ChatMessagesResponse = ok(&d, Method::GET, &uri, Value::Null).await?;
    let [user, note] = listed.messages.as_slice() else {
        return Err(format!("the message and a note expected: {:?}", listed.messages).into());
    };
    assert_eq!(user, &unknown.message);
    assert_eq!(
        (note.role, note.in_reply_to.as_ref()),
        (ChatRole::System, Some(&user.id))
    );
    assert!(note.content.contains("Dev, Reviewer"), "{}", note.content);
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invocations")
        .fetch_one(&pool)
        .await?;
    assert_eq!(runs, 0, "nobody was started");

    let failed = post(&d, &default, json!({ "content": "@dev: please fail" })).await?;
    let consult = ChatRoute::DirectConsult {
        node_id: NodeId::from("n_Dev"),
        agent_id: AgentId::from("agt_Dev"),
        question: "please fail".to_owned(),
    };
    assert_eq!((&failed.route, failed.dispatched), (&consult, false));
    let body = json!({ "content": "hello", "active_card_id": "crd_1" });
    let asked = post(&d, &default, body).await?;
    let responder = ChatRoute::DefaultResponder {
        agent_id: Some(AgentId::from("agt_lead")),
    };
    assert_eq!((&asked.route, asked.dispatched), (&responder, true));

    let calls = std::mem::take(&mut *recorder.calls.lock().map_err(|_| "poisoned")?);
    let seen: Vec<_> = (calls.iter())
        .map(|(req, committed)| {
            (
                req.session_id.as_str(),
                &req.message,
                &req.route,
                req.active_card_id.clone(),
                *committed,
            )
        })
        .collect();
    let expected = [
        (sid.as_str(), &failed.message, &consult, None, 2),
        (
            sid.as_str(),
            &asked.message,
            &responder,
            Some(CardId::from("crd_1")),
            2,
        ),
    ];
    assert_eq!(seen, expected, "once per message, after its commit");
    d.shutdown().await;
    Ok(())
}
