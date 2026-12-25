#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The chat's tool server over a daemon with no CLI, tickets issued directly: a worker's ticket
//! and a coordinator's are each refused on the other's endpoint, only declared commands are
//! offered, the commands act as the user (a card is the user's), every change leaves one
//! `System` note in reply to the message answered, and forbidden, undeclared or unserved
//! commands are refused with where the user does them.

mod support;

use std::time::Duration;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentToolName, ArtifactRecord, ArtifactType, Blake3Hash, BoardColumn,
    COORDINATOR_NODE_ID, CardId, ChatId, ChatMessageId, CoordinatorCommandKind as Kind,
    CoordinatorForbiddenAction, EventFilter, EventPayload, EventStore, InvocationDetailResponse,
    NodeId, OutputContract, PauseReason, RunId, RunTicket, SessionEvent, SessionId, ToolCallRecord,
    ToolGrantSet, TurnId, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext,
    coordinator_tools::{CHANGES_MAX, COORDINATOR_MCP_PATH, CoordinatorChatRef, CoordinatorScope},
};
use flow_engine::{coordinator_rules::forbidden_action_direction, default_chat_id};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    _data: TempDir,
    ws: TempDir,
    d: RunningDaemon,
    sid: SessionId,
    asked: ChatMessageId,
}

/// A request as the app's screens send it (with `Origin`), or as a CLI's tool bridge sends a
/// ticket (without one). A null body is a `GET`.
async fn send(
    f: &Fixture,
    uri: &str,
    ticket: Option<&RunTicket>,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let method = if body.is_null() {
        Method::GET
    } else {
        Method::POST
    };
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, f.d.addr().to_string());
    req = match ticket {
        Some(ticket) => req.header(header::AUTHORIZATION, format!("Bearer {}", ticket.expose())),
        None => req.header(header::ORIGIN, f.d.origin()),
    };
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp =
        f.d.router()
            .oneshot(
                req.header(header::CONTENT_TYPE, "application/json")
                    .body(body)?,
            )
            .await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn api(f: &Fixture, uri: &str, body: Value) -> TestResult<Value> {
    let (status, value) = send(f, uri, None, body).await?;
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {value}").into());
    }
    Ok(value)
}

async fn session(f: &Fixture) -> TestResult<Value> {
    api(f, &format!("/api/sessions/{}", f.sid), Value::Null).await
}

async fn rpc(
    f: &Fixture,
    path: &str,
    t: &RunTicket,
    method: &str,
    params: Value,
) -> TestResult<(StatusCode, Value)> {
    send(
        f,
        path,
        Some(t),
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
    )
    .await
}

/// One command: the tool's structured answer and whether it is an error.
async fn tool(f: &Fixture, t: &RunTicket, name: &str, args: Value) -> TestResult<(Value, bool)> {
    let (status, body) = rpc(
        f,
        COORDINATOR_MCP_PATH,
        t,
        "tools/call",
        json!({ "name": name, "arguments": args }),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{name}: {body}");
    Ok((
        body["result"]["structuredContent"].clone(),
        body["result"]["isError"] == json!(true),
    ))
}

/// A daemon whose user is named Ada, a session with no flow and the user's message in its chat.
async fn fixture() -> TestResult<Fixture> {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    std::fs::write(
        data.path().join("settings.json"),
        r#"{"profile":{"display_name":" Ada "}}"#,
    )?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    // The commands are called with tickets made here: nobody answers the fixture's message.
    d.state().set_chat_dispatch(None);
    let mut f = Fixture {
        _data: data,
        ws,
        d,
        sid: SessionId::new(""),
        asked: ChatMessageId::from(""),
    };
    let project = api(
        &f,
        "/api/projects",
        json!({ "name": "P", "description": "", "root_path": f.ws.path() }),
    )
    .await?;
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false, "turns": [] });
    f.sid = SessionId::new(
        api(&f, "/api/sessions", body).await?["id"]
            .as_str()
            .ok_or("no session id")?,
    );
    let posted = api(
        &f,
        &format!("/api/chats/{}/messages", default_chat_id(&f.sid)),
        json!({ "content": "hi" }),
    )
    .await?;
    f.asked = ChatMessageId::from(posted["message"]["id"].as_str().ok_or("no message id")?);
    Ok(f)
}

fn context(f: &Fixture) -> ToolContext {
    ToolContext {
        invocation_id: "inv_c".into(),
        run_id: RunId::new("run_c"),
        node_id: NodeId::new(COORDINATOR_NODE_ID),
        kind: InvocationKind::Consult,
        session_id: Some(f.sid.clone()),
        turn_id: None,
        card_id: None,
        workspace_root: f.ws.path().to_path_buf(),
        working_dir: f.ws.path().to_path_buf(),
        asset_worker: None,
        grants: ToolGrantSet::default(),
        output_contract: OutputContract::Any,
    }
}

/// A scope on the fixture's thread in `chat`, its reply having made `made` changes already.
fn scope_in(f: &Fixture, chat: ChatId, commands: &[Kind], made: u32) -> CoordinatorScope {
    let (sid, asked) = (f.sid.clone(), f.asked.clone());
    let chat = Some(CoordinatorChatRef {
        chat_id: chat,
        in_reply_to: asked,
    });
    CoordinatorScope::new(sid, chat, commands.to_vec(), made)
}

fn scope(f: &Fixture, commands: &[Kind]) -> CoordinatorScope {
    scope_in(f, default_chat_id(&f.sid), commands, 0)
}

fn issue(f: &Fixture, scope: CoordinatorScope) -> TestResult<RunTicket> {
    let service = &f.d.state().tool_service;
    let issued = service.issue_coordinator(context(f), scope, Duration::from_secs(60));
    Ok(issued.ok_or("no ticket issued")?)
}

fn coordinator(f: &Fixture, commands: &[Kind]) -> TestResult<RunTicket> {
    issue(f, scope(f, commands))
}

/// A refusal's words.
fn reason(answer: &Value) -> &str {
    answer["reason"].as_str().unwrap_or_default()
}

fn artifact(id: &str, session: &str, name: &str) -> ArtifactRecord {
    ArtifactRecord {
        id: id.to_owned(),
        session_id: SessionId::new(session),
        turn_id: TurnId::new("trn_1"),
        card_id: None,
        chat_id: None,
        invocation_id: None,
        producer: "n".to_owned(),
        iteration: 1,
        name: name.to_owned(),
        relative_path: name.to_owned(),
        artifact_type: ArtifactType::Plan,
        mime: "text/markdown".to_owned(),
        blake3_hash: Blake3Hash::new(""),
        size_bytes: 0,
        created_at_utc_ms: 1,
    }
}

/// The `System` messages of the session's chat, each checked to answer the user's message and
/// to name the run whose command wrote it.
async fn notes(f: &Fixture) -> TestResult<Vec<String>> {
    let listed = api(
        f,
        &format!("/api/chats/{}/messages", default_chat_id(&f.sid)),
        Value::Null,
    )
    .await?;
    let system = listed["messages"]
        .as_array()
        .ok_or("no messages")?
        .iter()
        .filter(|m| m["role"] == "system");
    system
        .map(|m| {
            assert_eq!(m["in_reply_to"], json!(f.asked.as_str()));
            assert_eq!(m["invocation_id"], json!("inv_c"));
            Ok(m["content"].as_str().unwrap_or_default().to_owned())
        })
        .collect()
}

/// Acceptance: a scope with no chat (a run that answers no chat message) changes the session
/// as any other and posts no note; the command's answer still says what was done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_with_no_chat_posts_no_note() -> TestResult {
    let f = fixture().await?;
    let t = issue(
        &f,
        CoordinatorScope::new(f.sid.clone(), None, vec![Kind::CreateCard], 0),
    )?;
    let (answer, refused) = tool(&f, &t, "create_card", json!({ "title": "Quiet" })).await?;
    assert!(!refused && answer.to_string().contains("Quiet"), "{answer}");
    assert_eq!(
        session(&f).await?["cards"].as_array().map_or(0, Vec::len),
        1
    );
    assert!(notes(&f).await?.is_empty());
    let logged: Vec<ToolCallRecord> =
        serde_json::from_value(api(&f, "/api/invocations/inv_c/tool-calls", Value::Null).await?)?;
    assert_eq!(
        logged
            .iter()
            .map(|c| (c.seq, c.coordinator_command.as_deref(), c.is_error))
            .collect::<Vec<_>>(),
        [(1, Some("create_card"), false)]
    );
    Ok(())
}

/// Acceptance 1 and 2: isolation both ways; `tools/list` is the declared commands served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tickets_are_refused_on_each_others_endpoint_and_only_declared_commands_are_offered()
-> TestResult {
    let f = fixture().await?;
    let worker =
        f.d.state()
            .tool_service
            .issue(context(&f), Duration::from_secs(60));
    let chat = coordinator(&f, &Kind::ALL)?;
    for (path, ticket, status) in [
        (COORDINATOR_MCP_PATH, &worker, StatusCode::UNAUTHORIZED),
        ("/mcp", &chat, StatusCode::UNAUTHORIZED),
        ("/mcp", &worker, StatusCode::OK),
        (COORDINATOR_MCP_PATH, &chat, StatusCode::OK),
    ] {
        assert_eq!(
            rpc(&f, path, ticket, "tools/list", json!({})).await?.0,
            status,
            "{path}"
        );
    }
    // `resume_session` is not served, even when declared.
    let every = [
        "session_state",
        "read_artifact",
        "pause_session",
        "create_card",
        "return_card_to_backlog",
        "request_cards_step",
    ];
    for (declared, offered) in [
        (&Kind::ALL[..], &every[..]),
        (
            &[Kind::CreateCard, Kind::SessionState][..],
            &["session_state", "create_card"][..],
        ),
    ] {
        let (_, body) = rpc(
            &f,
            COORDINATOR_MCP_PATH,
            &coordinator(&f, declared)?,
            "tools/list",
            json!({}),
        )
        .await?;
        let names: Vec<&str> = body["result"]["tools"]
            .as_array()
            .ok_or("no tools")?
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, offered);
    }
    f.d.state().tool_service.revoke(&chat);
    assert_eq!(
        rpc(&f, COORDINATOR_MCP_PATH, &chat, "tools/list", json!({}))
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    Ok(())
}

/// Acceptance 3: the commands through the session and card handlers, the card in Backlog by the
/// user, reads limited to the session (never a credentials file, a file over 1 MiB or bytes that
/// are not text), one `System` note per change and none for a pause that changed nothing, a
/// refused Resume or a refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_commands_act_as_the_user_and_each_change_leaves_one_note() -> TestResult {
    let f = fixture().await?;
    let store = f.d.state().workspaces.open(f.ws.path()).await?;
    let assets = store.paths().assets.clone();
    for (id, session) in [("art_mine", f.sid.as_str()), ("art_other", "ses_other")] {
        let record = artifact(id, session, &format!("{id}.md"));
        (store.db())
            .store_text_with_64k_offload(&assets, record, "# Plan")
            .await?;
    }
    let t = coordinator(&f, &Kind::ALL)?;

    // The card keeps its title as written and lands as an unaccepted chat draft (`chat_draft: true`).
    let title = "Write\n\nthe docs";
    let args = json!({ "title": title, "acceptance_criteria": ["Has a README", " "] });
    assert!(!tool(&f, &t, "create_card", args).await?.1);
    let card = session(&f).await?["cards"][0].clone();
    assert_eq!(
        (
            &card["author_name"],
            &card["column"],
            &card["acceptance_criteria"],
            &card["title"],
            &card["chat_draft"],
        ),
        (
            &json!("Ada"),
            &json!("Backlog"),
            &json!("Has a README"),
            &json!(title),
            &json!(true),
        )
    );
    let code = card["code"].as_str().ok_or("no code")?.to_owned();

    let (state, error) = tool(&f, &t, "session_state", json!({})).await?;
    assert!(!error);
    assert_eq!(
        (
            &state["cards"][0]["code"],
            &state["cards"][0]["chat_draft"],
            &state["artifacts"],
        ),
        (
            &json!(code),
            &json!(true),
            &json!([{ "id": "art_mine", "name": "art_mine.md", "type": "plan" }])
        )
    );
    let read = |id: &str| json!({ "artifact_id": id });
    assert_eq!(
        tool(&f, &t, "read_artifact", read("art_mine")).await?.0["text"],
        "# Plan"
    );
    assert!(tool(&f, &t, "read_artifact", read("art_other")).await?.1);

    let big = "a".repeat(1024 * 1024 + 1);
    for (id, name, text) in [
        ("art_env", ".env.local", "A=1"),
        ("art_big", "big.md", big.as_str()),
    ] {
        let record = artifact(id, f.sid.as_str(), name);
        (store.db())
            .store_text_with_64k_offload(&assets, record, text)
            .await?;
    }
    let png = json!({ "name": "logo.png", "path": "data:image/png;base64,iVBORw0KGgo=",
        "kind": "Image" });
    let posted = api(
        &f,
        &format!("/api/chats/{}/messages", default_chat_id(&f.sid)),
        json!({ "content": "the logo", "attachments": [png] }),
    )
    .await?;
    let png = posted["message"]["attachment_ids"][0]
        .as_str()
        .ok_or("no attachment")?;
    for (id, words) in [
        ("art_env", "is never read"),
        ("art_big", "is 1048577 bytes"),
        (png, "is not text"),
    ] {
        let (answer, error) = tool(&f, &t, "read_artifact", read(id)).await?;
        assert!(error && reason(&answer).contains(words), "{id}: {answer}");
    }

    // Paused once; asked again, it is a read that changes nothing.
    assert!(!tool(&f, &t, "pause_session", json!({})).await?.1);
    assert_eq!(session(&f).await?["pause_reason"]["reason"], json!("user"));
    let (again, error) = tool(&f, &t, "pause_session", json!({})).await?;
    let already = "The session is already paused; nothing was changed.";
    assert_eq!((again["text"].as_str(), error), (Some(already), false));
    // Only the person resumes: refused although declared, and the session stays paused.
    let (answer, error) = tool(&f, &t, "resume_session", json!({})).await?;
    let place = "Resume, in the session's controls";
    assert!(error && reason(&answer).contains(place), "{answer}");
    assert_eq!(session(&f).await?["status"], json!("Paused"));

    let card_id = CardId::new(card["id"].as_str().ok_or("no card id")?);
    // Decision 1B: returning an `InProgress` running card stages `pending_chat_return` without
    // cutting or moving the card; returning a non-running `Blocked` card returns it directly.
    support::set_card_column(&store, &f.sid, &card_id, BoardColumn::InProgress).await?;
    let back = |code: &str| json!({ "card_code": code, "comment": "Wait on spec" });
    let lower = code.to_lowercase();
    assert!(
        !tool(&f, &t, "return_card_to_backlog", back(&lower))
            .await?
            .1
    );
    assert_eq!(
        (
            &session(&f).await?["cards"][0]["column"],
            &session(&f).await?["cards"][0]["pending_chat_return"],
        ),
        (&json!("InProgress"), &json!("Wait on spec"))
    );
    support::set_card_column(&store, &f.sid, &card_id, BoardColumn::Blocked).await?;
    assert!(
        !tool(
            &f,
            &t,
            "return_card_to_backlog",
            json!({ "card_code": &lower })
        )
        .await?
        .1
    );
    assert_eq!(
        (
            &session(&f).await?["cards"][0]["column"],
            &session(&f).await?["cards"][0]["pending_chat_return"],
        ),
        (&json!("Backlog"), &Value::Null)
    );
    assert!(
        tool(&f, &t, "return_card_to_backlog", back("C-99"))
            .await?
            .1
    );

    let added = format!(
        "Added draft card {code} to the Backlog from the chat (accept it on the Board to run): Write the docs"
    );
    let ask_return = format!(
        "Asked to return running card {code} to the Backlog from the chat — confirm on the Board before stopping its work."
    );
    let returned = format!("Returned card {code} to the Backlog from the chat.");
    let paused = "Paused the session from the chat. Work already started finishes first.";
    assert_eq!(
        notes(&f).await?,
        [
            added.as_str(),
            paused,
            ask_return.as_str(),
            returned.as_str()
        ]
    );
    Ok(())
}

/// Acceptance 2: what stays the user's own action, an undeclared command, a command this server
/// does not run (declared or not), a request without a ticket and an unknown tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forbidden_and_undeclared_commands_are_refused_with_where_the_user_does_them() -> TestResult
{
    let f = fixture().await?;
    let t = coordinator(&f, &[Kind::SessionState])?;
    for action in CoordinatorForbiddenAction::ALL {
        let (answer, error) = tool(&f, &t, action.wire_name(), json!({})).await?;
        assert!(error, "{action:?}");
        assert_eq!(answer["reason"], forbidden_action_direction(action));
    }
    let cards = coordinator(&f, &[Kind::RequestCardsStep])?;
    for (ticket, name, args, words) in [
        (
            &t,
            "pause_session",
            json!({}),
            "Pause, in the session's controls",
        ),
        (
            &t,
            "resume_session",
            json!({}),
            "Resume, in the session's controls",
        ),
        (
            &t,
            "request_cards_step",
            json!({ "request": "more" }),
            "the session's Board",
        ),
        (
            &cards,
            "request_cards_step",
            json!({ "request": "more" }),
            "no enabled cards-producing step",
        ),
    ] {
        let (answer, error) = tool(&f, ticket, name, args).await?;
        assert!(error && reason(&answer).contains(words), "{name}: {answer}");
    }
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "pause_session" } });
    let (status, _) = send(&f, COORDINATOR_MCP_PATH, None, call).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, body) = rpc(
        &f,
        COORDINATOR_MCP_PATH,
        &t,
        "tools/call",
        json!({ "name": "rm" }),
    )
    .await?;
    assert_eq!(body["error"]["code"], json!(-32601));
    assert!(notes(&f).await?.is_empty());
    assert_eq!(session(&f).await?["pause_reason"], Value::Null);
    Ok(())
}

/// A ticket makes at most [`CHANGES_MAX`] changes: a refused change gives its change back, a
/// read takes none, the one past the limit changes nothing. A change whose note cannot be stored
/// says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ticket_makes_at_most_its_changes_and_says_when_a_note_was_not_stored() -> TestResult {
    let f = fixture().await?;
    let commands = [
        Kind::SessionState,
        Kind::CreateCard,
        Kind::ReturnCardToBacklog,
    ];
    let last = scope_in(&f, default_chat_id(&f.sid), &commands, CHANGES_MAX - 1);
    let t = issue(&f, last)?;
    let card = |title: &str| json!({ "title": title });
    let unknown = json!({ "card_code": "C-99" });
    assert!(tool(&f, &t, "return_card_to_backlog", unknown).await?.1);
    assert!(!tool(&f, &t, "create_card", card("A")).await?.1);
    let (answer, error) = tool(&f, &t, "create_card", card("B")).await?;
    let limit = format!("already made {CHANGES_MAX} changes");
    assert!(error && reason(&answer).contains(&limit), "{answer}");
    assert!(!tool(&f, &t, "session_state", json!({})).await?.1);
    assert_eq!(
        session(&f).await?["cards"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(notes(&f).await?.len(), 1);

    let lost = scope_in(&f, ChatId::from("cht_none"), &commands, 0);
    let (answer, error) = tool(&f, &issue(&f, lost)?, "create_card", card("C")).await?;
    let text = answer["text"].as_str().unwrap_or_default();
    assert!(!error && text.ends_with("could not be stored."), "{answer}");
    assert_eq!(
        session(&f).await?["cards"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(notes(&f).await?.len(), 1);
    Ok(())
}

/// Acceptance 1..5: every call on `/api/orchestrator/mcp` (reads, changes, undeclared/unserved/
/// forbidden refusals, handler errors and unknown tools) writes one `tool_calls` row and one
/// `ToolCalled`/`ToolReturned` event pair under `ctx.invocation_id`; session events keep the user
/// as actor alongside the `System` chat notes; and secret-shaped arguments are scrubbed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_command_and_refusal_is_logged_under_the_invocation_with_secrets_scrubbed()
-> TestResult {
    let f = fixture().await?;
    let declared = [
        Kind::SessionState,
        Kind::PauseSession,
        Kind::CreateCard,
        Kind::ReturnCardToBacklog,
    ];
    let t = coordinator(&f, &declared)?;
    let (secret_key, secret_var) = (
        "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
        "a1a1a1a1a1a1a1a1a1a1",
    );
    let ctrl_key = "sk-\u{0007}ant-api03-abcdefghijklmnopqrstuvwxyz0123456789";
    let pem_body = "b3BlbnNzaC1rZXktdjEAAAAAQyNTUxOQAAACD";
    let split_pem_body = "MIIEpAIBAAKCAQEA7splitPemBodyLine999";
    let pem = format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\n{pem_body}\n-----END OPENSSH PRIVATE KEY-----"
    );
    let store = f.d.state().workspaces.open(f.ws.path()).await?;

    assert!(!tool(&f, &t, "session_state", json!({})).await?.1);
    assert!(
        !tool(&f, &t, "create_card", json!({ "title": "Ship it" }))
            .await?
            .1
    );
    let created = session(&f).await?["cards"][0].clone();
    assert_eq!(created["author_name"], json!("Ada"));
    let card_id = CardId::new(created["id"].as_str().ok_or("no card id")?);
    let card_code = created["code"].as_str().ok_or("no code")?.to_owned();
    support::set_card_column(&store, &f.sid, &card_id, BoardColumn::Blocked).await?;

    for (name, args, is_err) in [
        (
            "return_card_to_backlog",
            json!({ "card_code": card_code }),
            false,
        ),
        ("pause_session", json!({}), false),
        ("read_artifact", json!({ "artifact_id": "art_1" }), true),
        ("approve", json!({}), true),
        ("resume_session", json!({}), true),
        (
            "create_card",
            json!({ "title": "Leak", "brief": format!("token {secret_key} {ctrl_key}") }),
            true,
        ),
        (
            "create_card",
            json!({
                "title": "Split PEM",
                "acceptance_criteria": [
                    "-----BEGIN OPENSSH PRIVATE KEY-----",
                    split_pem_body,
                    "-----END OPENSSH PRIVATE KEY-----",
                ],
            }),
            true,
        ),
        (
            "return_card_to_backlog",
            json!({ "card_code": "C-99", "comment": pem, "OPENAI_API_KEY": secret_var }),
            true,
        ),
    ] {
        assert_eq!(tool(&f, &t, name, args).await?.1, is_err, "{name}");
    }
    let (_, unknown_rpc) = rpc(
        &f,
        COORDINATOR_MCP_PATH,
        &t,
        "tools/call",
        json!({ "name": "rm", "arguments": { "GITHUB_TOKEN": secret_var } }),
    )
    .await?;
    assert_eq!(unknown_rpc["error"]["code"], json!(-32601));

    let calls: Vec<ToolCallRecord> =
        serde_json::from_value(api(&f, "/api/invocations/inv_c/tool-calls", Value::Null).await?)?;
    let approve_why = forbidden_action_direction(CoordinatorForbiddenAction::Approve);
    let expected = [
        (1_u32, "session_state", false, ""),
        (2, "create_card", false, "Added draft card"),
        (3, "return_card_to_backlog", false, "Returned card"),
        (4, "pause_session", false, "Paused the session"),
        (5, "read_artifact", true, "not given the read_artifact"),
        (6, "approve", true, approve_why),
        (
            7,
            "resume_session",
            true,
            "Resume, in the session's controls",
        ),
        (8, "create_card", true, "zero-credential policy"),
        (9, "create_card", true, "zero-credential policy"),
        (10, "return_card_to_backlog", true, "has no card C-99"),
        (11, "rm", true, "Unknown tool 'rm'"),
    ];
    assert_eq!(calls.len(), expected.len());
    for (rec, (seq, cmd, is_err, snippet)) in calls.iter().zip(expected) {
        assert_eq!(
            (
                rec.seq,
                rec.tool,
                rec.coordinator_command.as_deref(),
                rec.is_error
            ),
            (seq, AgentToolName::CoordinatorCommand, Some(cmd), is_err),
        );
        assert!(
            rec.result_preview.contains(snippet),
            "{}",
            rec.result_preview
        );
    }

    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, iteration, is_demo, succeeded,
            started_at_utc_ms, duration_ms, input_tokens, output_tokens, incomplete_metrics)
         VALUES ('inv_c', 'run_c', '_coordinator', 'agt_c', 1, 0, 1, 1, 2, 0, 0, 0)",
    )
    .execute(store.db().pool())
    .await?;
    let detail: InvocationDetailResponse =
        serde_json::from_value(api(&f, "/api/invocations/inv_c", Value::Null).await?)?;
    assert_eq!(
        detail
            .tool_calls
            .iter()
            .map(|c| (c.seq, c.coordinator_command.as_deref(), c.is_error))
            .collect::<Vec<_>>(),
        expected
            .iter()
            .map(|(seq, cmd, err, _)| (*seq, Some(*cmd), *err))
            .collect::<Vec<_>>(),
    );

    let filter = EventFilter {
        session_id: Some(f.sid.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 500).await?;
    let (mut called, mut returned, mut saw_move, mut saw_pause) =
        (Vec::new(), Vec::new(), false, false);
    for ev in &events {
        let EventPayload::Session(se) = &ev.payload else {
            continue;
        };
        if let SessionEvent::ToolCalled {
            invocation_id,
            seq,
            tool,
            ..
        } = se
            && invocation_id == "inv_c"
        {
            assert_eq!(*tool, AgentToolName::CoordinatorCommand);
            called.push(*seq);
        } else if let SessionEvent::ToolReturned {
            invocation_id,
            seq,
            tool,
            is_error,
            ..
        } = se
            && invocation_id == "inv_c"
        {
            assert_eq!(*tool, AgentToolName::CoordinatorCommand);
            returned.push((*seq, *is_error));
        } else if let SessionEvent::CardMoved {
            by,
            to: BoardColumn::Backlog,
            ..
        } = se
        {
            assert_eq!(*by, Actor::User);
            saw_move = true;
        } else if let SessionEvent::SessionPausing {
            reason: PauseReason::User,
            ..
        }
        | SessionEvent::SessionPaused {
            reason: PauseReason::User,
        } = se
        {
            saw_pause = true;
        }
    }
    assert_eq!(called, (1..=11).collect::<Vec<_>>());
    assert_eq!(
        returned,
        expected
            .iter()
            .map(|(s, _, e, _)| (*s, *e))
            .collect::<Vec<_>>()
    );
    assert!(saw_move && saw_pause && notes(&f).await?.len() == 3);

    let dump = format!(
        "{}\n{}",
        serde_json::to_string(&calls)?,
        serde_json::to_string(&events)?
    );
    for secret in [
        secret_key,
        "abcdefghijklmnopqrstuvwxyz0123456789",
        secret_var,
        pem_body,
        split_pem_body,
        "PRIVATE KEY",
    ] {
        assert!(!dump.contains(secret), "leaked '{secret}'");
    }
    for idx in [7, 8, 9] {
        assert!(
            calls[idx]
                .args_json
                .contains(flow_engine::SECRET_REMOVED_MARK)
        );
    }
    Ok(())
}

#[cfg(unix)]
mod cards_step {
    use std::{
        num::NonZeroU32,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        sync::Arc,
        time::{Duration, Instant},
    };

    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode, header},
    };
    use flow_contracts::{
        AgentId, AgentProfile, AgentRuntimeConfig, ChatMessageId, CoordinatorCommandKind as Kind,
        CreateAgentProfileRequest, HarnessId, InvocationBudgets, InvocationRecord, OutputContract,
        RunTicket, SessionId, ToolPermissions, harness::AdapterErrorClass,
        session_runtime::InvocationKind,
    };
    use flow_daemon::{
        DaemonConfig,
        coordinator_tools::{CHANGES_MAX, CoordinatorScope},
        start_daemon_with_detector,
    };
    use flow_engine::default_chat_id;
    use flow_harnesses::HostCliProviderDetector;
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::{
        Fixture, TestResult, api, coordinator, issue, notes, reason, send, session, support, tool,
    };

    fn install_claude_shim(bin: &Path, ctl: &Path, rec: &Path) -> TestResult {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let fixture =
            std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
        let (fixture, ctl, rec) = (fixture.display(), ctl.display(), rec.display());
        let script = format!(
            r#"#!/usr/bin/env sh
if [ -z "$FLOW_NODE_ID" ]; then exec node '{fixture}' --provider 'claude' "$@"; fi
export FAKE_CLI_NO_DELIVERABLE=1
[ -f '{ctl}/claude.env' ] && . '{ctl}/claude.env'
r='{rec}/claude.rec'
cat > "$r.stdin"
{{
  echo "PID $$"
  echo "PWD $(pwd)"
  echo "NODE $FLOW_NODE_ID"
  for a in "$@"; do echo "ARG $a"; done
}} > "$r.tmp"
mv "$r.tmp" "$r"
exec node '{fixture}' --provider 'claude' "$@" < "$r.stdin"
"#
        );
        let shim = bin.join("claude");
        std::fs::write(&shim, script)?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    struct CliFixture {
        _bin_root: TempDir,
        ctl: PathBuf,
        rec: PathBuf,
        f: Fixture,
    }

    impl CliFixture {
        fn script(&self, env: &[(&str, String)]) -> TestResult {
            let lines: Vec<String> = env
                .iter()
                .map(|(k, v)| format!("export {k}='{}'", v.replace('\'', "'\\''")))
                .collect();
            std::fs::write(self.ctl.join("claude.env"), lines.join("\n"))?;
            Ok(())
        }
    }

    async fn cli_fixture() -> TestResult<CliFixture> {
        let (data, ws, bin_root) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        let (bin, ctl, rec) = (
            bin_root.path().join("bin"),
            bin_root.path().join("ctl"),
            bin_root.path().join("rec"),
        );
        for dir in [&bin, &ctl, &rec] {
            std::fs::create_dir_all(dir)?;
        }
        install_claude_shim(&bin, &ctl, &rec)?;
        std::fs::write(
            data.path().join("settings.json"),
            r#"{"profile":{"display_name":"Ada"}}"#,
        )?;
        let detector =
            HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_millis(1_500));
        let config = DaemonConfig {
            data_dir: data.path().to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
        d.state().set_chat_dispatch(None);
        let mut f = Fixture {
            _data: data,
            ws,
            d,
            sid: SessionId::new(""),
            asked: ChatMessageId::from(""),
        };
        let project = api(
            &f,
            "/api/projects",
            json!({ "name": "P", "description": "", "root_path": f.ws.path() }),
        )
        .await?;
        let body = json!({
            "project_id": project["id"],
            "title": "S",
            "brief": "Build an observability service",
            "yolo_enabled": false,
            "turns": []
        });
        f.sid = SessionId::new(
            api(&f, "/api/sessions", body).await?["id"]
                .as_str()
                .ok_or("no session id")?,
        );
        let posted = api(
            &f,
            &format!("/api/chats/{}/messages", default_chat_id(&f.sid)),
            json!({ "content": "Give us more cards" }),
        )
        .await?;
        f.asked = ChatMessageId::from(posted["message"]["id"].as_str().ok_or("no message id")?);
        Ok(CliFixture {
            _bin_root: bin_root,
            ctl,
            rec,
            f,
        })
    }

    async fn create_agent(
        f: &Fixture,
        name: &str,
        contract: OutputContract,
    ) -> TestResult<AgentId> {
        let req = CreateAgentProfileRequest {
            project_id: None,
            name: name.to_owned(),
            role: "Worker".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: None,
                system_prompt: "Follow your output contract.".to_owned(),
                main_prompt: String::new(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: true,
                    web: true,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: contract,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(59),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: None,
            loop_guard: None,
        };
        let created = api(f, "/api/agents", serde_json::to_value(req)?).await?;
        Ok(serde_json::from_value::<AgentProfile>(created)?.id)
    }

    async fn attach_session_flow_id(f: &Fixture, mut flow: Value) -> TestResult {
        flow["is_template"] = json!(true);
        let flow_id = flow["flow_id"].as_str().ok_or("no flow_id")?.to_owned();
        let dir = f.d.state().data_dir.join("flow-templates");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join(format!("{flow_id}.json")),
            serde_json::to_string_pretty(&flow)?,
        )?;
        let store = f.d.state().workspaces.open(f.ws.path()).await?;
        sqlx::query(
            "UPDATE sessions SET flow_id = ?1, session_json = json_set(session_json, '$.flow_id', ?1) WHERE id = ?2",
        )
            .bind(&flow_id)
            .bind(f.sid.as_str())
            .execute(store.db().pool())
            .await?;
        Ok(())
    }

    async fn attach_launch_flow(f: &Fixture, flow: Value) -> TestResult {
        let launch = json!({
            "flow": flow,
            "skipped_step_ids": [],
            "launched_at_utc_ms": 1
        });
        let store = f.d.state().workspaces.open(f.ws.path()).await?;
        sqlx::query("UPDATE sessions SET launch_snapshot_json = ?1 WHERE id = ?2")
            .bind(launch.to_string())
            .bind(f.sid.as_str())
            .execute(store.db().pool())
            .await?;
        Ok(())
    }

    fn flow_json(turns: Value, agents: Value) -> Value {
        let at = json!({ "x": 0.0, "y": 0.0 });
        let anchor = |id: &str| json!({ "node_id": id, "label": id, "position": at });
        json!({
            "schema_version": 1,
            "flow_id": "flw_custom",
            "name": "Custom",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": anchor("start"),
            "end_node": anchor("end"),
            "turns": turns,
            "agents": agents,
            "inputs": [],
            "loops": [],
            "connections": []
        })
    }

    async fn wait_for_notes(f: &Fixture, count: usize) -> TestResult<Vec<String>> {
        let started = Instant::now();
        loop {
            let current = notes(f).await?;
            if current.len() >= count {
                return Ok(current);
            }
            if started.elapsed() > Duration::from_secs(20) {
                return Err(format!("expected {count} notes, got {current:?}").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn session_invocations(f: &Fixture) -> TestResult<Vec<InvocationRecord>> {
        let raw = api(
            f,
            &format!("/api/sessions/{}/invocations", f.sid),
            Value::Null,
        )
        .await?;
        Ok(serde_json::from_value(raw)?)
    }

    fn process_alive(pid: &str) -> TestResult<bool> {
        Ok(flow_harnesses::is_process_alive(pid.parse()?))
    }

    /// Acceptance 1, 2, 3: `request_cards_step` discovers the cards-producing step by output
    /// contract (never by agent or step name, skipping disabled nodes), answers immediately, runs
    /// that step's agent as a read-only work invocation in the session's base workspace, keeps a
    /// draft whose key was masked before it was read (with the mark), deduplicates by title and
    /// code so no card is created twice, puts the new cards in Backlog, and posts a `System` chat
    /// message when they arrive.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn request_cards_step_discovers_by_contract_runs_in_base_workspace_and_deduplicates_into_backlog()
    -> TestResult {
        let cf = cli_fixture().await?;
        let f = &cf.f;
        let text_agent = create_agent(
            f,
            "Orbital",
            OutputContract::Text {
                expected_files: Vec::new(),
            },
        )
        .await?;
        let cards_agent = create_agent(
            f,
            "Zebra",
            OutputContract::Cards {
                placeholder_note: None,
            },
        )
        .await?;
        let at = json!({ "x": 0.0, "y": 0.0 });
        let flow = flow_json(
            json!([
                { "id": "s_alpha", "order_index": 1, "title": "Alpha", "description": "" },
                { "id": "s_beta", "order_index": 2, "title": "Beta", "description": "" }
            ]),
            json!([
                { "node_id": "n_alpha", "label": "Alpha", "agent_id": text_agent, "turn_id": "s_alpha", "position": at, "enabled": true },
                { "node_id": "n_alpha_off", "label": "Off", "agent_id": cards_agent, "turn_id": "s_alpha", "position": at, "enabled": false },
                { "node_id": "n_beta", "label": "Beta", "agent_id": cards_agent, "turn_id": "s_beta", "position": at, "enabled": true }
            ]),
        );
        attach_session_flow_id(f, flow).await?;

        let t: RunTicket = coordinator(f, &[Kind::CreateCard, Kind::RequestCardsStep])?;
        assert!(
            !tool(f, &t, "create_card", json!({ "title": "Initial setup" }))
                .await?
                .1
        );
        let initial_code = session(f).await?["cards"][0]["code"]
            .as_str()
            .ok_or("no initial code")?
            .to_owned();

        let secret = format!("{}-test-12345-{}", "sk", "a".repeat(24));
        // "Bearer" and a plain word is a sentence; a token after it (a digit in it) is masked.
        let bearer = format!("{}{}", "abcdefghijklmnop", 7 * 11);
        let payload = json!([
            { "title": "Add health check", "brief": "Expose /healthz" },
            { "title": "  add   HEALTH check ", "brief": "Duplicate title in same batch" },
            { "title": "Initial setup", "brief": "Already on the board by title" },
            { "code": initial_code, "title": "Attempted overwrite", "brief": "Reused code" },
            { "title": "Leaked card", "brief": format!("Uses {secret}") },
            { "title": "Add metrics", "brief": "Expose counters", "acceptance_criteria": ["Counter exists"] },
            { "title": "Add Bearer authentication to the API", "brief": format!("Send Bearer {bearer}") }
        ]);
        cf.script(&[
            ("FAKE_CLI_SLEEP_MS", "350".to_owned()),
            ("FAKE_CLI_RESULT_TEXT", payload.to_string()),
        ])?;

        // Answers at once while the background work run is still sleeping.
        let (immediate, is_err) = tool(
            f,
            &t,
            "request_cards_step",
            json!({ "request": "health and metrics" }),
        )
        .await?;
        assert!(
            !is_err
                && immediate["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("Zebra"),
            "{immediate}"
        );
        assert_eq!(
            session(f).await?["cards"].as_array().map(Vec::len),
            Some(1),
            "tool must answer before the background run finishes"
        );

        // 1 note from create_card, 1 start note, 1 arrival note.
        let chat_notes = wait_for_notes(f, 3).await?;
        let arrived = chat_notes.last().cloned().unwrap_or_default();
        assert!(
            arrived.contains(
                "Added 4 draft cards from Zebra to the Backlog (accept them on the Board to run):"
            ),
            "{chat_notes:?}"
        );

        let board = session(f).await?;
        let cards = board["cards"].as_array().ok_or("no cards array")?;
        assert_eq!(cards.len(), 5, "{cards:?}");
        assert_eq!(
            (&cards[0]["title"], &cards[0]["chat_draft"]),
            (&json!("Initial setup"), &json!(true))
        );
        assert_eq!(
            (
                &cards[1]["title"],
                &cards[1]["column"],
                &cards[1]["author_name"],
                &cards[1]["chat_draft"],
            ),
            (
                &json!("Add health check"),
                &json!("Backlog"),
                &json!("Zebra"),
                &json!(true),
            )
        );
        let masked_brief = format!("Uses {}", flow_engine::SECRET_REMOVED_MARK);
        assert_eq!(
            (&cards[2]["title"], &cards[2]["brief"], &cards[2]["column"]),
            (
                &json!("Leaked card"),
                &json!(masked_brief),
                &json!("Backlog")
            )
        );
        assert_eq!(
            (
                &cards[3]["title"],
                &cards[3]["column"],
                &cards[3]["acceptance_criteria"],
                &cards[3]["chat_draft"],
            ),
            (
                &json!("Add metrics"),
                &json!("Backlog"),
                &json!("Counter exists"),
                &json!(true),
            )
        );
        let masked_bearer = format!("Send Bearer {}", flow_engine::SECRET_REMOVED_MARK);
        assert_eq!(
            (&cards[4]["title"], &cards[4]["brief"]),
            (
                &json!("Add Bearer authentication to the API"),
                &json!(masked_bearer)
            )
        );

        // Ran in the base workspace under the discovered cards node (`n_beta`) as a Work run.
        let rec = std::fs::read_to_string(cf.rec.join("claude.rec"))?;
        let stdin = std::fs::read_to_string(cf.rec.join("claude.rec.stdin"))?;
        assert!(rec.contains("NODE n_beta"), "{rec}");
        let pwd = rec
            .lines()
            .find_map(|l| l.strip_prefix("PWD "))
            .ok_or("no PWD")?;
        assert_eq!(
            std::fs::canonicalize(pwd)?,
            std::fs::canonicalize(f.ws.path())?
        );
        // A deny rule (`--disallowedTools=Bash`, kept from every sub-agent) is no allowance.
        for forbidden_tool in ["Bash", "Edit", "WebFetch"] {
            assert!(
                !rec.lines().any(|l| l.starts_with("ARG")
                    && !l.starts_with("ARG --disallowedTools=")
                    && l.contains(forbidden_tool)),
                "{forbidden_tool} allowed in {rec}"
            );
        }
        assert!(
            stdin.contains("health and metrics") && stdin.contains("Initial setup"),
            "{stdin}"
        );

        let invocations = session_invocations(f).await?;
        let work = invocations
            .iter()
            .find(|inv| inv.node_id.as_str() == "n_beta")
            .ok_or("no work invocation recorded")?;
        assert_eq!(
            (work.kind, work.succeeded, work.agent_id.as_str()),
            (Some(InvocationKind::Work), true, cards_agent.as_str())
        );

        // The key leaked nowhere.
        let chats = api(
            f,
            &format!("/api/chats/{}/messages", default_chat_id(&f.sid)),
            Value::Null,
        )
        .await?;
        assert!(!board.to_string().contains(&secret));
        assert!(!chats.to_string().contains(&secret));
        assert!(!board.to_string().contains(&bearer) && !chats.to_string().contains(&bearer));

        // Asking again when the CLI returns the same titles adds zero duplicates; a scope with
        // `chat: None` posts no note either.
        cf.script(&[("FAKE_CLI_RESULT_TEXT", payload.to_string())])?;
        let quiet = issue(
            f,
            CoordinatorScope::new(f.sid.clone(), None, vec![Kind::RequestCardsStep], 0),
        )?;
        assert!(!tool(f, &quiet, "request_cards_step", json!({})).await?.1);
        let started = Instant::now();
        while session_invocations(f).await?.len() < 2 {
            assert!(started.elapsed() < Duration::from_secs(15));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(session(f).await?["cards"].as_array().map(Vec::len), Some(5));
        assert_eq!(notes(f).await?.len(), 3);
        Ok(())
    }

    /// The cards run takes its node's layers as a step run does: the project's change turns
    /// the CLI's own sub-agents off.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn request_cards_step_takes_the_projects_agent_changes() -> TestResult {
        let cf = cli_fixture().await?;
        let f = &cf.f;
        let placeholder_note = None;
        let cards_agent =
            create_agent(f, "Zebra", OutputContract::Cards { placeholder_note }).await?;
        let at = json!({ "x": 0.0, "y": 0.0 });
        let flow = flow_json(
            json!([{ "id": "s_cards", "order_index": 1, "title": "Cards", "description": "" }]),
            json!([{ "node_id": "n_cards", "label": "Cards", "agent_id": cards_agent, "turn_id": "s_cards", "position": at, "enabled": true }]),
        );
        attach_session_flow_id(f, flow).await?;
        let pid = session(f).await?["project_id"].clone();
        let pid = pid.as_str().ok_or("no project")?.to_owned();
        let updates = json!({"updates": [{"agent_id": null, "override_patch": {"sub_agents": false},
            "expected_revision": 0, "replace": false}]});
        let uri = format!("/api/projects/{pid}/agent-overrides");
        let (status, body) = send_method(f, Method::PUT, &uri, updates).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let payload = json!([{ "title": "Add health check", "brief": "Expose /healthz" }]);
        cf.script(&[("FAKE_CLI_RESULT_TEXT", payload.to_string())])?;
        let t: RunTicket = coordinator(f, &[Kind::RequestCardsStep])?;
        let asked = tool(f, &t, "request_cards_step", json!({ "request": "health" })).await?;
        assert!(!asked.1, "{}", asked.0);
        let started = Instant::now();
        while session_invocations(f).await?.is_empty() || !cf.rec.join("claude.rec").exists() {
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "the cards run never ran"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let rec = std::fs::read_to_string(cf.rec.join("claude.rec"))?;
        let args: Vec<&str> = rec.lines().filter_map(|l| l.strip_prefix("ARG ")).collect();
        let tools = args.windows(2).find(|w| w[0] == "--tools").map(|w| w[1]);
        let tools = tools.ok_or("no --tools")?;
        assert!(tools.contains("Read") && !tools.contains("Task"), "{rec}");
        Ok(())
    }

    /// Acceptance 1 & 3: a concurrent `request_cards_step` on the same session is refused so
    /// parallel calls cannot double-create cards, and stopping the session cuts the live CLI
    /// process group immediately, adds no cards, and posts one plain `System` note.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_the_session_cuts_an_in_flight_cards_step_and_concurrent_duplicates_are_refused()
    -> TestResult {
        let cf = cli_fixture().await?;
        let f = &cf.f;
        // Step-level `output_kind: "Cards"` on an agent whose own contract is `Any`.
        let any_agent = create_agent(f, "Atlas", OutputContract::Any).await?;
        let at = json!({ "x": 0.0, "y": 0.0 });
        let flow = flow_json(
            json!([
                { "id": "s_cards", "order_index": 1, "title": "Decompose", "description": "", "output_kind": "Cards" }
            ]),
            json!([
                { "node_id": "n_cards", "label": "Decompose", "agent_id": any_agent, "turn_id": "s_cards", "position": at, "enabled": true }
            ]),
        );
        attach_launch_flow(f, flow).await?;

        let started_file = cf.ctl.join("started.pid");
        let late_cards = json!([{ "title": "Late card", "brief": "Should never land" }]);
        cf.script(&[
            (
                "FAKE_CLI_STARTED_FILE",
                started_file.to_string_lossy().into_owned(),
            ),
            ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
            ("FAKE_CLI_RESULT_TEXT", late_cards.to_string()),
        ])?;

        let scope = super::scope_in(
            f,
            default_chat_id(&f.sid),
            &[Kind::RequestCardsStep],
            CHANGES_MAX - 1,
        );
        let t = issue(f, scope)?;
        let (_, is_err) = tool(f, &t, "request_cards_step", json!({ "request": "slow" })).await?;
        assert!(!is_err);

        let wait_start = Instant::now();
        while !started_file.exists() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(15),
                "fake CLI did not start"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let pid = std::fs::read_to_string(&started_file)?.trim().to_owned();
        assert!(process_alive(&pid)?, "fake CLI pid {pid} should be running");

        // While the first run is in flight, a duplicate call on a fresh ticket is refused.
        let t2 = coordinator(f, &[Kind::RequestCardsStep])?;
        let (dup, dup_err) = tool(
            f,
            &t2,
            "request_cards_step",
            json!({ "request": "duplicate" }),
        )
        .await?;
        assert!(dup_err && reason(&dup).contains("already running"), "{dup}");

        // Stop now cuts the CLI process group and prevents any card from landing.
        let (stop_status, _) = send(
            f,
            &format!("/api/sessions/{}/stop-now", f.sid),
            None,
            json!({}),
        )
        .await?;
        assert_eq!(stop_status, StatusCode::ACCEPTED);

        let stop_wait = Instant::now();
        while process_alive(&pid)? {
            assert!(
                stop_wait.elapsed() < Duration::from_secs(15),
                "process {pid} still alive after stop-now"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let chat_notes = wait_for_notes(f, 2).await?;
        let stopped_note = chat_notes.last().cloned().unwrap_or_default();
        assert_eq!(
            stopped_note,
            "The cards run was stopped before it finished, so no cards were added."
        );
        assert!(!stopped_note.contains('/'));
        assert_eq!(session(f).await?["cards"].as_array().map(Vec::len), Some(0));

        let invocations = session_invocations(f).await?;
        assert_eq!(invocations.len(), 1);
        assert_eq!(
            (invocations[0].succeeded, invocations[0].error_class),
            (false, Some(AdapterErrorClass::Cancelled))
        );

        // While paused for a reason (`StopNow`), starting another cards run is refused plainly.
        let (paused_ans, paused_err) = tool(
            f,
            &t2,
            "request_cards_step",
            json!({ "request": "while paused" }),
        )
        .await?;
        assert!(
            paused_err
                && reason(&paused_ans).contains("paused")
                && !reason(&paused_ans).contains('/'),
            "{paused_ans}"
        );

        // Switch to `flow_id` (no auto-driver snapshot), resume, and verify cancelling the
        // session also cuts an in-flight cards run.
        let store = f.d.state().workspaces.open(f.ws.path()).await?;
        sqlx::query(
            "UPDATE sessions SET launch_snapshot_json = NULL, session_json = json_remove(session_json, '$.launch_snapshot') WHERE id = ?1",
        )
            .bind(f.sid.as_str())
            .execute(store.db().pool())
            .await?;
        attach_session_flow_id(
            f,
            flow_json(
                json!([{ "id": "s_cards", "order_index": 1, "title": "Decompose", "description": "", "output_kind": "Cards" }]),
                json!([{ "node_id": "n_cards", "label": "Decompose", "agent_id": any_agent, "turn_id": "s_cards", "position": at, "enabled": true }]),
            ),
        )
        .await?;
        std::fs::remove_file(&started_file)?;
        let (resume_status, _) = send(
            f,
            &format!("/api/sessions/{}/resume", f.sid),
            None,
            json!({}),
        )
        .await?;
        assert_eq!(resume_status, StatusCode::ACCEPTED);
        assert!(
            !tool(
                f,
                &t2,
                "request_cards_step",
                json!({ "request": "cancel me" })
            )
            .await?
            .1
        );
        let cancel_start = Instant::now();
        while !started_file.exists() {
            assert!(cancel_start.elapsed() < Duration::from_secs(15));
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let pid2 = std::fs::read_to_string(&started_file)?.trim().to_owned();
        assert!(process_alive(&pid2)?);
        let (cancel_status, _) = send(
            f,
            &format!("/api/sessions/{}/cancel", f.sid),
            None,
            json!({}),
        )
        .await?;
        assert_eq!(cancel_status, StatusCode::ACCEPTED);
        let cancel_wait = Instant::now();
        while process_alive(&pid2)? {
            assert!(cancel_wait.elapsed() < Duration::from_secs(15));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let chat_notes = wait_for_notes(f, 4).await?;
        assert_eq!(
            chat_notes.last().map(String::as_str),
            Some("The cards run was stopped before it finished, so no cards were added.")
        );
        assert_eq!(session(f).await?["cards"].as_array().map(Vec::len), Some(0));
        Ok(())
    }

    /// Acceptance 2: a flow without an enabled cards-producing step is refused with one plain
    /// sentence (no raw paths or internal errors), and a failed cards run posts one plain
    /// `System` chat message.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flow_without_a_cards_step_is_refused_and_a_failed_cards_run_posts_one_plain_note()
    -> TestResult {
        let cf = cli_fixture().await?;
        let f = &cf.f;
        let writer = create_agent(
            f,
            "Quill",
            OutputContract::Text {
                expected_files: Vec::new(),
            },
        )
        .await?;
        let planner = create_agent(
            f,
            "Deckwright",
            OutputContract::Cards {
                placeholder_note: None,
            },
        )
        .await?;
        let at = json!({ "x": 0.0, "y": 0.0 });
        let no_cards_flow = flow_json(
            json!([{ "id": "s_spec", "order_index": 1, "title": "Spec", "description": "" }]),
            json!([
                { "node_id": "n_spec", "label": "Spec", "agent_id": writer, "turn_id": "s_spec", "position": at, "enabled": true },
                { "node_id": "n_off", "label": "Disabled", "agent_id": planner, "turn_id": "s_spec", "position": at, "enabled": false }
            ]),
        );
        attach_launch_flow(f, no_cards_flow).await?;

        let t = coordinator(f, &[Kind::RequestCardsStep])?;
        let (refusal, is_err) =
            tool(f, &t, "request_cards_step", json!({ "request": "more" })).await?;
        let msg = reason(&refusal);
        assert!(
            is_err
                && msg.contains("no enabled cards-producing step")
                && !msg.contains('/')
                && !msg.contains("Err("),
            "{refusal}"
        );
        assert!(!cf.rec.join("claude.rec").exists());
        assert!(notes(f).await?.is_empty());

        // Enable the cards node and simulate a failing CLI exit code.
        let with_cards = flow_json(
            json!([{ "id": "s_plan", "order_index": 1, "title": "Plan", "description": "" }]),
            json!([
                { "node_id": "n_plan", "label": "Plan", "agent_id": planner, "turn_id": "s_plan", "position": at, "enabled": true }
            ]),
        );
        attach_launch_flow(f, with_cards).await?;
        cf.script(&[("FAKE_CLI_EXIT_CODE", "1".to_owned())])?;

        let (_, started_err) =
            tool(f, &t, "request_cards_step", json!({ "request": "retry" })).await?;
        assert!(!started_err);
        let chat_notes = wait_for_notes(f, 2).await?;
        let failure = chat_notes.last().cloned().unwrap_or_default();
        assert_eq!(
            failure,
            "Deckwright could not make more cards: its run failed."
        );
        assert!(!failure.contains('/'));
        assert_eq!(session(f).await?["cards"].as_array().map(Vec::len), Some(0));
        Ok(())
    }

    async fn send_method(
        f: &Fixture,
        method: Method,
        uri: &str,
        body: Value,
    ) -> TestResult<(StatusCode, Value)> {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, f.d.addr().to_string())
            .header(header::ORIGIN, f.d.origin())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))?;
        let resp = f.d.router().oneshot(req).await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    /// Decisions 1A & 1B end-to-end on a driven flow session:
    /// 1A. A chat-created card (`chat_draft: true`) stays out of waves, preselection, selection
    ///     gates (422 until accepted), and YOLO/driver execution until accepted via PATCH
    ///     `{ "chat_draft": false }`, after which the driver picks and runs it immediately.
    /// 1B. `return_card_to_backlog` on a live running per-card run stages `pending_chat_return`
    ///     without killing the live CLI process or moving the card; `{ "dismiss_chat_return": true }`
    ///     clears the request while work keeps running; confirming via `/return` cuts the live
    ///     work, moves the card to `Backlog`, and clears `pending_chat_return`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_draft_waits_for_accept_before_driver_or_yolo_runs_and_running_return_requires_confirmation()
    -> TestResult {
        let cf = cli_fixture().await?;
        let f = &cf.f;
        let worker = create_agent(f, "Builder", OutputContract::Any).await?;
        let at = json!({ "x": 0.0, "y": 0.0 });
        let mut flow = flow_json(
            json!([
                {
                    "id": "s_impl",
                    "order_index": 1,
                    "title": "Implement",
                    "description": "",
                    "step_mode": "per_card_loop",
                    "gate": { "kind": "select_items", "prompt": "Choose cards" }
                }
            ]),
            json!([
                {
                    "node_id": "n_impl",
                    "label": "Implement",
                    "agent_id": worker,
                    "turn_id": "s_impl",
                    "position": at,
                    "enabled": true
                }
            ]),
        );
        flow["flow_id"] = json!("flw_decisions_e2e");
        flow["is_template"] = json!(true);
        flow["connections"] = json!([
            {
                "id": "e_start",
                "from_node": "start",
                "from_port": "out",
                "to_node": "n_impl",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ]);
        let flow_id = "flw_decisions_e2e".to_owned();
        let tpl_dir = f.d.state().data_dir.join("flow-templates");
        std::fs::create_dir_all(&tpl_dir)?;
        std::fs::write(
            tpl_dir.join(format!("{flow_id}.json")),
            serde_json::to_string_pretty(&flow)?,
        )?;

        let projects = api(f, "/api/projects", Value::Null).await?;
        let project_id = projects[0]["id"].clone();
        // First verify manual SelectItems refuses choosing an unaccepted chat draft with 422.
        let manual = api(
            f,
            "/api/sessions",
            json!({
                "project_id": project_id,
                "flow_id": flow_id,
                "title": "Manual Gate Check",
                "brief": "Refuse unaccepted draft on SelectItems",
                "cards_by": "user",
                "yolo_enabled": false,
                "turns": []
            }),
        )
        .await?;
        let manual_sid = SessionId::new(manual["id"].as_str().ok_or("no manual sid")?);
        api(
            f,
            &format!("/api/sessions/{manual_sid}/cards"),
            json!({
                "title": "Ready user card",
                "brief": "Authored on board",
                "column": "Backlog",
                "tags": [],
                "depends_on_codes": []
            }),
        )
        .await?;
        let manual_scope =
            CoordinatorScope::new(manual_sid.clone(), None, vec![Kind::CreateCard], 0);
        let mut manual_ctx = super::context(f);
        manual_ctx.session_id = Some(manual_sid.clone());
        let manual_ticket =
            f.d.state()
                .tool_service
                .issue_coordinator(manual_ctx, manual_scope, Duration::from_secs(60))
                .ok_or("no manual ticket")?;
        assert!(
            !tool(
                f,
                &manual_ticket,
                "create_card",
                json!({ "title": "Unaccepted draft" }),
            )
            .await?
            .1
        );
        let manual_s = api(f, &format!("/api/sessions/{manual_sid}"), Value::Null).await?;
        let ready_id = manual_s["cards"][0]["id"]
            .as_str()
            .ok_or("no ready id")?
            .to_owned();
        let draft_id = manual_s["cards"][1]["id"]
            .as_str()
            .ok_or("no draft id")?
            .to_owned();
        let draft_code = manual_s["cards"][1]["code"]
            .as_str()
            .ok_or("no draft code")?
            .to_owned();
        // One-way `chat_draft` latch: a non-draft card cannot be marked `chat_draft: true`.
        let (latch_st, latch_err) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{manual_sid}/cards/{ready_id}"),
            json!({ "chat_draft": true }),
        )
        .await?;
        assert_eq!(latch_st, StatusCode::UNPROCESSABLE_ENTITY, "{latch_err}");
        assert!(
            latch_err.to_string().contains("cannot_mark_chat_draft"),
            "{latch_err}"
        );
        let gate_wait = Instant::now();
        let (gate_id, gate_ver) = loop {
            let attn = api(f, "/api/attention", Value::Null).await?;
            if let Some(g) = attn["items"]
                .as_array()
                .or_else(|| attn.as_array())
                .and_then(|items| {
                    items.iter().find_map(|item| {
                        (item["session_id"] == json!(manual_sid.as_str())
                            && item["gate"]["kind"] == json!("select_items"))
                        .then(|| &item["gate"])
                    })
                })
            {
                let gid = g["gate_id"].as_str().unwrap_or_default().to_owned();
                let ver = g["version"].as_u64().unwrap_or(1);
                break (gid, ver);
            }
            assert!(
                gate_wait.elapsed() < Duration::from_secs(10),
                "timed out waiting for SelectItems gate"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        };
        let (sel_st, sel_err) = send_method(
            f,
            Method::POST,
            &format!("/api/sessions/{manual_sid}/gates/{gate_id}/select-cards"),
            json!({ "expected_version": gate_ver, "card_ids": [draft_id] }),
        )
        .await?;
        assert_eq!(sel_st, StatusCode::UNPROCESSABLE_ENTITY, "{sel_err}");
        assert!(
            sel_err.to_string().contains(&format!(
                "Accept draft card {draft_code} on the Board before choosing it"
            )),
            "{sel_err}"
        );

        // Gateless prerequisite order test: when C-2 depends on unaccepted chat_draft C-1,
        // accepting C-2 first must keep C-2 waiting in Backlog (NOT falsely moved to Blocked),
        // re-marking C-2 `chat_draft: true` is rejected with 422, and accepting C-1 afterwards
        // runs C-1 -> C-2 to Done.
        let mut gateless_flow = flow.clone();
        let gateless_flow_id = "flw_decisions_gateless".to_owned();
        gateless_flow["flow_id"] = json!(gateless_flow_id);
        gateless_flow["turns"][0]
            .as_object_mut()
            .ok_or("turn obj")?
            .remove("gate");
        std::fs::write(
            tpl_dir.join(format!("{gateless_flow_id}.json")),
            serde_json::to_string_pretty(&gateless_flow)?,
        )?;
        cf.script(&[
            ("FAKE_CLI_SLEEP_MS", "10".to_owned()),
            ("FAKE_CLI_RESULT_TEXT", "Built.".to_owned()),
        ])?;
        let dep_launched = api(
            f,
            "/api/sessions",
            json!({
                "project_id": project_id,
                "flow_id": gateless_flow_id,
                "title": "Draft Prerequisite Order",
                "brief": "Accept dependent card before prerequisite draft",
                "cards_by": "user",
                "yolo_enabled": true,
                "turns": []
            }),
        )
        .await?;
        let dep_sid = SessionId::new(dep_launched["id"].as_str().ok_or("no dep sid")?);
        let dep_scope = CoordinatorScope::new(dep_sid.clone(), None, vec![Kind::CreateCard], 0);
        let mut dep_ctx = super::context(f);
        dep_ctx.session_id = Some(dep_sid.clone());
        let dep_ticket =
            f.d.state()
                .tool_service
                .issue_coordinator(dep_ctx, dep_scope, Duration::from_secs(60))
                .ok_or("no dep ticket")?;
        assert!(
            !tool(
                f,
                &dep_ticket,
                "create_card",
                json!({ "title": "Prereq draft" })
            )
            .await?
            .1
        );
        let dep_s1 = api(f, &format!("/api/sessions/{dep_sid}"), Value::Null).await?;
        let c1_id = dep_s1["cards"][0]["id"]
            .as_str()
            .ok_or("no c1 id")?
            .to_owned();
        let c1_code = dep_s1["cards"][0]["code"]
            .as_str()
            .ok_or("no c1 code")?
            .to_owned();
        assert!(
            !tool(
                f,
                &dep_ticket,
                "create_card",
                json!({ "title": "Dependent draft" })
            )
            .await?
            .1
        );
        let dep_s2 = api(f, &format!("/api/sessions/{dep_sid}"), Value::Null).await?;
        let c2_id = dep_s2["cards"][1]["id"]
            .as_str()
            .ok_or("no c2 id")?
            .to_owned();
        let (dep_link_st, _) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{dep_sid}/cards/{c2_id}"),
            json!({ "depends_on_codes": [c1_code] }),
        )
        .await?;
        assert_eq!(dep_link_st, StatusCode::OK);
        let (acc_c2_st, _) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{dep_sid}/cards/{c2_id}"),
            json!({ "chat_draft": false }),
        )
        .await?;
        assert_eq!(acc_c2_st, StatusCode::OK);
        let (relatch_st, relatch_err) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{dep_sid}/cards/{c2_id}"),
            json!({ "chat_draft": true }),
        )
        .await?;
        assert_eq!(
            relatch_st,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{relatch_err}"
        );
        assert!(
            relatch_err.to_string().contains("cannot_mark_chat_draft"),
            "{relatch_err}"
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        let dep_waiting = api(f, &format!("/api/sessions/{dep_sid}"), Value::Null).await?;
        assert_eq!(
            dep_waiting["cards"][1]["column"],
            json!("Backlog"),
            "dependent card C-2 must wait in Backlog, NOT move to Blocked: {dep_waiting}"
        );
        let (acc_c1_st, _) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{dep_sid}/cards/{c1_id}"),
            json!({ "chat_draft": false }),
        )
        .await?;
        assert_eq!(acc_c1_st, StatusCode::OK);
        let dep_done_wait = Instant::now();
        loop {
            let cur = api(f, &format!("/api/sessions/{dep_sid}"), Value::Null).await?;
            if cur["cards"][0]["column"] == json!("Done")
                && cur["cards"][1]["column"] == json!("Done")
            {
                break;
            }
            assert!(
                dep_done_wait.elapsed() < Duration::from_secs(15),
                "C-1 -> C-2 never completed after accepting C-1: {cur}"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        let launched = api(
            f,
            "/api/sessions",
            json!({
                "project_id": project_id,
                "flow_id": flow_id,
                "title": "Driven Decisions",
                "brief": "Test chat draft & running return",
                "cards_by": "user",
                "yolo_enabled": true,
                "yolo": { "auto_resolve_gates": ["select_items"] },
                "turns": []
            }),
        )
        .await?;
        let sid = SessionId::new(launched["id"].as_str().ok_or("no launched sid")?);
        let scope = CoordinatorScope::new(
            sid.clone(),
            None,
            vec![Kind::CreateCard, Kind::ReturnCardToBacklog],
            0,
        );
        let mut ctx = super::context(f);
        ctx.session_id = Some(sid.clone());
        let t =
            f.d.state()
                .tool_service
                .issue_coordinator(ctx, scope, Duration::from_secs(60))
                .ok_or("no ticket")?;

        let started_file = cf.ctl.join("impl_started.pid");
        cf.script(&[
            (
                "FAKE_CLI_STARTED_FILE",
                started_file.to_string_lossy().into_owned(),
            ),
            ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
            ("FAKE_CLI_RESULT_TEXT", "Implemented.".to_owned()),
        ])?;

        // 1A: Create a chat draft card on the YOLO session; it must NOT be in waves/preselection
        // and must NOT be started by YOLO or the session driver before acceptance.
        let (_, create_err) =
            tool(f, &t, "create_card", json!({ "title": "Draft feature" })).await?;
        assert!(!create_err);
        let s1 = api(f, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let card_id = s1["cards"][0]["id"]
            .as_str()
            .ok_or("no card id")?
            .to_owned();
        let card_code = s1["cards"][0]["code"]
            .as_str()
            .ok_or("no card code")?
            .to_owned();
        assert_eq!(s1["cards"][0]["chat_draft"], json!(true));

        let plan = api(f, &format!("/api/sessions/{sid}/plan"), Value::Null).await?;
        assert_eq!(plan["waves"], json!([]));
        assert_eq!(plan["preselected_codes"], Value::Null);

        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(
            !started_file.exists(),
            "unaccepted chat draft must never start running"
        );
        let s_still_draft = api(f, &format!("/api/sessions/{sid}"), Value::Null).await?;
        assert_eq!(s_still_draft["cards"][0]["column"], json!("Backlog"));

        // Accepting the draft via PATCH `{ "chat_draft": false }` clears `chat_draft`, puts it in
        // Wave 1, and wakes the driver so YOLO selects and starts it immediately.
        let (accept_st, accepted) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{sid}/cards/{card_id}"),
            json!({ "chat_draft": false }),
        )
        .await?;
        assert_eq!(accept_st, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["cards"][0]["chat_draft"], Value::Null);
        let plan_after = api(f, &format!("/api/sessions/{sid}/plan"), Value::Null).await?;
        assert_eq!(plan_after["waves"][0]["card_codes"], json!([card_code]));

        let wait_start = Instant::now();
        while !started_file.exists() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(15),
                "accepted card did not start running"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let pid = std::fs::read_to_string(&started_file)?.trim().to_owned();
        assert!(process_alive(&pid)?, "card CLI pid {pid} should be running");

        // Wait until the driver records the card in `InProgress`.
        let wait_in_prog = Instant::now();
        loop {
            let cur = api(f, &format!("/api/sessions/{sid}"), Value::Null).await?;
            if cur["cards"][0]["column"] == json!("InProgress") {
                break;
            }
            assert!(
                wait_in_prog.elapsed() < Duration::from_secs(10),
                "card never reached InProgress: {cur}"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        // 1B: Chat `return_card_to_backlog` on the running card must NOT kill the live PID or move
        // the card — it stages `pending_chat_return` and asks for Board confirmation.
        let (ret_ans, ret_err) = tool(
            f,
            &t,
            "return_card_to_backlog",
            json!({ "card_code": card_code, "comment": "Rethink design" }),
        )
        .await?;
        assert!(
            !ret_err
                && ret_ans["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("confirm on the Board"),
            "{ret_ans}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            process_alive(&pid)?,
            "chat return request must NOT cut live running work without confirmation"
        );
        let s_staged = api(f, &format!("/api/sessions/{sid}"), Value::Null).await?;
        assert_eq!(
            (
                &s_staged["cards"][0]["column"],
                &s_staged["cards"][0]["pending_chat_return"],
            ),
            (&json!("InProgress"), &json!("Rethink design"))
        );

        // Clicking "Keep running" (`dismiss_chat_return: true`) clears `pending_chat_return`
        // without 409 and keeps the process running in `InProgress`.
        let (dismiss_st, s_dismissed) = send_method(
            f,
            Method::PATCH,
            &format!("/api/sessions/{sid}/cards/{card_id}"),
            json!({ "dismiss_chat_return": true }),
        )
        .await?;
        assert_eq!(dismiss_st, StatusCode::OK, "{s_dismissed}");
        assert_eq!(
            (
                &s_dismissed["cards"][0]["column"],
                &s_dismissed["cards"][0]["pending_chat_return"],
            ),
            (&json!("InProgress"), &Value::Null)
        );
        assert!(process_alive(&pid)?);

        // Stage again, then confirm return via POST `/return`: cuts the live PID, moves card to
        // `Backlog`, and clears `pending_chat_return`.
        assert!(
            !tool(
                f,
                &t,
                "return_card_to_backlog",
                json!({ "card_code": card_code, "comment": "Confirmed stop" }),
            )
            .await?
            .1
        );
        let (confirm_st, s_returned) = send_method(
            f,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{card_id}/return"),
            json!({ "comment": "Confirmed stop" }),
        )
        .await?;
        assert_eq!(confirm_st, StatusCode::OK, "{s_returned}");
        assert_eq!(
            (
                &s_returned["cards"][0]["column"],
                &s_returned["cards"][0]["pending_chat_return"],
            ),
            (&json!("Backlog"), &Value::Null)
        );
        let cut_wait = Instant::now();
        while process_alive(&pid)? {
            assert!(
                cut_wait.elapsed() < Duration::from_secs(15),
                "confirmed return must cut pid {pid}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
}
