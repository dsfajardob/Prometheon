//! `GET /api/watch/active` (WALL-01): every agent at work now across sessions, read from what
//! the daemon holds in memory, the longest running first, with nothing stored by the read.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, CardId, EventStore, HarnessId, NewEvent, NodeId, Project, RunId, Session,
    SessionEvent, SessionId, WatchActiveResponse, session_runtime::InvocationKind,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

/// Invocation, session title, agent, card code, card title.
type WallRow<'a> = (&'a str, &'a str, &'a str, Option<&'a str>, Option<&'a str>);
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn session(id: &str, title: &str, project: &Project) -> TestResult<Session> {
    let card = json!({
        "id": "card_1", "session_id": id, "code": "C-7", "title": "Wire the login",
        "brief": "", "column": "InProgress", "group_name": null, "tags": [],
        "depends_on_codes": [], "assigned_agent_name": null, "author_name": "Planner",
        "round": 1, "iteration": 1, "max_iterations": 3, "size": "S", "branch_name": null,
        "commits_count": 0, "passed_qa_first_try": false, "sent_back_count": 0,
        "total_tokens": 0, "updated_at_utc_ms": 1
    });
    Ok(serde_json::from_value(json!({
        "id": id, "project_id": project.id, "flow_id": null, "project_name": project.name,
        "title": title, "brief": "", "status": "Running", "yolo_enabled": false,
        "delivered_round": 0, "current_round": 1,
        "delivery_policy": "AfterEachRoundIntegration", "commit_author_mode": "KeepAgentName",
        "active_turn_id": null, "linked_run_id": null, "turns": [], "cards": [card],
        "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1
    }))?)
}

fn started(session: &str, invocation: &str, agent: &str, card: Option<&str>) -> NewEvent {
    let event = SessionEvent::InvocationStarted {
        invocation_id: invocation.into(),
        kind: InvocationKind::Work,
        run_id: RunId::new("run_watch"),
        node_id: NodeId::new("dev"),
        agent_id: AgentId::new(agent),
        turn_id: None,
        card_id: card.map(CardId::new),
        iteration: 1,
        harness_id: HarnessId::new("fake"),
        model: None,
        expected_output: None,
    };
    NewEvent::session(SessionId::new(session), None, event).with_invocation(invocation)
}

async fn watch(daemon: &RunningDaemon) -> TestResult<WatchActiveResponse> {
    let request = Request::builder()
        .uri("/api/watch/active")
        .header(header::HOST, daemon.addr().to_string())
        .body(Body::empty())?;
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await?;
    if !status.is_success() {
        return Err(format!("{status}: {}", String::from_utf8_lossy(&body)).into());
    }
    Ok(serde_json::from_slice(&body)?)
}

#[tokio::test]
async fn the_watch_wall_lists_the_running_agents_of_every_session_the_oldest_first() -> TestResult {
    let (tmp, ws) = (TempDir::new()?, TempDir::new()?);
    let config = support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(config).await?;
    let body = json!({ "name": "Wall", "description": "", "root_path": ws.path() });
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let created = to_bytes(daemon.router().oneshot(request).await?.into_body(), 1 << 20).await?;
    let project: Project = serde_json::from_slice(&created)?;
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    store
        .db()
        .create_session(&session("ses_a", "Login", &project)?)
        .await?;
    store
        .db()
        .create_session(&session("ses_b", "Billing", &project)?)
        .await?;
    assert_eq!(watch(&daemon).await?.invocations, []);

    let events = store.db().event_store();
    events
        .append(started("ses_a", "inv_1", "agt_gone", Some("card_1")))
        .await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    events
        .append(started("ses_b", "inv_2", "agt_gone", None))
        .await?;
    events
        .append(started("ses_missing", "inv_3", "agt_gone", None))
        .await?;

    let wall = watch(&daemon).await?;
    let rows: Vec<WallRow<'_>> = (wall.invocations.iter())
        .map(|w| {
            (
                w.running.invocation_id.as_str(),
                w.session_title.as_str(),
                w.agent_name.as_str(),
                w.active_card_code.as_deref(),
                w.active_card_title.as_deref(),
            )
        })
        .collect();
    // A session the store does not hold is left out; an agent that is gone shows its id.
    assert_eq!(
        rows,
        [
            (
                "inv_1",
                "Login",
                "agt_gone",
                Some("C-7"),
                Some("Wire the login")
            ),
            ("inv_2", "Billing", "agt_gone", None, None),
        ]
    );
    assert!(
        wall.invocations
            .iter()
            .all(|w| w.project_name == "Wall" && w.state.is_none())
    );

    // An agent that finished leaves the wall.
    let finished = SessionEvent::InvocationFinished {
        invocation_id: "inv_1".into(),
        run_id: RunId::new("run_watch"),
        node_id: NodeId::new("dev"),
        succeeded: true,
        duration_ms: 10,
        error_class: None,
        output_summary: None,
    };
    let finished =
        NewEvent::session(SessionId::new("ses_a"), None, finished).with_invocation("inv_1");
    events.append(finished).await?;
    let left: Vec<String> = (watch(&daemon).await?.invocations.into_iter())
        .map(|w| w.running.invocation_id)
        .collect();
    assert_eq!(left, ["inv_2"]);
    drop(store);
    daemon.shutdown().await;
    Ok(())
}
