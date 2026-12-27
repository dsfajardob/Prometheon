#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! NESTED-05: the tree a session is in, read from any session of it with each one's own waits,
//! tokens and time; only top sessions listed when asked; a session inside is deleted only with
//! its top, whose delete cuts the tree's runs first, removes its card checkouts and keeps every
//! branch. "Needs you" names the path to a waiting session inside (NESTED-05B). Temp folders,
//! sandboxed Git, and only a fake CLI runs.

mod support;

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, CardId, ChildSessionLink, CliProviderDetector, FlowEngineBackend as _,
    GateId, GateKind, HarnessDetection, NodeId, OpenGate, RunKeyScope, Session, SessionId,
    SessionStatus, SessionTreeResponse, TokenUsage, TurnId, WorkspacePaths, session_branch_name,
    session_short_hash,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, start_daemon_with_detector, workspace_stores::WorkspaceLookup,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Detects Hermes at the given script, a fake CLI.
struct FakeHermes(PathBuf);

#[async_trait::async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: flow_contracts::HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: flow_contracts::LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let response = d.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A daemon whose Hermes is `root/hermes`, and a project on `ws`.
async fn start(root: &Path, ws: &Path) -> TestResult<(RunningDaemon, Value)> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(root.join("hermes")));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (status, project) = send(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    Ok((d, project))
}

/// `parent`'s session inside, `id`, as a flow step's start stores it: one level below.
fn inside(
    parent: &Session,
    top: &SessionId,
    id: &str,
    status: SessionStatus,
) -> TestResult<Session> {
    let mut path = (parent.child_of.as_ref()).map_or_else(Vec::new, |l| l.session_path.clone());
    path.push(parent.id.clone());
    let mut kid = parent.clone();
    (kid.id, kid.title, kid.status) = (SessionId::new(id), id.to_owned(), status);
    kid.created_at_utc_ms += 1;
    kid.child_of = Some(ChildSessionLink {
        parent_session_id: parent.id.clone(),
        top_session_id: top.clone(),
        parent_node_id: NodeId::new("sub"),
        parent_run_key: format!("key-{id}"),
        attempt: NonZeroU32::MIN,
        depth: NonZeroU32::new(u32::try_from(path.len())?).ok_or("depth")?,
        session_path: path,
        start_commits: BTreeMap::new(),
        read_only_status: None,
        card_code: None,
        paused_with_parent: None,
        given_values: None,
    });
    Ok(kid)
}

fn gate(sid: &SessionId) -> OpenGate {
    OpenGate {
        gate_id: GateId::new(format!("gat_{sid}")),
        session_id: sid.clone(),
        kind: GateKind::ApproveOutput,
        version: NonZeroU32::MIN,
        prompt: "Approve?".to_owned(),
        turn_id: None,
        card_id: None,
        node_id: None,
        opened_at_utc_ms: 1,
        closed_note: None,
        run_id: None,
        sends_back: None,
    }
}

#[tokio::test]
async fn a_tree_reads_from_any_session_in_it_and_only_top_sessions_are_listed_when_asked()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let (d, project) = start(&root, &ws).await?;
    let turn = json!({"title": "x", "round": 1, "requires": "", "human_gate": false, "loop_label": null,
        "agent_names": [], "output_spec": {"requirement": "None", "expected_kind": null, "description": ""}});
    let req = json!({"project_id": project["id"], "title": "Top", "brief": "B", "yolo_enabled": false, "turns": [turn]});
    let (status, top) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    let top: Session = serde_json::from_value(top)?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let db = store.db();
    // kid waits on a gate and used tokens; grand waits on a question; kid2 ended with a gate open.
    let mut kid = inside(&top, &top.id, "ses_kid", SessionStatus::NeedsYou)?;
    let used = TokenUsage {
        input_tokens: 5,
        output_tokens: 7,
    };
    let first = kid.turns.first_mut().ok_or("no turn")?;
    (first.tokens, first.duration_ms) = (used, 1_500);
    let mut grand = inside(&kid, &top.id, "ses_grand", SessionStatus::Paused)?;
    grand.turns.clear();
    let kid2 = inside(&top, &top.id, "ses_kid2", SessionStatus::Completed)?;
    for one in [&kid, &grand, &kid2] {
        db.create_session(one).await?;
    }
    db.open_gate(&gate(&kid.id)).await?;
    db.open_gate(&gate(&kid2.id)).await?;
    sqlx::query(
        "INSERT INTO user_questions (id, session_id, turn_id, node_id, invocation_id, round_number,
         dedup_key, prompt_text, rationale, choices_json, default_answer, asked_at_utc_ms)
         VALUES ('qst_1', ?1, 'trn_x', 'n', 'inv_x', 1, 'k', 'Which?', '', '[]', '', 1)",
    )
    .bind(grand.id.as_str())
    .execute(db.pool())
    .await?;

    let mut answers = Vec::new();
    for from in [&grand.id, &top.id] {
        let (status, tree) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{from}/tree"),
            Value::Null,
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{tree}");
        answers.push(serde_json::from_value::<SessionTreeResponse>(tree)?);
    }
    assert_eq!(
        answers[0], answers[1],
        "the same tree from a session inside and from the top"
    );
    let tree = &answers[0];
    assert_eq!(tree.top_session_id, top.id);
    let rows: Vec<_> = (tree.rows.iter())
        .map(|r| (r.session_id.as_str(), r.depth, r.waiting_count))
        .collect();
    assert_eq!(
        rows,
        [
            (top.id.as_str(), 0, 0),
            ("ses_kid", 1, 1),
            ("ses_grand", 2, 1),
            ("ses_kid2", 1, 0)
        ]
    );
    assert_eq!(
        (tree.waiting_count, tree.tokens, tree.active_ms),
        (2, used, 1_500)
    );
    let (status, _) = send(&d, Method::GET, "/api/sessions/ses_none/tree", Value::Null).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // NESTED-05B: "Needs you" names the path to each waiting session inside, the top first.
    let (status, attention) = send(&d, Method::GET, "/api/attention", Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{attention}");
    let attention: flow_contracts::AttentionSnapshot = serde_json::from_value(attention)?;
    let paths: Vec<_> = (attention.items.iter())
        .map(|i| {
            let titles = i.session_path_titles.clone().unwrap_or_default();
            (i.id.as_str(), i.top_session_id.clone(), titles)
        })
        .collect();
    let at_top = Some(top.id.clone());
    assert_eq!(
        paths,
        [
            (
                "att_gate_gat_ses_kid",
                at_top.clone(),
                vec!["Top".to_owned()]
            ),
            (
                "att_question_trn_x",
                at_top,
                vec!["Top".to_owned(), "ses_kid".to_owned()]
            ),
        ],
        "{attention:?}"
    );

    for (query, want) in [
        ("?top=true", vec![top.id.as_str()]),
        (
            "",
            vec![top.id.as_str(), "ses_kid", "ses_grand", "ses_kid2"],
        ),
    ] {
        let (status, list) = send(
            &d,
            Method::GET,
            &format!("/api/sessions{query}"),
            Value::Null,
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{list}");
        let mut ids: Vec<_> = (list.as_array().ok_or("not a list")?.iter())
            .filter_map(|s| s["id"].as_str())
            .collect();
        ids.sort_unstable();
        let mut want = want;
        want.sort_unstable();
        assert_eq!(ids, want, "GET /api/sessions{query}");
    }
    d.shutdown().await;
    Ok(())
}

/// A step that runs once per card starts one session inside per card; each row of the tree says
/// the round and the card its session ran for, a retry of a card's work too.
#[tokio::test]
async fn each_session_inside_says_its_round_and_card_a_retry_too() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let (d, project) = start(&root, &ws).await?;
    let turn = json!({"title": "x", "round": 1, "requires": "", "human_gate": false, "loop_label": null,
        "agent_names": [], "output_spec": {"requirement": "None", "expected_kind": null, "description": ""}});
    let req = json!({"project_id": project["id"], "title": "Top", "brief": "B", "yolo_enabled": false, "turns": [turn]});
    let (status, top) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    let top: Session = serde_json::from_value(top)?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    // Round 2 of the step `trn_cards`: cards C-1 and C-2, and C-1 started again after it failed.
    let key = |card: &str| {
        let scope = RunKeyScope {
            session_id: top.id.clone(),
            round: 2,
            turn_id: TurnId::new("trn_cards"),
            card_id: Some(CardId::new(format!("crd_{card}"))),
            revision: NonZeroU32::MIN,
        };
        scope.node_key(&NodeId::new("sub"), 1).to_string()
    };
    for (id, card, attempt, status) in [
        ("ses_c1", "C-1", 1, SessionStatus::Failed),
        ("ses_c2", "C-2", 1, SessionStatus::Completed),
        ("ses_c1_again", "C-1", 2, SessionStatus::Completed),
    ] {
        let mut kid = inside(&top, &top.id, id, status)?;
        let link = kid.child_of.as_mut().ok_or("no link")?;
        link.parent_run_key = key(card);
        link.card_code = Some(card.to_owned());
        link.attempt = NonZeroU32::new(attempt).ok_or("attempt 0")?;
        store.db().create_session(&kid).await?;
    }
    let uri = format!("/api/sessions/{}/tree", top.id);
    let (status, tree) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{tree}");
    let tree: SessionTreeResponse = serde_json::from_value(tree)?;
    let mut rows: Vec<_> = (tree.rows.iter())
        .map(|r| {
            let attempt = r.attempt.map(NonZeroU32::get);
            (
                r.session_id.to_string(),
                r.round,
                r.card_code.clone(),
                attempt,
            )
        })
        .collect();
    rows.sort();
    let card = |c: &str| Some(c.to_owned());
    assert_eq!(
        rows,
        [
            (top.id.to_string(), None, None, None),
            ("ses_c1".to_owned(), Some(2), card("C-1"), Some(1)),
            ("ses_c1_again".to_owned(), Some(2), card("C-1"), Some(2)),
            ("ses_c2".to_owned(), Some(2), card("C-2"), Some(1)),
        ]
    );
    d.shutdown().await;
    Ok(())
}

/// A global agent on the fake Hermes whose prompt is `prompt`; its id.
async fn agent(d: &RunningDaemon, prompt: &str) -> TestResult<Value> {
    let agent = flow_contracts::CreateAgentProfileRequest {
        project_id: None,
        name: "kid".to_owned(),
        role: "Writer".to_owned(),
        avatar_cas_hash: None,
        runtime: flow_contracts::AgentRuntimeConfig::CliHarness {
            provider: flow_contracts::HarnessId::from("Hermes"),
            model: "hermes-default".to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: prompt.to_owned(),
            tools: flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: flow_contracts::OutputContract::Any,
        budgets: flow_contracts::InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(89),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (status, agent) =
        send(d, Method::POST, "/api/agents", serde_json::to_value(agent)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    Ok(agent["id"].clone())
}

/// Saves the flow `id` of one step and one node of the same id, `node` (one of `agents` or
/// `subflows`), fed from start.
async fn save_flow(
    d: &RunningDaemon,
    id: &str,
    node: &str,
    agents: Value,
    subflows: Value,
) -> TestResult {
    let steps = json!([{"id": node, "order_index": 1, "title": node, "description": "", "output_kind": "Any"}]);
    let link = json!([{"id": "c0", "from_node": "start", "from_port": "out", "to_node": node,
        "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}]);
    let config = json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": steps, "inputs": [], "loops": [], "agents": agents, "subflow_nodes": subflows,
        "connections": link,
    });
    let config: flow_contracts::FlowConfigFile = serde_json::from_value(config)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let (status, body) = send(d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(())
}

async fn live_runs(d: &RunningDaemon, sid: &SessionId) -> usize {
    d.state().run_manager.session_runs(sid).await.len()
}

#[tokio::test]
async fn a_top_session_deletes_its_tree_after_cutting_its_runs_and_a_session_inside_refuses()
-> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-m", "init"])?;
    // The child's agent (its prompt says CHILD) counts its call, then waits while `hold` is there.
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *CHILD*)\n  echo x >> '{0}/calls'\n  i=0\n  while [ -f '{0}/hold' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done\n  echo done;;\n*) echo top;;\nesac\n",
        root.display()
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    std::fs::write(root.join("hold"), "")?;
    let (d, project) = start(&root, &ws).await?;
    let kid_agent = agent(&d, "CHILD work.").await?;
    let kid_node = json!([{"node_id": "kid", "label": "kid", "agent_id": kid_agent, "turn_id": "kid", "position": {"x": 1, "y": 0}}]);
    save_flow(&d, "flw_child", "kid", kid_node, json!([])).await?;
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_child", "output_kind": "Any", "turn_id": "sub", "position": {"x": 1, "y": 0}}]);
    save_flow(&d, "flw_top", "sub", json!([]), sub).await?;
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_top", "title": "Top work", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, top) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    let (top_id, title) = (
        SessionId::new(top["id"].as_str().ok_or("no id")?),
        top["title"].clone(),
    );
    let calls = || std::fs::read_to_string(root.join("calls")).map_or(0, |c| c.lines().count());
    for _ in 0..600 {
        if calls() >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, list) = send(&d, Method::GET, "/api/sessions", Value::Null).await?;
    let kid = (list.as_array().ok_or("not a list")?.iter()).find(|s| !s["child_of"].is_null());
    let kid = SessionId::new(
        kid.and_then(|k| k["id"].as_str())
            .ok_or("no session inside")?,
    );
    assert!(live_runs(&d, &kid).await > 0, "the child's agent works");

    let (status, body) = send(
        &d,
        Method::DELETE,
        &format!("/api/sessions/{kid}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let title = title.as_str().ok_or("no title")?;
    let why = format!("A session inside is deleted with its top session '{title}', not alone.");
    assert!(body.to_string().contains(&why), "{body}");

    // A card checkout of the child, clean, on its card branch.
    let card_branch = format!("{APP_BRANCH_PREFIX}card-{}-x", session_short_hash(&kid));
    let checkout = WorkspacePaths::of(&ws).card_worktree(&kid, folder, &CardId::new("crd_x"));
    let checkout = checkout.ok_or("no checkout path")?;
    std::fs::create_dir_all(checkout.parent().ok_or("no parent")?)?;
    git(
        &ws,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &card_branch,
            &checkout.to_string_lossy(),
            "main",
        ],
    )?;

    let (status, body) = send(
        &d,
        Method::DELETE,
        &format!("/api/sessions/{top_id}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        (live_runs(&d, &top_id).await, live_runs(&d, &kid).await),
        (0, 0),
        "runs cut first"
    );
    for sid in [&top_id, &kid] {
        let (status, _) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "{sid}");
    }
    assert!(!checkout.exists(), "the child's card checkout is removed");
    let branches = git(
        &ws,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
    )?;
    for kept in [card_branch, session_branch_name(&kid), "main".to_owned()] {
        assert!(
            branches.lines().any(|b| b == kept),
            "{kept} kept: {branches}"
        );
    }
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}
