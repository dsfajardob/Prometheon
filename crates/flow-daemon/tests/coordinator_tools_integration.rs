#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The chat's tool server over a daemon with no CLI, tickets issued directly: a worker's ticket
//! and a coordinator's are each refused on the other's endpoint, only declared commands are
//! offered, the six commands act as the user (a card is the user's), every change leaves one
//! `System` note in reply to the message answered, and forbidden or undeclared commands are
//! refused with where the user does them.

mod support;

use std::time::Duration;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ArtifactRecord, ArtifactType, Blake3Hash, BoardColumn, COORDINATOR_NODE_ID, CardId,
    ChatMessageId, CoordinatorCommandKind as Kind, CoordinatorForbiddenAction, NodeId,
    OutputContract, RunId, RunTicket, SessionId, ToolGrantSet, TurnId,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext,
    coordinator_tools::{COORDINATOR_MCP_PATH, CoordinatorScope},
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

fn coordinator(f: &Fixture, commands: &[Kind]) -> RunTicket {
    let scope = CoordinatorScope {
        session_id: f.sid.clone(),
        chat_id: default_chat_id(&f.sid),
        in_reply_to: f.asked.clone(),
        commands: commands.to_vec(),
    };
    f.d.state()
        .tool_service
        .issue_coordinator(context(f), scope, Duration::from_secs(60))
}

/// The `System` messages of the session's chat, each checked to answer the user's message.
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
            Ok(m["content"].as_str().unwrap_or_default().to_owned())
        })
        .collect()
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
    let chat = coordinator(&f, &Kind::ALL);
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
    let every = [
        "session_state",
        "read_artifact",
        "pause_session",
        "resume_session",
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
            &coordinator(&f, declared),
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

/// Acceptance 3: the six commands through the session and card handlers, the card in Backlog by
/// the user, reads limited to the session, one `System` note per change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_six_commands_act_as_the_user_and_each_change_leaves_one_note() -> TestResult {
    let f = fixture().await?;
    let store = f.d.state().workspaces.open(f.ws.path()).await?;
    for (id, session) in [("art_mine", f.sid.as_str()), ("art_other", "ses_other")] {
        let record = ArtifactRecord {
            id: id.to_owned(),
            session_id: SessionId::new(session),
            turn_id: TurnId::new("trn_1"),
            card_id: None,
            chat_id: None,
            invocation_id: None,
            producer: "n".to_owned(),
            iteration: 1,
            name: format!("{id}.md"),
            relative_path: format!("{id}.md"),
            artifact_type: ArtifactType::Plan,
            mime: "text/markdown".to_owned(),
            blake3_hash: Blake3Hash::new(""),
            size_bytes: 0,
            created_at_utc_ms: 1,
        };
        store
            .db()
            .store_text_with_64k_offload(&store.paths().assets, record, "# Plan")
            .await?;
    }
    let t = coordinator(&f, &Kind::ALL);

    let args = json!({ "title": "Write the docs", "acceptance_criteria": ["Has a README", " "] });
    assert!(!tool(&f, &t, "create_card", args).await?.1);
    let card = session(&f).await?["cards"][0].clone();
    assert_eq!(
        (
            &card["author_name"],
            &card["column"],
            &card["acceptance_criteria"]
        ),
        (&json!("Ada"), &json!("Backlog"), &json!("Has a README"))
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
    assert_eq!(
        tool(
            &f,
            &t,
            "read_artifact",
            json!({ "artifact_id": "art_mine" })
        )
        .await?
        .0["text"],
        "# Plan"
    );
    assert!(
        tool(
            &f,
            &t,
            "read_artifact",
            json!({ "artifact_id": "art_other" })
        )
        .await?
        .1
    );

    assert!(!tool(&f, &t, "pause_session", json!({})).await?.1);
    assert_eq!(session(&f).await?["pause_reason"]["reason"], json!("user"));
    assert!(!tool(&f, &t, "resume_session", json!({})).await?.1);
    assert_eq!(session(&f).await?["status"], json!("Running"));

    let card_id = CardId::new(card["id"].as_str().ok_or("no card id")?);
    support::set_card_column(&store, &f.sid, &card_id, BoardColumn::InProgress).await?;
    assert!(
        !tool(
            &f,
            &t,
            "return_card_to_backlog",
            json!({ "card_code": code.to_lowercase() })
        )
        .await?
        .1
    );
    assert_eq!(session(&f).await?["cards"][0]["column"], json!("Backlog"));

    let added = format!("Added card {code} to the Backlog from the chat: Write the docs");
    let returned = format!("Returned card {code} to the Backlog from the chat.");
    let paused = "Paused the session from the chat. Work already started finishes first.";
    assert_eq!(
        notes(&f).await?,
        [
            added.as_str(),
            paused,
            "Resumed the session from the chat.",
            returned.as_str()
        ]
    );
    Ok(())
}

/// Acceptance 2: what stays the user's own action, an undeclared command and an unknown tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forbidden_and_undeclared_commands_are_refused_with_where_the_user_does_them() -> TestResult
{
    let f = fixture().await?;
    let t = coordinator(&f, &[Kind::SessionState]);
    for action in CoordinatorForbiddenAction::ALL {
        let (answer, error) = tool(&f, &t, action.wire_name(), json!({})).await?;
        assert!(error, "{action:?}");
        assert_eq!(answer["reason"], forbidden_action_direction(action));
    }
    let (answer, error) = tool(&f, &t, "pause_session", json!({})).await?;
    assert!(error);
    assert!(
        answer["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("Pause, in the session's controls"),
        "{answer}"
    );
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
