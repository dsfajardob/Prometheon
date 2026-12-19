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

/// A daemon over the Git repository `<root>/ws` and a session of a Cards step (card K-1) and
/// a per-card code step: router `rt` sends cards of the workspace folder to `web_dev` (no
/// shell), which hands its worktree to `qa`, and cards of other folders to `docs`. Returns
/// once K-1's run ended, with the session then and the workspace folder's id.
async fn ran(root: &Path) -> TestResult<(RunningDaemon, Session, String)> {
    let (ws, cli, log) = (root.join("ws"), root.join("hermes"), root.display());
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
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*MAKE_CARDS*) printf '%s\\n' '[{{\"code\":\"K-1\",\"title\":\"One\",\"brief\":\"x\"}}]' ;;\n\
         *WEB*) echo web > web.txt; echo built ;;\n*QA*) [ -f web.txt ] && echo seen >> '{log}/qa.log'; echo ok ;;\n\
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
    let (_, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    let mut agents = Vec::new();
    for (node, step, prompt, kind) in [
        ("n_plan", "plan", "MAKE_CARDS", "any"),
        ("web_dev", "build", "WEB", "code"),
        ("qa", "build", "QA", "any"),
        ("docs", "build", "DOCS", "any"),
    ] {
        let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": format!("Owner test {node}"), "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
            "output_contract": {"kind": kind}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let (status, body) = send(&d, Method::POST, "/api/agents", profile).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "position": {"x": 1, "y": 0}}));
    }
    let link = |from: &str, port: &str, to: &str, to_port: &str| json!({"id": format!("{from}-{to}"), "from_node": from, "from_port": port, "to_node": to, "to_port": to_port, "kind": "Forward", "interaction": "OutputHandoff"});
    let rule = |id: &str, when: String| json!({"id": id, "when": when, "is_default": false});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_owner", "name": "owner", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Code", "step_mode": "per_card_loop"}],
        "routers": [{"node_id": "rt", "label": "rt", "turn_id": "build", "position": {"x": 2, "y": 0},
            "routes": [rule("r_web", "card.folder_id != 'nowhere'".into()), rule("r_docs", format!("card.folder_id != '{folder}'")), json!({"id": "rest", "is_default": true})]}],
        "agents": agents, "inputs": [], "loops": [],
        "connections": [link("start", "out", "n_plan", "prompt"), link("n_plan", "text", "rt", "in"), link("rt", "r_web", "web_dev", "feedback"),
            link("rt", "r_docs", "docs", "feedback"), link("web_dev", "workspace", "qa", "workspace")],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let req = json!({"project_id": project["id"], "flow_id": "flw_owner", "title": "o", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no id")?.to_owned();
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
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
            return Ok((d, serde_json::from_value(body)?, folder));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("K-1 never ended".into())
}

#[tokio::test]
async fn routes_are_read_per_folder_and_unroutable_cards_are_refused() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let (d, s, folder) = ran(&std::fs::canonicalize(tmp.path())?).await?;
    let names = |v: &Value| {
        (v["routes"].as_array().into_iter().flatten())
            .map(|r| r["agent_name"].clone())
            .collect::<Vec<_>>()
    };
    // (folder query, the owners its cards may get)
    for (query, owners) in [
        (format!("?folder={folder}"), json!(["web_dev"])),
        (String::new(), json!(["docs", "web_dev"])),
    ] {
        let (status, body) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{}/routes{query}", s.id),
            Value::Null,
        )
        .await?;
        assert_eq!(
            (status, json!(names(&body))),
            (StatusCode::OK, owners),
            "{body}"
        );
    }
    let (turn, card) = (
        &s.turns.first().ok_or("no turn")?.id,
        &s.cards.first().ok_or("no card")?.id,
    );
    let to_docs = json!({"title": "T", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [], "assigned_agent_name": "docs"});
    // (method, uri, body): each names an owner the card's folder has no route to.
    for (method, uri, body) in [
        (
            Method::POST,
            format!("/api/sessions/{}/cards", s.id),
            to_docs.clone(),
        ),
        (
            Method::PATCH,
            format!("/api/sessions/{}/cards/{card}", s.id),
            json!({"assigned_agent_name": "docs"}),
        ),
        (
            Method::POST,
            format!("/api/sessions/{}/turns/{turn}/sync-cards", s.id),
            json!({"author_name": "PM", "cards": [{"code": "K-9", "title": "T", "brief": "", "tags": [], "depends_on_codes": [], "size": "M", "assigned_agent_name": "docs"}]}),
        ),
    ] {
        let (status, err) = send(&d, method, &uri, body).await?;
        assert_eq!(
            (status, err["fields"][0]["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("no_owner_route")),
            "{uri}: {err}"
        );
        assert!(
            err["fields"][0]["message"]
                .as_str()
                .is_some_and(|m| m.contains("any tag → web_dev")),
            "{err}"
        );
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn off_round_nodes_never_start_and_shell_less_code_work_is_committed_on_submit() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, s, _) = ran(&root).await?;
    let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap_or_default();
    // The off-round agent never ran; the verifier after the owner saw the owner's checkpoint.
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
    // The shell-less code agent's change is a commit of its own, as the sandboxed identity,
    // and the card passed the code step's check (commits, clean tree) and its merge checks.
    let card = s.cards.first().ok_or("no card")?;
    assert_eq!(card.column, flow_contracts::BoardColumn::Done, "{s:?}");
    let branch = card_branch_name(&s.id, "K-1").ok_or("no branch")?;
    let ws = root.join("ws");
    assert_eq!(git(&ws, &["show", &format!("{branch}:web.txt")])?, "web");
    let log = git(&ws, &["log", "--format=%an|%s", &branch])?;
    assert!(
        log.contains("Prometheon Test|Work of web_dev, committed on submit"),
        "{log}"
    );
    d.shutdown().await;
    Ok(())
}
