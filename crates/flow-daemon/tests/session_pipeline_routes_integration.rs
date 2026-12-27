#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! TREE-01D: the pipeline of a session tree reads the same from any session of it (the flows
//! the top froze, and for each session its pin, card, step, running and waiting nodes, one
//! line, what it handed back and when it ran), and the chat's `session_state` on a parent lists
//! the sessions inside it with the same lines and handovers. Temp folders; no CLI runs.

mod support;

use std::{num::NonZeroU32, path::PathBuf, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    COORDINATOR_NODE_ID, ChildSessionLink, CoordinatorCommandKind as Kind, NodeId, OutputContract,
    RunId, RunTicket, Session, SessionId, SessionPipelineResponse, SessionStatus, StepId,
    ToolGrantSet, TurnStatus, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext,
    coordinator_tools::{COORDINATOR_MCP_PATH, CoordinatorScope},
    workspace_stores::WorkspaceLookup,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A request as the screens send it, or with `ticket` as a CLI's tool bridge does; a null body
/// is a GET.
async fn send(
    d: &RunningDaemon,
    uri: &str,
    ticket: Option<&RunTicket>,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let method = if body.is_null() {
        Method::GET
    } else {
        Method::POST
    };
    let req = (Request::builder().method(method).uri(uri))
        .header(header::HOST, d.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    let req = match ticket {
        Some(t) => req.header(header::AUTHORIZATION, format!("Bearer {}", t.expose())),
        None => req.header(header::ORIGIN, d.origin()),
    };
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// `parent`'s session inside, `id`, started by its flow step `sub` one millisecond later.
fn inside(parent: &Session, id: &str, status: SessionStatus) -> TestResult<Session> {
    let mut path = (parent.child_of.as_ref()).map_or_else(Vec::new, |l| l.session_path.clone());
    path.push(parent.id.clone());
    let mut kid = parent.clone();
    (kid.id, kid.title, kid.status) = (SessionId::new(id), id.to_owned(), status);
    kid.created_at_utc_ms += 1;
    kid.child_of = Some(ChildSessionLink {
        parent_session_id: parent.id.clone(),
        top_session_id: path.first().cloned().ok_or("no top")?,
        parent_node_id: NodeId::new("sub"),
        parent_run_key: format!("key-{id}"),
        attempt: NonZeroU32::MIN,
        depth: NonZeroU32::new(u32::try_from(path.len())?).ok_or("depth")?,
        session_path: path,
        start_commits: Default::default(),
        read_only_status: None,
        card_code: None,
        paused_with_parent: None,
        given_values: None,
    });
    Ok(kid)
}

struct Tree {
    _tmp: TempDir,
    ws: PathBuf,
    d: RunningDaemon,
}

/// `ses_top`, whose flow step `sub` runs `flw_kid` pinned at 2, frozen at its start; inside it
/// `ses_kid` for card C-1 at its step, running `agent-1` and waiting at the gate of `review`;
/// inside that `ses_grand`, paused, asking at `ask`; and `ses_kid2`, which completed and
/// handed back.
async fn tree() -> TestResult<Tree> {
    let tmp = TempDir::new()?;
    let ws = std::fs::canonicalize(tmp.path())?.join("ws");
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, "/api/projects", None, project).await?;
    let turn = json!({"title": "Draw", "round": 1, "requires": "", "human_gate": false,
        "loop_label": null, "agent_names": [],
        "output_spec": {"requirement": "None", "expected_kind": null, "description": ""}});
    let req = json!({"project_id": project["id"], "title": "Top", "brief": "B",
        "yolo_enabled": false, "turns": [turn]});
    let (status, made) = send(&d, "/api/sessions", None, req).await?;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let mut top: Session = serde_json::from_value(made)?;
    let flow: Value = serde_json::from_str(include_str!(
        "../../../definitions/flows/flw_single_agent.json"
    ))?;
    let mut runs_kid = flow.clone();
    runs_kid["subflow_nodes"] = json!([{"node_id": "sub", "label": "Kid", "flow_id": "flw_kid",
        "pinned_version": 2, "output_kind": "Text", "position": {"x": 0, "y": 0}}]);
    top.launch_snapshot = Some(serde_json::from_value(json!({"flow": runs_kid,
        "skipped_step_ids": [], "launched_at_utc_ms": 1,
        "tree_flows": [{"flow_id": "flw_kid", "pinned_version": 2, "flow": flow}]}))?);
    (top.id, top.status, top.current_round) =
        (SessionId::new("ses_top"), SessionStatus::Running, 1);
    top.active_turn_id = None;
    let mut kid = inside(&top, "ses_kid", SessionStatus::NeedsYou)?;
    let first = kid.turns.first_mut().ok_or("no turn")?;
    (first.status, first.step_id) = (TurnStatus::Running, Some(StepId::new("turn_1_work")));
    kid.active_turn_id = Some(first.id.clone());
    (kid.child_of.as_mut().ok_or("no link")?).card_code = Some("C-1".to_owned());
    let grand = inside(&kid, "ses_grand", SessionStatus::Paused)?;
    let kid2 = inside(&top, "ses_kid2", SessionStatus::Completed)?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let db = store.db();
    for one in [&top, &kid, &grand, &kid2] {
        db.create_session(one).await?;
    }
    db.open_gate(&serde_json::from_value(
        json!({"gate_id": "gat_kid", "session_id": "ses_kid",
        "kind": "node_human_review", "version": 1, "prompt": "Approve?", "node_id": "review",
        "opened_at_utc_ms": 1}),
    )?)
    .await?;
    db.save_checkpoint(&serde_json::from_value(json!({"session_id": "ses_kid",
        "turn_id": kid.turns[0].id, "attempt": 1, "state": "running", "run_id": "run_kid",
        "output_validation": [], "updated_at_utc_ms": 1}))?)
        .await?;
    for sql in [
        "INSERT INTO node_runs (run_id, node_id, status, iteration, quota_json, outputs_json)
         VALUES ('run_kid', 'agent-1', 'Running', 1, '{}', '{}')",
        "INSERT INTO user_questions (id, session_id, turn_id, node_id, invocation_id, round_number,
         dedup_key, prompt_text, rationale, choices_json, default_answer, asked_at_utc_ms)
         VALUES ('qst_1', 'ses_grand', 'trn_x', 'ask', 'inv_x', 1, 'k', 'Which?', '', '[]', '', 1)",
    ] {
        sqlx::query(sql).execute(db.pool()).await?;
    }
    let handover = json!({"child_session_id": "ses_kid2", "parent_session_id": "ses_top",
        "top_session_id": "ses_top", "parent_node_id": "sub", "parent_round": 1,
        "parent_iteration": 1, "attempt": 1, "flow_id": "flw_kid", "status": "completed",
        "values": {}, "deliveries": [], "assets": [], "deterministic_note": "Kid completed.",
        "open_items": ["Check the colours"], "created_at_utc_ms": 5});
    (db.insert_handover_with_event(&serde_json::from_value(handover)?, None)).await?;
    Ok(Tree { _tmp: tmp, ws, d })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pipeline_reads_the_same_from_any_session_of_its_tree() -> TestResult {
    let t = tree().await?;
    let mut answers = Vec::new();
    for from in ["ses_grand", "ses_top"] {
        let uri = format!("/api/sessions/{from}/pipeline");
        let (status, body) = send(&t.d, &uri, None, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        answers.push(serde_json::from_value::<SessionPipelineResponse>(body)?);
    }
    assert_eq!(
        answers[0], answers[1],
        "the same pipeline from inside and from the top"
    );
    let p = &answers[0];
    let frozen: Vec<_> = (p.tree_flows.iter())
        .map(|f| (f.flow_id.as_str(), f.pinned_version.map(NonZeroU32::get)))
        .collect();
    assert_eq!(
        (p.top_session_id.as_str(), frozen),
        ("ses_top", vec![("flw_kid", Some(2))])
    );
    let ids = |ids: &[NodeId]| {
        ids.iter()
            .map(|n| n.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    let nodes: Vec<_> = (p.nodes.iter())
        .map(|n| {
            (
                n.session.session_id.as_str(),
                (
                    n.pinned_version.map(NonZeroU32::get),
                    n.card_code.as_deref(),
                ),
                n.current_turn_id.as_ref().map(StepId::as_str),
                (ids(&n.active_node_ids), ids(&n.waiting_node_ids)),
                n.summary.as_str(),
                n.handover.as_ref().map(|h| h.deterministic_note.as_str()),
                n.ended_at_utc_ms.is_some(),
            )
        })
        .collect();
    let (none, step) = (Vec::<String>::new(), Some("turn_1_work"));
    let one = |id: &str| vec![id.to_owned()];
    assert_eq!(
        nodes,
        [
            (
                "ses_top",
                (None, None),
                None,
                (none.clone(), none.clone()),
                "Running, 0 of 1 steps done.",
                None,
                false
            ),
            (
                "ses_kid",
                (Some(2), Some("C-1")),
                step,
                (one("agent-1"), one("review")),
                "Needs you at step 1 of 1, Draw. 1 waiting for you.",
                None,
                false
            ),
            (
                "ses_grand",
                (Some(2), None),
                step,
                (none.clone(), one("ask")),
                "Paused at step 1 of 1, Draw. 1 waiting for you.",
                None,
                false
            ),
            (
                "ses_kid2",
                (Some(2), None),
                None,
                (none.clone(), none),
                "Completed, 0 of 1 steps done.",
                Some("Kid completed."),
                true
            ),
        ]
    );
    let missing = "/api/sessions/ses_none/pipeline";
    assert_eq!(
        send(&t.d, missing, None, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    t.d.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_state_on_a_parent_lists_the_sessions_inside_it_and_their_handovers() -> TestResult
{
    let t = tree().await?;
    let mut inside = Vec::new();
    for asked in ["ses_top", "ses_kid", "ses_grand"] {
        let sid = SessionId::new(asked);
        let ctx = ToolContext {
            invocation_id: format!("inv_{asked}"),
            run_id: RunId::new("run_c"),
            node_id: NodeId::new(COORDINATOR_NODE_ID),
            kind: InvocationKind::Consult,
            session_id: Some(sid.clone()),
            turn_id: None,
            card_id: None,
            workspace_root: t.ws.clone(),
            working_dir: t.ws.clone(),
            grants: ToolGrantSet::default(),
            output_contract: OutputContract::Any,
            asset_worker: None,
        };
        let scope = CoordinatorScope::new(sid, None, vec![Kind::SessionState], 0);
        let ticket =
            (t.d.state().tool_service).issue_coordinator(ctx, scope, Duration::from_secs(60));
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "session_state", "arguments": {}}});
        let ticket = ticket.ok_or("no ticket")?;
        let (status, body) = send(&t.d, COORDINATOR_MCP_PATH, Some(&ticket), call).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        inside.push(body["result"]["structuredContent"]["inside"].clone());
    }
    let ids = |v: &Value| -> Vec<Value> {
        let all = v
            .as_array()
            .map(|a| a.iter().map(|s| s["session_id"].clone()).collect());
        all.unwrap_or_default()
    };
    assert_eq!(
        ids(&inside[0]),
        [json!("ses_kid"), json!("ses_grand"), json!("ses_kid2")]
    );
    assert_eq!(ids(&inside[1]), [json!("ses_grand")]);
    assert_eq!(
        inside[2],
        Value::Null,
        "a session with none inside lists none"
    );
    let (kid, kid2) = (&inside[0][0], &inside[0][2]);
    assert_eq!(
        (&kid["card_code"], &kid["summary"], &kid["handover"]),
        (
            &json!("C-1"),
            &json!("Needs you at step 1 of 1, Draw. 1 waiting for you."),
            &Value::Null
        )
    );
    assert_eq!(
        (&kid2["flow_step"], &kid2["status"], &kid2["handover"]),
        (
            &json!("sub"),
            &json!("Completed"),
            &json!({"status": "completed", "reason": null, "note": "Kid completed.",
                "open_items": ["Check the colours"]})
        )
    );
    t.d.shutdown().await;
    Ok(())
}
