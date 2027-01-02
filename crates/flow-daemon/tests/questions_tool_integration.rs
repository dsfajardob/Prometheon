#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! End-to-end integration tests for `QUESTIONS-04`: serving and granting `ask_user`.
//!
//! Covers:
//! - Single-authority grant (`PlannedNode.grants.tools`) and prompt instructions
//!   (`question_instructions(policy, offered)`, `question_instructions_others_ask()` where others
//!   of the step ask) across flow/step `question_policy`, `app_tools`,
//!   step checkers (`check_by`), review advisers, `Consult` runs, and standalone runs.
//! - `/mcp` `tools/list` schema for `ask_user` and `NO_PROSE_QUESTIONS_RULE` on `submit_output`.
//! - `AgentToolService::call` for `ask_user`: accepted asking (`user_questions` + committed
//!   `SessionEvent::QuestionAsked`), second call in one run refused, flow `max_questions_per_asking`
//!   cap, card vs turn second-round (`ask_more`) rules, known answers dedup, and secret refusal +
//!   zero-credential scrubbing across `user_questions`, `tool_calls`, and `events`.
//! - Fake CLI (`tests/fixtures/fake-cli-provider.mjs`) over both HTTP/MCP (`ClaudeCode`) and the
//!   `prometheon-tool ask-user` PATH helper (`Codex`).

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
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
    Actor, AgentId, AgentProfile, AgentRuntimeConfig, CardId, CreateAgentProfileRequest, EdgeKind,
    EventFilter, EventPayload, EventStore, FlowConfigFile, FlowEdge, FlowGraph, FlowGraphUiMeta,
    FlowId, FlowNode, FlowNodeUiMeta, FlowTalkLineDef, FlowTurnDef, HarnessId, InvocationBudgets,
    InvocationRecord, NodeId, NodeKind, NodePosition, OutputContract, OutputKind, PortId,
    QuestionAskingPolicy, RunDetailsResponse, RunId, RunStatus, RunTicket, Session, SessionEvent,
    SessionId, StepId, StepMode, TalkDirection, ToolCallRecord, ToolGrantSet, ToolPermissions,
    TurnId, default_ports_for_kind, ports, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext, agent_executor::SessionRunContext,
    run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_engine::{
    NO_PROSE_QUESTIONS_RULE,
    session_engine::slice_compiler::{AnswerOnlyPeer, ExternalTalk},
};
use flow_harnesses::HostCliProviderDetector;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// What a run that may not ask is told in a step whose other agents ask the person.
const OTHERS_ASK: &str =
    "In this step the agent doing the work asks the person, not you: you cannot ask in this run.";

/// Builds a synthetic key-shaped string dynamically at runtime so no secret literal ever
/// appears in source files (HC2).
fn runtime_secret() -> (String, String) {
    let prefix = ["sk", "ant", "api03"].join("-");
    let marker: String = (0..28)
        .map(|i| char::from(b'a' + u8::try_from(i % 26).unwrap_or(0)))
        .collect();
    let tail = format!("{marker}987654");
    (format!("{prefix}-{tail}"), tail)
}

async fn send_raw(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    auth: Option<&str>,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(ticket) = auth {
        req = req.header(header::AUTHORIZATION, format!("Bearer {ticket}"));
    }
    if uri.starts_with("/api") {
        req = req.header(header::ORIGIN, d.origin());
    }
    let payload = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = d.router().oneshot(req.body(payload)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn send_json<T: DeserializeOwned>(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<T> {
    let (status, val) = send_raw(d, method, uri, None, body).await?;
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {val}").into());
    }
    Ok(serde_json::from_value(val)?)
}

async fn mcp_call(
    d: &RunningDaemon,
    ticket: &RunTicket,
    tool: &str,
    args: Value,
) -> TestResult<(StatusCode, Value)> {
    let rpc = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": args }
    });
    send_raw(d, Method::POST, "/mcp", Some(ticket.expose()), Some(rpc)).await
}

fn is_mcp_error(body: &Value) -> bool {
    body["result"]["isError"] == json!(true)
}

#[tokio::test]
async fn tools_list_includes_ask_user_schema_and_submit_output_no_prose_rule() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;

    let issue = |tools: Vec<flow_contracts::AgentToolName>| {
        daemon.state().tool_service.issue(
            ToolContext {
                invocation_id: format!("inv_{}", uuid::Uuid::new_v4().simple()),
                run_id: RunId::new("run_schema"),
                node_id: NodeId::new("node_schema"),
                kind: InvocationKind::Work,
                session_id: Some(SessionId::new("ses_schema")),
                turn_id: Some(TurnId::new("trn_schema")),
                card_id: None,
                workspace_root: ws.path().to_path_buf(),
                working_dir: ws.path().to_path_buf(),
                asset_worker: None,
                grants: ToolGrantSet {
                    tools,
                    ask_agents: Vec::new(),
                    writable_paths: Vec::new(),
                },
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        )
    };

    let granted = issue(vec![
        flow_contracts::AgentToolName::SubmitOutput,
        flow_contracts::AgentToolName::AskUser,
    ]);
    let list_rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let (status, body) = send_raw(
        &daemon,
        Method::POST,
        "/mcp",
        Some(granted.expose()),
        Some(list_rpc.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tools = body["result"]["tools"].as_array().ok_or("tools array")?;

    let submit = tools
        .iter()
        .find(|t| t["name"] == "submit_output")
        .ok_or("submit_output missing")?;
    let submit_desc = submit["description"].as_str().unwrap_or_default();
    assert!(
        submit_desc.contains(NO_PROSE_QUESTIONS_RULE),
        "submit_output description must carry NO_PROSE_QUESTIONS_RULE: {submit_desc}"
    );

    let ask_user = tools
        .iter()
        .find(|t| t["name"] == "ask_user")
        .ok_or("ask_user missing")?;
    assert_eq!(ask_user["inputSchema"]["required"], json!(["questions"]));
    let item_schema = &ask_user["inputSchema"]["properties"]["questions"]["items"];
    assert_eq!(
        item_schema["required"],
        json!(["question", "why", "default_answer"])
    );
    assert!(item_schema["properties"]["choices"].is_object());

    // Without AskUser granted, tools/list omits ask_user and tools/call returns 403 FORBIDDEN.
    let ungranted = issue(vec![flow_contracts::AgentToolName::SubmitOutput]);
    let (_, list_ungranted) = send_raw(
        &daemon,
        Method::POST,
        "/mcp",
        Some(ungranted.expose()),
        Some(list_rpc),
    )
    .await?;
    let names: Vec<&str> = list_ungranted["result"]["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!names.contains(&"ask_user"), "{names:?}");
    let (call_status, _) = mcp_call(
        &daemon,
        &ungranted,
        "ask_user",
        json!({
            "questions": [{
                "question": "Which DB?",
                "why": "Schema.",
                "default_answer": "SQLite"
            }]
        }),
    )
    .await?;
    assert_eq!(call_status, StatusCode::FORBIDDEN);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_user_records_questions_enforces_caps_dedups_known_answers_and_refuses_repeats_or_secrets()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;

    // Create a flow config on disk with `max_questions_per_asking = 2` and an agent binding,
    // plus a project and session with one card.
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_ask_cap",
        "name": "Ask Cap Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "max_questions_per_asking": 2,
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "turns": [
            { "id": "stp_1", "order_index": 1, "title": "Build", "description": "" }
        ],
        "inputs": [],
        "agents": [
            {
                "node_id": "node_dev",
                "label": "Dev",
                "agent_id": "agt_starter_backend",
                "turn_id": "stp_1",
                "position": { "x": 200.0, "y": 0.0 }
            }
        ],
        "loops": [],
        "connections": [
            {
                "id": "e1",
                "from_node": "start",
                "from_port": "out",
                "to_node": "node_dev",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ]
    }))?;
    std::fs::create_dir_all(data.path().join("flows"))?;
    std::fs::write(
        data.path().join("flows/flw_ask_cap.json"),
        serde_json::to_string_pretty(&flow_cfg)?,
    )?;

    let project: Value = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "AskProj", "description": "", "root_path": ws.path() })),
    )
    .await?;
    let mut session: Session = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "title": "Ask Session",
            "brief": "Build it",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    // Link session to `flw_ask_cap` so `resolve_ask_user_flow_meta` resolves cap = 2 and asker = agt_starter_backend.
    session = send_json(
        &daemon,
        Method::PATCH,
        &format!("/api/sessions/{}", session.id),
        Some(json!({ "flow_id": "flw_ask_cap" })),
    )
    .await?;
    session = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(json!({
            "title": "Card 1",
            "brief": "Implement schema",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;
    let card_id = session.cards.first().ok_or("card")?.id.clone();
    let turn_id = TurnId::from("trn_1");

    let issue_ticket = |inv: &str,
                        kind: InvocationKind,
                        sid: Option<SessionId>,
                        tid: Option<TurnId>,
                        cid: Option<CardId>,
                        node: &str| {
        daemon.state().tool_service.issue(
            ToolContext {
                invocation_id: inv.to_owned(),
                run_id: RunId::new("run_1"),
                node_id: NodeId::new(node),
                kind,
                session_id: sid,
                turn_id: tid,
                card_id: cid,
                workspace_root: ws.path().to_path_buf(),
                working_dir: ws.path().to_path_buf(),
                asset_worker: None,
                grants: ToolGrantSet {
                    tools: vec![flow_contracts::AgentToolName::AskUser],
                    ask_agents: Vec::new(),
                    writable_paths: Vec::new(),
                },
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        )
    };

    let q = |text: &str| {
        json!({
            "question": text,
            "why": "Decides the storage layout.",
            "choices": ["SQLite", "Postgres"],
            "default_answer": "SQLite"
        })
    };

    // 1. Missing session_id / turn_id or Consult kind -> refused.
    for bad_ticket in [
        issue_ticket(
            "inv_no_ses",
            InvocationKind::Work,
            None,
            Some(turn_id.clone()),
            None,
            "node_dev",
        ),
        issue_ticket(
            "inv_no_trn",
            InvocationKind::Work,
            Some(session.id.clone()),
            None,
            None,
            "node_dev",
        ),
        issue_ticket(
            "inv_consult",
            InvocationKind::Consult,
            Some(session.id.clone()),
            Some(turn_id.clone()),
            None,
            "node_dev",
        ),
    ] {
        let (st, res) = mcp_call(
            &daemon,
            &bad_ticket,
            "ask_user",
            json!({ "questions": [q("Q?")] }),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        assert!(is_mcp_error(&res), "expected refusal: {res}");
    }

    // 2. Secret refusal & scrubbing across question, why, choices[*], and default_answer
    //    (plus a control-char-obfuscated secret).
    let (secret, secret_tail) = runtime_secret();
    assert!(
        flow_daemon::secret_scan::detect_secret_pattern(&secret).is_some(),
        "synthetic runtime secret must trigger secret detector"
    );
    let obfuscated = secret.replacen('-', "-\u{200b}", 1);
    let secret_ticket = issue_ticket(
        "inv_secret",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        Some(card_id.clone()),
        "node_dev",
    );
    let bad_questions = [
        json!({ "question": format!("Use {secret}?"), "why": "w", "default_answer": "no" }),
        json!({ "question": "Which key?", "why": format!("saw {secret}"), "default_answer": "no" }),
        json!({
            "question": "Pick one?",
            "why": "w",
            "choices": [format!("opt {secret}"), "clean"],
            "default_answer": "clean"
        }),
        json!({ "question": "Fallback?", "why": "w", "default_answer": format!("def {secret}") }),
        json!({ "question": format!("Obfuscated {obfuscated}?"), "why": "w", "default_answer": "no" }),
    ];
    for bad in bad_questions {
        let (st, res) = mcp_call(
            &daemon,
            &secret_ticket,
            "ask_user",
            json!({ "questions": [bad] }),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        assert!(is_mcp_error(&res), "secret must be refused: {res}");
        assert!(
            !res.to_string().contains(&secret_tail),
            "refusal leaked secret: {res}"
        );
    }

    let store = daemon.state().workspaces.open(ws.path()).await?;
    assert!(
        store
            .db()
            .list_session_questions(&session.id)
            .await?
            .is_empty(),
        "refused secret calls must store nothing in user_questions"
    );
    let logged_secret_calls: Vec<ToolCallRecord> = send_json(
        &daemon,
        Method::GET,
        "/api/invocations/inv_secret/tool-calls",
        None,
    )
    .await?;
    assert_eq!(logged_secret_calls.len(), 5);
    for rec in &logged_secret_calls {
        assert!(rec.is_error);
        assert!(
            !rec.args_json.contains(&secret_tail) && !rec.result_preview.contains(&secret_tail),
            "tool_calls leaked secret: {rec:?}"
        );
    }
    let leaked_events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE payload_json LIKE ?1")
            .bind(format!("%{secret_tail}%"))
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(leaked_events, 0, "events table leaked secret");

    // 3. Flow cap `max_questions_per_asking = 2`: 3 questions refused, then 2 accepted on the same ticket!
    let card_t1 = issue_ticket(
        "inv_card_1",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        Some(card_id.clone()),
        "node_dev",
    );
    let (_, over_cap) = mcp_call(
        &daemon,
        &card_t1,
        "ask_user",
        json!({ "questions": [q("Q1?"), q("Q2?"), q("Q3?")] }),
    )
    .await?;
    assert!(is_mcp_error(&over_cap), "{over_cap}");
    assert!(
        over_cap["result"]["structuredContent"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("1 to 2 questions; this one holds 3")),
        "{over_cap}"
    );

    let seq_before = store.db().event_store().last_seq().await?;
    let (_, accepted1) = mcp_call(
        &daemon,
        &card_t1,
        "ask_user",
        json!({ "questions": [q("Which database?"), q("Which cache?")] }),
    )
    .await?;
    assert!(!is_mcp_error(&accepted1), "{accepted1}");
    let sc1 = &accepted1["result"]["structuredContent"];
    assert_eq!(sc1["result"], "accepted");
    assert!(
        sc1["note"]
            .as_str()
            .is_some_and(|n| n.contains("Stop now") && n.contains("Recorded 2 questions")),
        "{sc1}"
    );

    let card_questions = store
        .db()
        .list_card_questions(&session.id, &card_id)
        .await?;
    assert_eq!(card_questions.len(), 2);
    assert!(card_questions.iter().all(|row| {
        row.round_number == 1
            && row.invocation_id == "inv_card_1"
            && row.card_id.as_ref() == Some(&card_id)
            && row.answered_by.is_none()
    }));

    let events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: Some(session.id.clone()),
                run_id: None,
            },
            seq_before,
            50,
        )
        .await?;
    let asked_events: Vec<_> = events
        .iter()
        .filter_map(|ev| {
            if let EventPayload::Session(SessionEvent::QuestionAsked { from, text, .. }) =
                &ev.payload
            {
                Some((ev, from, text.as_str()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(asked_events.len(), 2);
    for (ev, from, _) in &asked_events {
        assert_eq!(
            *from,
            &Actor::Agent {
                agent_id: AgentId::from("agt_starter_backend")
            }
        );
        assert_eq!(ev.card_id.as_ref(), Some(&card_id));
        assert_eq!(ev.turn_id.as_ref(), Some(&turn_id));
        assert_eq!(ev.node_id.as_ref(), Some(&NodeId::from("node_dev")));
        assert_eq!(ev.invocation_id.as_deref(), Some("inv_card_1"));
    }

    // 4. Second `ask_user` call in the SAME invocation (`inv_card_1`) is ALWAYS refused — both on
    //    the same ticket AND on a fresh ticket sharing `inv_card_1` — even though a card allows 2 rounds!
    for same_inv_ticket in [
        card_t1,
        issue_ticket(
            "inv_card_1",
            InvocationKind::Work,
            Some(session.id.clone()),
            Some(turn_id.clone()),
            Some(card_id.clone()),
            "node_dev",
        ),
    ] {
        let (_, second) = mcp_call(
            &daemon,
            &same_inv_ticket,
            "ask_user",
            json!({ "questions": [q("Brand new in same run?")] }),
        )
        .await?;
        assert!(
            is_mcp_error(&second),
            "second ask_user in one run must be refused: {second}"
        );
    }
    assert_eq!(
        store
            .db()
            .list_card_questions(&session.id, &card_id)
            .await?
            .len(),
        2
    );

    // 5. Answer the first card question, then in round 2 (`inv_card_2`):
    //    - Only-known questions (case/whitespace variant) -> refused (`OnlyKnown`).
    //    - Mix of 1 known + 1 new -> accepted, records ONLY the new one (round 2), and `note`
    //      returns the known answer!
    let _: Value = send_json(
        &daemon,
        Method::POST,
        &format!(
            "/api/sessions/{}/cards/{card_id}/questions/answer",
            session.id
        ),
        Some(json!({
            "answers": [
                { "question_id": card_questions[0].id, "mode": "choice", "answer": "Postgres" },
                { "question_id": card_questions[1].id, "mode": "default" }
            ]
        })),
    )
    .await?;

    let card_t2 = issue_ticket(
        "inv_card_2",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        Some(card_id.clone()),
        "node_dev",
    );
    let (_, only_known) = mcp_call(
        &daemon,
        &card_t2,
        "ask_user",
        json!({ "questions": [q("  WHICH   database? ")] }),
    )
    .await?;
    assert!(is_mcp_error(&only_known), "{only_known}");

    let (_, round2_ok) = mcp_call(
        &daemon,
        &card_t2,
        "ask_user",
        json!({ "questions": [q("  which DATABASE? "), q("Which port?")] }),
    )
    .await?;
    assert!(!is_mcp_error(&round2_ok), "{round2_ok}");
    let note2 = round2_ok["result"]["structuredContent"]["note"]
        .as_str()
        .unwrap_or_default();
    assert!(
        note2.contains("Recorded 1 question.") && note2.contains("Postgres"),
        "note must list already-known answer: {note2}"
    );
    let after_round2 = store
        .db()
        .list_card_questions(&session.id, &card_id)
        .await?;
    assert_eq!(after_round2.len(), 3);
    assert_eq!(after_round2[2].round_number, 2);
    assert_eq!(after_round2[2].prompt_text, "Which port?");

    // Third round on the card (`inv_card_3`) -> refused (`NoAskingLeft`).
    let card_t3 = issue_ticket(
        "inv_card_3",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        Some(card_id.clone()),
        "node_dev",
    );
    let (_, round3_refused) = mcp_call(
        &daemon,
        &card_t3,
        "ask_user",
        json!({ "questions": [q("One too many?")] }),
    )
    .await?;
    assert!(is_mcp_error(&round3_refused), "{round3_refused}");

    // 6. Turn-scoped asking (`card_id = None`): second asking refused without `ask_more: true`,
    //    and accepted when answered with `ask_more: true`.
    let turn_t1 = issue_ticket(
        "inv_turn_1",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        None,
        "node_dev",
    );
    let (_, turn_r1) = mcp_call(
        &daemon,
        &turn_t1,
        "ask_user",
        json!({ "questions": [q("Turn scope Q1?")] }),
    )
    .await?;
    assert!(!is_mcp_error(&turn_r1), "{turn_r1}");
    let turn_q1 = store
        .db()
        .list_session_questions(&session.id)
        .await?
        .into_iter()
        .find(|row| row.invocation_id == "inv_turn_1")
        .ok_or("turn_q1")?;
    let _: Value = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/questions/answer", session.id),
        Some(json!({
            "answers": [{ "question_id": turn_q1.id, "mode": "default" }]
        })),
    )
    .await?;
    let turn_t2_no_more = issue_ticket(
        "inv_turn_2",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        None,
        "node_dev",
    );
    let (_, no_more_refused) = mcp_call(
        &daemon,
        &turn_t2_no_more,
        "ask_user",
        json!({ "questions": [q("Turn scope Q2 without ask_more?")] }),
    )
    .await?;
    assert!(is_mcp_error(&no_more_refused), "{no_more_refused}");

    // Another node on the turn answered WITH `ask_more: true` MAY ask a second time.
    let other_t1 = issue_ticket(
        "inv_other_1",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        None,
        "node_other",
    );
    assert!(!is_mcp_error(
        &mcp_call(
            &daemon,
            &other_t1,
            "ask_user",
            json!({ "questions": [q("Other turn Q1?")] }),
        )
        .await?
        .1
    ));
    let other_q1 = store
        .db()
        .list_session_questions(&session.id)
        .await?
        .into_iter()
        .find(|row| row.invocation_id == "inv_other_1")
        .ok_or("other_q1")?;
    let _: Value = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/questions/answer", session.id),
        Some(json!({
            "answers": [{ "question_id": other_q1.id, "mode": "default" }],
            "ask_more": true
        })),
    )
    .await?;
    let other_t2 = issue_ticket(
        "inv_other_2",
        InvocationKind::Work,
        Some(session.id.clone()),
        Some(turn_id.clone()),
        None,
        "node_other",
    );
    let (_, other_r2) = mcp_call(
        &daemon,
        &other_t2,
        "ask_user",
        json!({ "questions": [q("Other turn Q2 after ask_more?")] }),
    )
    .await?;
    assert!(!is_mcp_error(&other_r2), "{other_r2}");

    daemon.shutdown().await;
    Ok(())
}

/// Installs a fake CLI shim for `binary` (`claude` or `codex`) that records each node's CLI args,
/// ticket presence, and `PATH` in `<rec_dir>/<FLOW_NODE_ID>.rec`, and optionally drives
/// `fake-cli-provider.mjs` to call `ask_user` or `ask_agent` based on per-node files in `cmd_dir`.
fn install_fake_shim(bin_dir: &Path, rec_dir: &Path, cmd_dir: &Path, binary: &str) -> TestResult {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let script = format!(
        r#"#!/usr/bin/env sh
if [ -n "$FLOW_NODE_ID" ]; then
  rec='{rec}'/"$FLOW_NODE_ID".rec
  {{
    echo "=== INVOCATION ==="
    for a in "$@"; do echo "ARG $a"; done
    if [ -n "$PROMETHEON_RUN_TICKET" ]; then echo "TICKET set"; else echo "TICKET unset"; fi
    echo "PATH $PATH"
  }} >> "$rec"
  if [ -f '{cmd}'/"$FLOW_NODE_ID".env ]; then
    set -a
    . '{cmd}'/"$FLOW_NODE_ID".env
    set +a
  fi
  cat > "$rec.stdin"
  exec node '{fixture}' --provider '{binary}' "$@" < "$rec.stdin"
fi
exec node '{fixture}' --provider '{binary}' "$@"
"#,
        rec = rec_dir.display(),
        cmd = cmd_dir.display(),
        fixture = fixture.display(),
    );
    let shim = bin_dir.join(binary);
    std::fs::write(&shim, script)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn create_cli_agent(
    d: &RunningDaemon,
    name: &str,
    provider: &str,
    model: &str,
    output_contract: OutputContract,
) -> TestResult<AgentId> {
    let req = CreateAgentProfileRequest {
        project_id: None,
        name: name.to_owned(),
        role: "Worker".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::from(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: "You build software.".to_owned(),
            main_prompt: "Complete {{brief}}.".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(29),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let created: AgentProfile = send_json(
        d,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(req)?),
    )
    .await?;
    Ok(created.id)
}

fn agent_node(id: &str, step_id: &str, agent_id: &AgentId, out: OutputKind) -> FlowNode {
    let kind = NodeKind::Agent {
        agent_id: Some(agent_id.clone()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(out),
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: Some(FlowNodeUiMeta {
            turn_id: Some(StepId::from(step_id)),
            ..FlowNodeUiMeta::default()
        }),
    }
}

fn start_edge(to: &str) -> FlowEdge {
    FlowEdge {
        id: format!("e_start_{to}"),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: NodeId::from(to),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

fn anchor_node(id: &str, kind: NodeKind) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

async fn wait_run_status(
    d: &RunningDaemon,
    run_id: &RunId,
    expected: RunStatus,
) -> TestResult<RunDetailsResponse> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let details: RunDetailsResponse =
            send_json(d, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
        if !matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        ) {
            assert_eq!(details.summary.status, expected, "{details:?}");
            return Ok(details);
        }
        if Instant::now() >= deadline {
            return Err(format!("run {run_id} timed out: {details:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn wait_run(d: &RunningDaemon, run_id: &RunId) -> TestResult<RunDetailsResponse> {
    wait_run_status(d, run_id, RunStatus::Succeeded).await
}

fn session_ctx(
    session_id: &SessionId,
    turn_id: &TurnId,
    card: Option<flow_contracts::SessionCard>,
) -> SessionRunContext {
    SessionRunContext {
        session_id: session_id.clone(),
        turn_id: turn_id.clone(),
        brief: "Implement the feature.".to_owned(),
        card,
        repair: None,
        feedback: None,
        no_send_back: BTreeSet::new(),
        resume: None,
        breakpoints: None,
        node_overrides: BTreeMap::new(),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: BTreeSet::new(),
        given: None,
        node_kinds: BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
        earlier_tries: Default::default(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grant_and_prompt_agree_across_policies_app_tools_checker_adviser_consult_standalone_and_path_helper()
-> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, bin_dir, rec_dir, cmd_dir, ws_dir) = (
        tmp.path().join("data"),
        tmp.path().join("bin"),
        tmp.path().join("rec"),
        tmp.path().join("cmd"),
        tmp.path().join("ws"),
    );
    for dir in [&bin_dir, &rec_dir, &cmd_dir, &ws_dir] {
        std::fs::create_dir_all(dir)?;
    }
    install_fake_shim(&bin_dir, &rec_dir, &cmd_dir, "claude")?;
    install_fake_shim(&bin_dir, &rec_dir, &cmd_dir, "codex")?;

    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin_dir]),
        Duration::from_millis(1_500),
    ));
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir,
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        detector,
    )
    .await?;

    let project: Value = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "QuestionsE2E", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let mut session: Session = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "title": "Questions E2E",
            "brief": "Build it",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    session = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(json!({
            "title": "Card A",
            "brief": "Card work",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;
    let card = session.cards.first().ok_or("card")?.clone();
    let turn_id = TurnId::from("trn_e2e");

    let claude_text = create_cli_agent(
        &daemon,
        "Claude Worker",
        "ClaudeCode",
        "claude-sonnet-4-6",
        OutputContract::Any,
    )
    .await?;
    let claude_peer = create_cli_agent(
        &daemon,
        "Claude Peer",
        "ClaudeCode",
        "claude-sonnet-4-6",
        OutputContract::Any,
    )
    .await?;
    let claude_verdict = create_cli_agent(
        &daemon,
        "Claude Verdict",
        "ClaudeCode",
        "claude-sonnet-4-6",
        OutputContract::Verdict,
    )
    .await?;
    let codex_worker = create_cli_agent(
        &daemon,
        "Codex Worker",
        "Codex",
        "gpt-5.4",
        OutputContract::Any,
    )
    .await?;

    // Configure:
    // - `worker_ask` (ClaudeCode, MCP) in `stp_when`: calls `ask_user` twice (`FAKE_CLI_ASK_USER_REPEAT=2`)
    //   so call 1 succeeds and call 2 is refused, AND calls `ask_agent` on `peer_consult` so we can
    //   inspect `peer_consult`'s Consult invocation!
    // - `codex_helper` (Codex, non-MCP PATH helper) in `stp_always`: runs `prometheon-tool ask-user`
    //   via `PATH` when the binary is already built in target/debug, or via HTTP fallback in a
    //   standalone `--test` invocation, while we also call `run_helper_command("ask-user", ...)`
    //   directly against the live loopback `/mcp` endpoint below!
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .ok_or("exe parent")?;
    let built_helper = [
        exe_dir.join("prometheon-tool"),
        exe_dir
            .parent()
            .map_or_default(|p| p.join("prometheon-tool")),
    ]
    .into_iter()
    .find(|p| p.is_file());
    if let Some(ref src_helper) = built_helper {
        let dest = exe_dir.join("prometheon-tool");
        if !dest.exists() {
            let _ = std::os::unix::fs::symlink(src_helper, &dest);
        }
    }
    let codex_transport = if exe_dir.join("prometheon-tool").is_file() {
        "helper"
    } else {
        "http"
    };

    let http_result_file = tmp.path().join("http_ask_results.json");
    let helper_result_file = tmp.path().join("helper_ask_results.json");
    let ask_http_payload = json!({
        "questions": [{
            "question": "Which auth flow?",
            "why": "Shapes the session middleware.",
            "choices": ["Passkey", "Session cookie"],
            "default_answer": "Session cookie"
        }]
    });
    let ask_helper_payload = json!({
        "questions": [{
            "question": "Which queue backend?",
            "why": "Shapes worker retries.",
            "default_answer": "In-process"
        }]
    });
    let consult_calls = json!([{
        "name": "ask_agent",
        "arguments": { "agent_id": claude_peer, "question": "Does the API stay stateless?" }
    }]);
    std::fs::write(
        cmd_dir.join("worker_ask.env"),
        format!(
            "FAKE_CLI_TOOL_CALLS='{}'\nFAKE_CLI_ASK_USER_JSON='{}'\nFAKE_CLI_ASK_USER_REPEAT=2\nFAKE_CLI_ASK_USER_RESULT_FILE='{}'\n",
            consult_calls,
            ask_http_payload,
            http_result_file.display()
        ),
    )?;
    std::fs::write(
        cmd_dir.join("codex_helper.env"),
        format!(
            "FAKE_CLI_ASK_USER_JSON='{}'\nFAKE_CLI_ASK_USER_TRANSPORT={}\nFAKE_CLI_ASK_USER_RESULT_FILE='{}'\n",
            ask_helper_payload,
            codex_transport,
            helper_result_file.display()
        ),
    )?;

    let step = |id: &str, order: u32| -> TestResult<FlowTurnDef> {
        Ok(serde_json::from_value(json!({
            "id": id,
            "order_index": order,
            "title": id,
            "description": ""
        }))?)
    };

    // Flow has `question_policy = WhenUnclear`:
    // 1. `stp_when`: `worker_ask` (offered), `peer_consult` (offered as work, NOT offered when consulted),
    //    `checker_node` (`check_by` -> NOT offered).
    // 2. `stp_never`: `question_policy = Never` -> `worker_never` (NOT offered).
    // 3. `stp_tools_off`: `app_tools = [SaveArtifact]` -> `worker_tools_off` (NOT offered, but
    //    granted `save_artifact`, so it has a ticket).
    // 4. `stp_always`: `question_policy = Always`, `app_tools = [AskUser]` -> `codex_helper` (offered via PATH helper).
    // 5. `stp_gate`: `PerCardLoop` + `ApproveCard` -> `adviser_node` (Verdict adviser -> NOT offered),
    //    `gate_writer` (Text worker -> offered).
    let mut stp_when = step("stp_when", 1)?;
    stp_when.check_by = Some(NodeId::from("checker_node"));

    let mut stp_never = step("stp_never", 2)?;
    stp_never.question_policy = Some(QuestionAskingPolicy::Never);

    let mut stp_tools_off = step("stp_tools_off", 3)?;
    stp_tools_off.app_tools = Some(vec![flow_contracts::AgentToolName::SaveArtifact]);

    let mut stp_always = step("stp_always", 4)?;
    stp_always.question_policy = Some(QuestionAskingPolicy::Always);
    stp_always.app_tools = Some(vec![flow_contracts::AgentToolName::AskUser]);

    let mut stp_gate = step("stp_gate", 5)?;
    stp_gate.step_mode = Some(StepMode::PerCardLoop);
    stp_gate.gate = Some(serde_json::from_value(json!({ "kind": "approve_card" }))?);

    let talk_line = FlowTalkLineDef {
        id: "tl_ask_peer".to_owned(),
        from_node: NodeId::from("worker_ask"),
        to_node: NodeId::from("peer_consult"),
        direction: Some(TalkDirection::OneWay),
        turn_id: Some(StepId::from("stp_when")),
        enabled: None,
        max_messages: None,
        purpose: None,
        step_overrides: None,
    };

    let flow_non_asking = FlowGraph {
        id: FlowId::from("flw_questions_matrix"),
        name: "Questions Matrix".to_owned(),
        description: String::new(),
        nodes: vec![
            anchor_node("start", NodeKind::Start {}),
            agent_node("peer_consult", "stp_when", &claude_peer, OutputKind::Text),
            agent_node(
                "checker_node",
                "stp_when",
                &claude_verdict,
                OutputKind::Verdict,
            ),
            agent_node("worker_never", "stp_never", &claude_text, OutputKind::Text),
            agent_node(
                "worker_tools_off",
                "stp_tools_off",
                &claude_text,
                OutputKind::Text,
            ),
            agent_node(
                "adviser_node",
                "stp_gate",
                &claude_verdict,
                OutputKind::Verdict,
            ),
            agent_node("gate_writer", "stp_gate", &claude_text, OutputKind::Text),
            anchor_node("end", NodeKind::End {}),
        ],
        edges: vec![
            start_edge("peer_consult"),
            start_edge("checker_node"),
            start_edge("worker_never"),
            start_edge("worker_tools_off"),
            start_edge("adviser_node"),
            start_edge("gate_writer"),
        ],
        ui_meta: Some(FlowGraphUiMeta {
            // `stp_always` has no node here (it runs in its own flow below), and a step with no
            // node is refused at start (CUSTOM-01).
            turns: vec![stp_when.clone(), stp_never, stp_tools_off, stp_gate],
            question_policy: Some(QuestionAskingPolicy::WhenUnclear),
            ..FlowGraphUiMeta::default()
        }),
    };

    let started_non_asking = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(flow_non_asking),
            workspace_root: Some(ws_dir.clone()),
            session: Some(Box::new(session_ctx(
                &session.id,
                &turn_id,
                Some(card.clone()),
            ))),
        })
        .await
        .map_err(|e| format!("start_run non_asking: {e:?}"))?;
    let mut details = wait_run(&daemon, &started_non_asking.run_id).await?;

    // Each asking node ends its step run cleanly as `RunStatus::Cancelled` (QUESTIONS-04B AC1).
    let flow_worker_ask = FlowGraph {
        id: FlowId::from("flw_questions_worker_ask"),
        name: "Questions Worker Ask".to_owned(),
        description: String::new(),
        nodes: vec![
            anchor_node("start", NodeKind::Start {}),
            agent_node("worker_ask", "stp_when", &claude_text, OutputKind::Text),
            anchor_node("end", NodeKind::End {}),
        ],
        edges: vec![start_edge("worker_ask")],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![stp_when],
            talk_lines: None,
            question_policy: Some(QuestionAskingPolicy::WhenUnclear),
            ..FlowGraphUiMeta::default()
        }),
    };
    let started_worker_ask = daemon
        .state()
        .run_manager
        .start_run_from(
            RunLaunch::Graph {
                flow: Box::new(flow_worker_ask),
                workspace_root: Some(ws_dir.clone()),
                session: Some(Box::new(session_ctx(
                    &session.id,
                    &turn_id,
                    Some(card.clone()),
                ))),
            },
            None,
            None,
            ExternalTalk {
                peers: vec![AnswerOnlyPeer {
                    node_id: NodeId::from("peer_consult"),
                    agent_id: Some(claude_peer.clone()),
                    overrides: None,
                }],
                lines: vec![talk_line],
            },
        )
        .await
        .map_err(|e| format!("start_run worker_ask: {e:?}"))?;
    let details_worker_ask =
        wait_run_status(&daemon, &started_worker_ask.run_id, RunStatus::Cancelled).await?;
    details.nodes.extend(details_worker_ask.nodes);

    let flow_codex_ask = FlowGraph {
        id: FlowId::from("flw_questions_codex_ask"),
        name: "Questions Codex Ask".to_owned(),
        description: String::new(),
        nodes: vec![
            anchor_node("start", NodeKind::Start {}),
            agent_node(
                "codex_helper",
                "stp_always",
                &codex_worker,
                OutputKind::Text,
            ),
            anchor_node("end", NodeKind::End {}),
        ],
        edges: vec![start_edge("codex_helper")],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![stp_always],
            question_policy: Some(QuestionAskingPolicy::WhenUnclear),
            ..FlowGraphUiMeta::default()
        }),
    };
    let started_codex_ask = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(flow_codex_ask),
            workspace_root: Some(ws_dir.clone()),
            session: Some(Box::new(session_ctx(
                &session.id,
                &turn_id,
                Some(card.clone()),
            ))),
        })
        .await
        .map_err(|e| format!("start_run codex_ask: {e:?}"))?;
    let details_codex_ask =
        wait_run_status(&daemon, &started_codex_ask.run_id, RunStatus::Cancelled).await?;
    details.nodes.extend(details_codex_ask.nodes);
    let started = started_worker_ask;

    // A node gets a ticket when it is offered `ask_user` or its step lists another app tool.
    let check_node = |id: &str, want_offered: bool, want_phrase: &str| -> TestResult {
        let rec = std::fs::read_to_string(rec_dir.join(format!("{id}.rec")))?;
        assert_eq!(
            rec.contains("TICKET set"),
            want_offered || id == "worker_tools_off",
            "{id} ticket mismatch: {rec}"
        );
        let snap = details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == id)
            .ok_or_else(|| format!("missing node snapshot {id}"))?;
        let composed = snap
            .composed_prompt
            .as_ref()
            .ok_or_else(|| format!("missing composed_prompt on {id}"))?;
        assert!(
            composed.rendered.contains(want_phrase),
            "{id} prompt missing '{want_phrase}': {}",
            composed.rendered
        );
        assert!(
            composed.rendered.contains(NO_PROSE_QUESTIONS_RULE),
            "{id} prompt missing NO_PROSE_QUESTIONS_RULE: {}",
            composed.rendered
        );
        assert_eq!(
            composed
                .rendered
                .contains("You may ask the person with the `ask_user` tool."),
            want_offered,
            "{id} grant/prompt disagreement: {}",
            composed.rendered
        );
        Ok(())
    };

    check_node(
        "worker_ask",
        true,
        "Ask only what you cannot settle from the request, the documents and your card",
    )?;
    // `peer_consult` ran twice: once as a Work node (`TICKET set`, `--mcp-config`) and once as a
    // Consult for `worker_ask` (`TICKET unset`, no `--mcp-config`).
    let peer_rec = std::fs::read_to_string(rec_dir.join("peer_consult.rec"))?;
    let peer_runs: Vec<&str> = peer_rec
        .split("=== INVOCATION ===")
        .filter(|s| !s.trim().is_empty())
        .collect();
    assert_eq!(peer_runs.len(), 2, "{peer_rec}");
    assert!(
        peer_runs
            .iter()
            .any(|r| r.contains("TICKET set") && r.contains("ARG --mcp-config")),
        "peer_consult work run must be wired for tools: {peer_rec}"
    );
    assert!(
        peer_runs
            .iter()
            .any(|r| r.contains("TICKET unset") && !r.contains("ARG --mcp-config")),
        "peer_consult consult run must get no ticket and no MCP server: {peer_rec}"
    );
    let peer_snap = details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "peer_consult")
        .and_then(|n| n.composed_prompt.as_ref())
        .ok_or("peer_consult composed_prompt")?;
    assert!(
        peer_snap
            .rendered
            .contains("You may ask the person with the `ask_user` tool.")
            && peer_snap.rendered.contains(NO_PROSE_QUESTIONS_RULE),
        "{}",
        peer_snap.rendered
    );
    // The checker of an asking step hands open points on instead of settling them (#24).
    check_node("checker_node", false, OTHERS_ASK)?;
    check_node(
        "worker_never",
        false,
        "You cannot ask the person in this run: settle every open point yourself.",
    )?;
    check_node(
        "worker_tools_off",
        false,
        "You cannot ask the person in this run: settle every open point yourself.",
    )?;
    check_node(
        "codex_helper",
        true,
        "Ask the person before you start the work, even when the request looks complete",
    )?;
    check_node("adviser_node", false, OTHERS_ASK)?;
    check_node(
        "gate_writer",
        true,
        "You may ask the person with the `ask_user` tool.",
    )?;

    // Verify Consult invocation of `peer_consult` got NO `ask_user` prompt offer!
    let invocations: Vec<InvocationRecord> = send_json(
        &daemon,
        Method::GET,
        &format!("/api/runs/{}/invocations", started.run_id),
        None,
    )
    .await?;
    let consult_inv = invocations
        .iter()
        .find(|inv| {
            inv.node_id.as_str() == "peer_consult" && inv.kind == Some(InvocationKind::Consult)
        })
        .ok_or_else(|| format!("missing consult invocation of peer_consult: {invocations:?}"))?;
    let consult_sys: String = consult_inv
        .prompt
        .as_ref()
        .ok_or("consult prompt")?
        .system_parts
        .iter()
        .map(|p| p.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    assert!(
        consult_sys.contains(OTHERS_ASK),
        "consult prompt must say it cannot ask: {consult_sys}"
    );
    assert!(!consult_sys.contains("You may ask the person with the `ask_user` tool."));

    // Verify `worker_ask`'s 2 HTTP calls: call 0 accepted, call 1 refused (second call in one run)!
    let http_replies: Value = serde_json::from_str(&std::fs::read_to_string(&http_result_file)?)?;
    assert_eq!(http_replies[0]["status"], 200);
    assert_eq!(http_replies[0]["body"]["result"]["isError"], false);
    assert_eq!(
        http_replies[0]["body"]["result"]["structuredContent"]["result"],
        "accepted"
    );
    assert_eq!(http_replies[1]["status"], 200);
    assert_eq!(
        http_replies[1]["body"]["result"]["isError"], true,
        "second ask_user in same CLI process must be refused: {http_replies}"
    );

    // Verify `codex_helper`'s asking call succeeded, and verify `run_helper_command("ask-user", ...)`
    // directly against the live loopback `/mcp` endpoint!
    let helper_replies: Value =
        serde_json::from_str(&std::fs::read_to_string(&helper_result_file)?)?;
    if codex_transport == "helper" {
        assert_eq!(helper_replies[0]["exitCode"], 0, "{helper_replies}");
        assert_eq!(
            helper_replies[0]["body"]["result"], "accepted",
            "{helper_replies}"
        );
    } else {
        assert_eq!(helper_replies[0]["status"], 200, "{helper_replies}");
        assert_eq!(
            helper_replies[0]["body"]["result"]["structuredContent"]["result"], "accepted",
            "{helper_replies}"
        );
    }

    let direct_helper_ticket = daemon.state().tool_service.issue(
        ToolContext {
            invocation_id: "inv_direct_helper".to_owned(),
            run_id: started.run_id.clone(),
            node_id: NodeId::from("codex_helper"),
            kind: InvocationKind::Work,
            session_id: Some(session.id.clone()),
            turn_id: Some(turn_id.clone()),
            card_id: Some(card.id.clone()),
            workspace_root: ws_dir.clone(),
            working_dir: ws_dir.clone(),
            asset_worker: None,
            grants: ToolGrantSet {
                tools: vec![flow_contracts::AgentToolName::AskUser],
                ask_agents: Vec::new(),
                writable_paths: Vec::new(),
            },
            output_contract: OutputContract::Any,
        },
        Duration::from_secs(60),
    );
    let endpoint_url = format!("http://{}/mcp", daemon.addr());
    let ticket_raw = direct_helper_ticket.expose().to_owned();
    let direct_args = json!({
        "questions": [{
            "question": "Which retry jitter?",
            "why": "Avoids thundering herds.",
            "default_answer": "Full jitter"
        }]
    })
    .to_string();
    let (helper_code, helper_out) = tokio::task::spawn_blocking(move || {
        flow_harnesses::tool_transport::path_helper::run_helper_command(
            "ask-user",
            &direct_args,
            &endpoint_url,
            &ticket_raw,
        )
    })
    .await?;
    assert_eq!(helper_code, 0, "{helper_out}");
    let helper_json: Value = serde_json::from_str(&helper_out)?;
    assert_eq!(helper_json["result"], "accepted", "{helper_json}");

    // `worker_ask`, `codex_helper`, and `run_helper_command("ask-user", ...)` recorded their pending questions!
    let store = daemon.state().workspaces.open(&ws_dir).await?;
    let stored_questions = store
        .db()
        .list_card_questions(&session.id, &card.id)
        .await?;
    let texts: Vec<&str> = stored_questions
        .iter()
        .map(|q| q.prompt_text.as_str())
        .collect();
    assert!(texts.contains(&"Which auth flow?"), "{texts:?}");
    assert!(texts.contains(&"Which queue backend?"), "{texts:?}");
    assert!(texts.contains(&"Which retry jitter?"), "{texts:?}");
    assert_eq!(stored_questions.len(), 3, "{stored_questions:?}");

    // Standalone flow run (`session: None`) with `question_policy = Always`: neither granted `ask_user`
    // nor given `## Questions for the person` in its prompt!
    let mut standalone_step = step("stp_standalone", 1)?;
    standalone_step.question_policy = Some(QuestionAskingPolicy::Always);
    let standalone_flow = FlowGraph {
        id: FlowId::from("flw_standalone_always"),
        name: "Standalone".to_owned(),
        description: String::new(),
        nodes: vec![
            anchor_node("start", NodeKind::Start {}),
            agent_node(
                "solo_worker",
                "stp_standalone",
                &claude_text,
                OutputKind::Text,
            ),
            anchor_node("end", NodeKind::End {}),
        ],
        edges: vec![start_edge("solo_worker")],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![standalone_step],
            question_policy: Some(QuestionAskingPolicy::Always),
            ..FlowGraphUiMeta::default()
        }),
    };
    let solo_started = daemon
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(standalone_flow),
            workspace_root: Some(ws_dir.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("standalone start_run: {e:?}"))?;
    let solo_details = wait_run(&daemon, &solo_started.run_id).await?;
    let solo_rec = std::fs::read_to_string(rec_dir.join("solo_worker.rec"))?;
    assert!(
        solo_rec.contains("TICKET unset"),
        "standalone run must not get a run ticket: {solo_rec}"
    );
    let solo_prompt = solo_details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "solo_worker")
        .and_then(|n| n.composed_prompt.as_ref())
        .ok_or("solo composed_prompt")?;
    assert!(
        !solo_prompt.rendered.contains("## Questions for the person"),
        "standalone run prompt must remain unchanged: {}",
        solo_prompt.rendered
    );

    daemon.shutdown().await;
    Ok(())
}
