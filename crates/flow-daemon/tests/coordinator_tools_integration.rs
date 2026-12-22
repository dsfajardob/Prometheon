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
    // `resume_session` and `request_cards_step` are not served, even when declared.
    let every = [
        "session_state",
        "read_artifact",
        "pause_session",
        "create_card",
        "return_card_to_backlog",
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

    // The card keeps its title as written; its note holds the title on one line.
    let title = "Write\n\nthe docs";
    let args = json!({ "title": title, "acceptance_criteria": ["Has a README", " "] });
    assert!(!tool(&f, &t, "create_card", args).await?.1);
    let card = session(&f).await?["cards"][0].clone();
    assert_eq!(
        (
            &card["author_name"],
            &card["column"],
            &card["acceptance_criteria"],
            &card["title"]
        ),
        (
            &json!("Ada"),
            &json!("Backlog"),
            &json!("Has a README"),
            &json!(title)
        )
    );
    let code = card["code"].as_str().ok_or("no code")?.to_owned();

    let (state, error) = tool(&f, &t, "session_state", json!({})).await?;
    assert!(!error);
    assert_eq!(
        (&state["cards"][0]["code"], &state["artifacts"]),
        (
            &json!(code),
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
    support::set_card_column(&store, &f.sid, &card_id, BoardColumn::InProgress).await?;
    let back = |code: &str| json!({ "card_code": code });
    let lower = code.to_lowercase();
    assert!(
        !tool(&f, &t, "return_card_to_backlog", back(&lower))
            .await?
            .1
    );
    assert_eq!(session(&f).await?["cards"][0]["column"], json!("Backlog"));
    assert!(
        tool(&f, &t, "return_card_to_backlog", back("C-99"))
            .await?
            .1
    );

    let added = format!("Added card {code} to the Backlog from the chat: Write the docs");
    let returned = format!("Returned card {code} to the Backlog from the chat.");
    let paused = "Paused the session from the chat. Work already started finishes first.";
    assert_eq!(
        notes(&f).await?,
        [added.as_str(), paused, returned.as_str()]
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
            &cards,
            "request_cards_step",
            json!({ "request": "more" }),
            "is not available yet",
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
    support::set_card_column(&store, &f.sid, &card_id, BoardColumn::InProgress).await?;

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
        (2, "create_card", false, "Added card"),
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
                .contains("[withheld: it looked like a secret]")
        );
    }
    Ok(())
}
