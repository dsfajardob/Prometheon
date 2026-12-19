#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Owner routes over fake CLIs in a real temp Git repository: a card step's router sends the
//! workspace folder's cards to a shell-less code agent, which hands its worktree on to a
//! verifier, and other folders' cards to an off-round agent that never starts. The code
//! agent's work is committed on submit as the sandboxed identity; unroutable cards are 422.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CardExecutionState, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, RoundTeamRole, Session, SessionId, card_branch_name,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let (installed, login) = (true, LoginState::SignedIn);
        let resolved_path = Some(self.0.clone());
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            version: Some("1.0.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed,
            login,
            resolved_path,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    out.status
        .success()
        .then_some(text)
        .ok_or_else(|| format!("git {args:?} failed").into())
}

/// A daemon whose fake Hermes CLI acts on its prompt, over the folder `<root>/ws`, with a
/// project on it; returns it, the project and its folder's id.
async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value, String)> {
    boot_with(root, r#"[{"code":"K-1","title":"One","brief":"x"}]"#).await
}

/// [`boot`] with the cards the Cards agent makes (`MAKE_CARDS`) given as JSON.
async fn boot_with(root: &Path, cards: &str) -> TestResult<(RunningDaemon, Value, String)> {
    let (ws, cli, log) = (root.join("ws"), root.join("hermes"), root.display());
    // Each agent also logs one line `<agent> <card>` in runs.log, the card read from the
    // `card=<code>` its prompt carries.
    let script = format!(
        "#!/bin/sh\nc=$(printf '%s\\n' \"$*\" | sed -n 's/.*card=\\(K-[0-9]*\\).*/\\1/p' | head -n 1)\n\
         case \"$*\" in\n*MAKE_CARDS*) printf '%s\\n' '{cards}' ;;\n\
         *WEB*) echo \"web_dev $c\" >> '{log}/runs.log'; echo web > web.txt; echo built ;;\n\
         *QA*) echo \"qa $c\" >> '{log}/runs.log'; [ -f web.txt ] && echo seen >> '{log}/qa.log'; echo ok ;;\n\
         *DOCS*) echo \"docs $c\" >> '{log}/runs.log'; echo docs > docs.txt; echo ran >> '{log}/docs.log'; echo docs ;;\n\
         *) echo ran >> '{log}/docs.log'; echo docs ;;\nesac\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    Ok((d, project, folder))
}

/// Creates the shell-less agent `node` of step `step` (its prompt `prompt`, its output `kind`)
/// and returns its binding in a flow.
async fn agent(
    d: &RunningDaemon,
    node: &str,
    step: &str,
    prompt: &str,
    kind: &str,
) -> TestResult<Value> {
    let tools =
        json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
    let profile = json!({"project_id": null, "name": format!("Owner test {node}"), "role": "Worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
        "output_contract": {"kind": kind}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
    let (status, body) = send(d, Method::POST, "/api/agents", profile).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(
        json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "position": {"x": 1, "y": 0}}),
    )
}

fn link(from: &str, port: &str, to: &str, to_port: &str) -> Value {
    json!({"id": format!("{from}-{to}"), "from_node": from, "from_port": port, "to_node": to, "to_port": to_port, "kind": "Forward", "interaction": "OutputHandoff"})
}

/// Saves the flow `id` of `turns`, `agents`, `routers`, `connections` and the `code_nodes`.
async fn save_flow(
    d: &RunningDaemon,
    id: &str,
    turns: Value,
    agents: Vec<Value>,
    routers: Value,
    connections: Value,
    code_nodes: Value,
) -> TestResult {
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "routers": routers, "agents": agents, "inputs": [], "loops": [], "connections": connections,
        "code_nodes": code_nodes,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(())
}

/// A daemon over the Git repository `<root>/ws` and a session of a Cards step (card K-1, then
/// a select-cards gate where K-1 is chosen) and a per-card code step: router `rt` sends cards
/// of the workspace folder to `web_dev` (no shell), which hands its worktree to `qa`, and
/// cards of other folders to `docs`. Returns once K-1's run ended, with the session then, the
/// workspace folder's id and the session as it was while the gate was open.
async fn ran(root: &Path) -> TestResult<(RunningDaemon, Session, String, Session)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        git(
            &ws,
            &[
                &["-c", "user.name=T", "-c", "user.email=t@x.invalid"][..],
                args,
            ]
            .concat(),
        )?;
    }
    let (d, project, folder) = boot(root).await?;
    let mut agents = Vec::new();
    for (node, step, prompt, kind) in [
        ("n_plan", "plan", "MAKE_CARDS", "any"),
        ("web_dev", "build", "WEB", "code"),
        ("qa", "build", "QA", "any"),
        ("docs", "build", "DOCS", "any"),
    ] {
        agents.push(agent(&d, node, step, prompt, kind).await?);
    }
    let rule = |id: &str, when: String| json!({"id": id, "when": when, "is_default": false});
    let turns = json!([{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards", "gate": {"kind": "select_items"}},
        {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Code", "step_mode": "per_card_loop"}]);
    let routers = json!([{"node_id": "rt", "label": "rt", "turn_id": "build", "position": {"x": 2, "y": 0},
        "routes": [rule("r_web", "card.folder_id != 'nowhere'".into()), rule("r_docs", format!("card.folder_id != '{folder}'")), json!({"id": "rest", "is_default": true})]}]);
    let connections = json!([
        link("start", "out", "n_plan", "prompt"),
        link("n_plan", "text", "rt", "in"),
        link("rt", "r_web", "web_dev", "feedback"),
        link("rt", "r_docs", "docs", "feedback"),
        link("web_dev", "workspace", "qa", "workspace")
    ]);
    save_flow(
        &d,
        "flw_owner",
        turns,
        agents,
        routers,
        connections,
        json!([]),
    )
    .await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_owner", "title": "o", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no id")?.to_owned();
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let gate = wait_select_gate(&d, &sid).await?;
    let uri = format!("/api/sessions/{sid}");
    let choosing: Session =
        serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?.1)?;
    let k1 = &choosing.cards.first().ok_or("no card")?.id;
    let pick = json!({"expected_version": gate["version"], "card_ids": [k1]});
    let gate_id = gate["gate_id"].as_str().ok_or("no gate id")?;
    let uri = format!("/api/sessions/{sid}/gates/{gate_id}/select-cards");
    let (status, body) = send(&d, Method::POST, &uri, pick).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    // Until K-1 is Done, or its run failed (the checkpoints then say why).
    for _ in 0..300 {
        let cps = store
            .db()
            .list_checkpoints(&SessionId::new(sid.clone()))
            .await?;
        let (_, body) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?;
        let failed = cps
            .iter()
            .any(|c| c.card_id.is_some() && c.state == CardExecutionState::Failed);
        if failed || body["cards"][0]["column"] == "Done" {
            assert!(!failed, "{cps:?}");
            return Ok((d, serde_json::from_value(body)?, folder, choosing));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("K-1 never ended".into())
}

/// The select-cards gate of session `sid`, once it is open.
async fn wait_select_gate(d: &RunningDaemon, sid: &str) -> TestResult<Value> {
    for _ in 0..300 {
        let (_, items) = send(d, Method::GET, "/api/attention", Value::Null).await?;
        let gate = (items.as_array().into_iter().flatten())
            .find(|i| i["session_id"] == json!(sid) && i["gate"]["kind"] == "select_items");
        if let Some(item) = gate {
            return Ok(item["gate"].clone());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("no select-cards gate opened".into())
}

#[tokio::test]
async fn routes_are_read_per_folder_and_unroutable_cards_are_refused() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, s, folder, _) = ran(&root).await?;
    let names = |v: &Value| {
        (v["routes"].as_array().into_iter().flatten())
            .map(|r| r["agent_name"].clone())
            .collect::<Vec<_>>()
    };
    // No folder reads as a card with no folder is put: in the session's one writable folder.
    for query in [format!("?folder={folder}"), String::new()] {
        let uri = format!("/api/sessions/{}/routes{query}", s.id);
        let (status, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(
            (status, json!(names(&body)), &body["owners_checked"]),
            (StatusCode::OK, json!(["web_dev"]), &json!(true)),
            "{body}"
        );
    }
    let (turn, card) = (
        &s.turns.first().ok_or("no turn")?.id,
        &s.cards.first().ok_or("no card")?.id,
    );
    // K-1 says `docs` from before; closing it again routes nothing, so it is no 422.
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&root.join("ws")).await? else {
        return Err("workspace not open".into());
    };
    let mut stale = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    for c in &mut stale.cards {
        c.assigned_agent_name = Some("docs".to_owned());
    }
    store
        .db()
        .update_session(&stale, stale.updated_at_utc_ms)
        .await?;
    let new_card = |owner: &str| json!({"title": "T", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [], "assigned_agent_name": owner});
    // (method, uri, body, answer): the routes above take a card to web_dev only.
    for (method, uri, body, want) in [
        (
            Method::POST,
            format!("/api/sessions/{}/cards", s.id),
            new_card("web_dev"),
            StatusCode::CREATED,
        ),
        (
            Method::PATCH,
            format!("/api/sessions/{}/cards/{card}", s.id),
            json!({"column": "Done"}),
            StatusCode::OK,
        ),
        (
            Method::POST,
            format!("/api/sessions/{}/cards", s.id),
            new_card("docs"),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            Method::PATCH,
            format!("/api/sessions/{}/cards/{card}", s.id),
            json!({"assigned_agent_name": "docs", "tags": ["x"]}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            Method::POST,
            format!("/api/sessions/{}/turns/{turn}/sync-cards", s.id),
            json!({"author_name": "PM", "cards": [{"code": "K-9", "title": "T", "brief": "", "tags": [], "depends_on_codes": [], "size": "M", "assigned_agent_name": "docs"}]}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let (status, err) = send(&d, method, &uri, body).await?;
        assert_eq!(status, want, "{uri}: {err}");
        if want == StatusCode::UNPROCESSABLE_ENTITY {
            let field = &err["fields"][0];
            assert_eq!(field["code"], "no_owner_route", "{err}");
            let message = field["message"].as_str().unwrap_or_default();
            assert!(message.starts_with("No agent takes card "), "{err}");
            assert!(
                message.ends_with(" in this folder. Tag it with one of: any tag → web_dev."),
                "{err}"
            );
        }
    }
    d.shutdown().await;
    Ok(())
}

/// Runs a session over the Git repository `<root>/ws`: a Cards step makes `cards` (no gate)
/// and a per-card step `build` where router `rt` takes `routes` (`r_web` to `web_dev`, which
/// hands its worktree to `qa`, and `r_docs` to `docs`; with `lint`, `r_lint` to the code node
/// `lint`, which logs `lint`). Returns once every card is Done, with the session then and the
/// sorted `<agent> <card>` lines of the agents that ran.
async fn run_cards(
    root: &Path,
    cards: &str,
    routes: Value,
    lint: bool,
) -> TestResult<(Session, Vec<String>)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        let id = ["-c", "user.name=T", "-c", "user.email=t@x.invalid"];
        git(&ws, &[&id[..], args].concat())?;
    }
    let (d, project, _) = boot_with(root, cards).await?;
    let mut agents = Vec::new();
    for (node, step, prompt) in [
        ("n_plan", "plan", "MAKE_CARDS"),
        ("web_dev", "build", "WEB card={{card.code}}"),
        ("qa", "build", "QA card={{card.code}}"),
        ("docs", "build", "DOCS card={{card.code}}"),
    ] {
        agents.push(agent(&d, node, step, prompt, "any").await?);
    }
    let turns = json!([{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
        {"id": "build", "order_index": 2, "title": "build", "description": "", "step_mode": "per_card_loop"}]);
    let routers = json!([{"node_id": "rt", "label": "rt", "turn_id": "build", "position": {"x": 2, "y": 0}, "routes": routes}]);
    let mut connections = vec![
        link("start", "out", "n_plan", "prompt"),
        link("n_plan", "text", "rt", "in"),
        link("rt", "r_web", "web_dev", "feedback"),
        link("rt", "r_docs", "docs", "feedback"),
        link("web_dev", "workspace", "qa", "workspace"),
    ];
    let mut code_nodes = Vec::new();
    if lint {
        let script = format!(
            "echo lint >> '{}/runs.log'; echo '{{\"ok\":true}}'",
            root.display()
        );
        code_nodes.push(json!({"node_id": "lint", "label": "lint", "language": "Shell", "script": script, "output_kind": "Any", "turn_id": "build", "position": {"x": 3, "y": 0}}));
        connections.push(link("rt", "r_lint", "lint", "feedback"));
    }
    let (connections, code_nodes) = (json!(connections), json!(code_nodes));
    save_flow(
        &d,
        "flw_waves",
        turns,
        agents,
        routers,
        connections,
        code_nodes,
    )
    .await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_waves", "title": "w", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no id")?.to_owned();
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let mut done = None;
    for _ in 0..300 {
        let cps = store
            .db()
            .list_checkpoints(&SessionId::new(sid.clone()))
            .await?;
        let failed =
            (cps.iter()).any(|c| c.card_id.is_some() && c.state == CardExecutionState::Failed);
        if failed {
            d.shutdown().await;
            return Err(format!("a card failed: {cps:?}").into());
        }
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?.1)?;
        let all_done = s.cards.len() == 2
            && (s.cards.iter()).all(|c| c.column == flow_contracts::BoardColumn::Done);
        if all_done {
            done = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let runs = std::fs::read_to_string(root.join("runs.log")).unwrap_or_default();
    let mut runs: Vec<String> = runs.lines().map(str::to_owned).collect();
    runs.sort();
    Ok((done.ok_or("the cards never ended")?, runs))
}

/// A round of two waves: K-2 (`web`, to `web_dev`, checked by `qa`) waits for K-1 (`docs`, to
/// `docs`). Each card runs only its own owner and that owner's checkers, chosen by the card's
/// own tag. When K-2 starts K-1 is Done, yet the round's team keeps K-1 and its owner.
#[tokio::test]
async fn each_card_runs_only_its_own_owners_and_a_finished_card_stays_on_the_team() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","tags":["docs"]},{"code":"K-2","title":"Two","brief":"y","tags":["web"],"depends_on_codes":["K-1"]}]"#;
    let rule = |id: &str, when: &str| json!({"id": id, "when": when, "is_default": false});
    let routes = json!([rule("r_web", "tag == 'web'"), rule("r_docs", "tag == 'docs'"), {"id": "rest", "is_default": true}]);
    let (s, runs) = run_cards(&root, cards, routes, false).await?;
    assert_eq!(runs, ["docs K-1", "qa K-2", "web_dev K-2"]);
    let id = |code: &str| {
        (s.cards.iter())
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
    };
    let (k1, k2) = (id("K-1").ok_or("no K-1")?, id("K-2").ok_or("no K-2")?);
    let team = s.round_team.as_ref().ok_or("no round team")?;
    let work: Vec<_> = (team.members.iter())
        .map(|m| (m.node_id.as_str(), m.role, m.card_ids.clone()))
        .collect();
    let (owner, verifier) = (RoundTeamRole::Owner, RoundTeamRole::Verifier);
    assert_eq!(
        work,
        [
            ("docs", owner, vec![k1]),
            ("qa", verifier, vec![k2.clone()]),
            ("web_dev", owner, vec![k2])
        ],
        "{team:?}"
    );
    assert!(team.off_round_node_ids.is_empty(), "{team:?}");
    Ok(())
}

/// Two cards in the same wave: the untagged K-1 goes to the any-tag owner (`docs`, the
/// default route) and K-2 (`web`) to `web_dev`, checked by `qa`; neither card's run starts the
/// other card's owner, and the code node `lint`, on a route no card takes, never runs.
#[tokio::test]
async fn cards_of_one_wave_run_apart_and_an_untagged_card_goes_to_the_any_tag_owner() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let cards = r#"[{"code":"K-1","title":"One","brief":"x"},{"code":"K-2","title":"Two","brief":"y","tags":["web"]}]"#;
    let routes = json!([{"id": "r_lint", "when": "tag == 'lint'", "is_default": false}, {"id": "r_web", "when": "tag == 'web'", "is_default": false}, {"id": "r_docs", "is_default": true}]);
    let (s, runs) = run_cards(&root, cards, routes, true).await?;
    assert_eq!(runs, ["docs K-1", "qa K-2", "web_dev K-2"]);
    let tags: Vec<_> = (s.cards.iter())
        .map(|c| (c.code.as_str(), c.owner_tag.as_deref()))
        .collect();
    assert_eq!(tags, [("K-1", None), ("K-2", Some("web"))]);
    Ok(())
}

/// A session with no per-card step checks no owners: its routes say so by leaving
/// `owners_checked` out, so a card may still go to any agent of the session.
#[tokio::test]
async fn a_session_without_owner_checks_says_so_in_its_routes() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    std::fs::create_dir_all(root.join("ws"))?;
    let (d, project, _) = boot(&root).await?;
    let turns = json!([{"id": "solo", "order_index": 1, "title": "solo", "description": ""}]);
    let agents = vec![agent(&d, "n_solo", "solo", "SOLO", "any").await?];
    let connections = json!([link("start", "out", "n_solo", "prompt")]);
    save_flow(
        &d,
        "flw_solo",
        turns,
        agents,
        json!([]),
        connections,
        json!([]),
    )
    .await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_solo", "title": "s", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let uri = format!(
        "/api/sessions/{}/routes",
        body["id"].as_str().ok_or("no id")?
    );
    let (status, routes) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{routes}");
    assert_eq!(
        (routes.get("owners_checked"), &routes["routes"]),
        (None, &json!([])),
        "{routes}"
    );
    d.shutdown().await;
    Ok(())
}

/// In a repository with no commit yet the run works in the user's folder, so a shell-less code
/// agent's work is not committed on submit: the user's index and HEAD are left as they were.
#[tokio::test]
async fn shell_less_code_work_in_an_unborn_repository_leaves_the_users_index_alone() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("keep.txt"), "staged")?;
    std::fs::write(ws.join("loose.txt"), "untracked")?;
    git(&ws, &["add", "keep.txt"])?;
    let (d, project, _) = boot(&root).await?;
    let turns = json!([{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Code"}]);
    let agents = vec![agent(&d, "web_dev", "build", "WEB", "code").await?];
    save_flow(
        &d,
        "flw_unborn",
        turns,
        agents,
        json!([]),
        json!([link("start", "out", "web_dev", "prompt")]),
        json!([]),
    )
    .await?;
    let req = json!({"project_id": project["id"]});
    let (status, run) = send(&d, Method::POST, "/api/flows/flw_unborn/runs", req).await?;
    assert!(status.is_success(), "{run}");
    let uri = format!("/api/runs/{}", run["run_id"].as_str().ok_or("no run id")?);
    let mut ended = Value::Null;
    for _ in 0..300 {
        ended = send(&d, Method::GET, &uri, Value::Null).await?.1["summary"]["status"].clone();
        if !matches!(ended.as_str(), Some("Queued" | "Running")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(ended, "Succeeded");
    assert_eq!(std::fs::read_to_string(ws.join("web.txt"))?, "web\n");
    assert_eq!(git(&ws, &["diff", "--cached", "--name-only"])?, "keep.txt");
    assert!(
        git(&ws, &["rev-parse", "--verify", "-q", "HEAD"]).is_err(),
        "no commit was made"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn off_round_nodes_never_start_and_shell_less_code_work_is_committed_on_submit() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, s, _, choosing) = ran(&root).await?;
    // While the cards were being chosen the round had only its roster: no member yet and no
    // node off the round. `qa` checks `web_dev`'s work, the one agent that hands work to it.
    let team = choosing
        .round_team
        .as_ref()
        .ok_or("no round team while choosing")?;
    assert_eq!(
        (team.members.len(), team.off_round_node_ids.len()),
        (0, 0),
        "{team:?}"
    );
    let roster: Vec<_> = (team.roster.iter())
        .map(|n| (n.node_id.as_str(), n.checks.clone()))
        .collect();
    assert_eq!(
        roster,
        [
            ("docs", Vec::new()),
            ("qa", vec!["web_dev".into()]),
            ("web_dev", Vec::new())
        ]
    );
    let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap_or_default();
    // The off-round agent never ran; the verifier after the owner saw the owner's work in the
    // worktree the owner handed on.
    assert_eq!(
        (read("docs.log"), read("qa.log")),
        (String::new(), "seen\n".to_owned())
    );
    let team = s.round_team.as_ref().ok_or("no round team")?;
    let roles: Vec<_> = team
        .members
        .iter()
        .map(|m| (m.node_id.as_str(), m.role))
        .collect();
    assert_eq!(
        roles,
        [
            ("qa", RoundTeamRole::Verifier),
            ("web_dev", RoundTeamRole::Owner)
        ]
    );
    assert_eq!(team.off_round_node_ids, ["docs".into()]);
    // Each member lists the cards the daemon gave it: K-1, owned by web_dev and checked by qa.
    let k1 = &s.cards.first().ok_or("no card")?.id;
    assert!(
        team.members.iter().all(|m| m.card_ids == [k1.clone()]),
        "{team:?}"
    );
    // The shell-less code agent's change is a commit of its own, as the sandboxed identity,
    // and the card passed the code step's check (commits, clean tree) and its merge checks.
    let card = s.cards.first().ok_or("no card")?;
    assert_eq!(card.column, flow_contracts::BoardColumn::Done, "{s:?}");
    let branch = card_branch_name(&s.id, "K-1").ok_or("no branch")?;
    let ws = root.join("ws");
    assert_eq!(git(&ws, &["show", &format!("{branch}:web.txt")])?, "web");
    // Committed on submit through the worktree's checkpoint, then the verifier's checkpoint
    // was taken in the same worktree on top of it (the step's checkpoint reused).
    let log = git(&ws, &["log", "--format=%an|%s", &branch])?;
    let steps: Vec<_> = (log.lines())
        .filter_map(|l| l.strip_prefix("Prometheon Test|flow checkpoint refs/flows/"))
        .filter_map(|r| r.split_once('/').map(|(_, rest)| rest))
        .collect();
    assert_eq!(
        steps,
        [
            "qa/iter_1",
            "web_dev/iter_1",
            "web_dev/submit_1",
            "n_plan/iter_1"
        ],
        "{log}"
    );
    d.shutdown().await;
    Ok(())
}
