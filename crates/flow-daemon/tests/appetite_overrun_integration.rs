#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The appetite at launch and while a session runs, over a fake CLI: a launch with none is
//! Auto, a chosen one is stored and resolved, a trigger made from a session keeps it, and when
//! the cards' active work passes it the session is told once and goes on.

mod support;

use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentProfile, AppetiteChoice, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, Session, SessionStatus, TriggerConfig,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Dirs = (TempDir, TempDir, TempDir);

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> TestResult<bool>) -> TestResult {
    for _ in 0..600 {
        if done().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("never: {what}").into())
}

/// The flow file `id`: spec → plan → build (one card at a time). The spec step is skipped when
/// `spec_skip` holds (else never), the plan step when the person writes the cards.
fn flow_file(id: &str, spec_skip: Option<&str>) -> Value {
    let link = |i: u32, from: (&str, &str), to: &str| json!({"id": format!("e{i}"), "from_node": from.0, "from_port": from.1, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [
            {"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text", "skippable_when": spec_skip},
            {"id": "plan", "order_index": 2, "title": "plan", "description": "", "output_kind": "Cards", "skippable_when": "user_authored_cards"},
            {"id": "build", "order_index": 3, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop", "max_parallel_cards": 1}],
        "agents": [
            {"node_id": "n_s", "label": "n_s", "agent_id": "agt_spec", "turn_id": "spec", "position": {"x": 1, "y": 1}},
            {"node_id": "n_0", "label": "n_0", "agent_id": "agt_cards", "turn_id": "plan", "position": {"x": 1, "y": 0}},
            {"node_id": "n_1", "label": "n_1", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 2, "y": 0}}],
        "connections": [link(0, ("start", "out"), "n_s"), link(2, ("n_s", "text"), "n_0"), link(1, ("n_0", "text"), "n_1")], "inputs": [], "loops": [],
    })
}

/// The daemon with a Hermes that prints three cards for the plan step and holds its n-th build
/// run until the file `go<n>` exists, a flow plan → build (one card at a time), and a project;
/// returns the daemon and the project's id.
async fn start(dirs: &Dirs) -> TestResult<(RunningDaemon, Value)> {
    let state = dirs.2.path();
    let cards = r#"[{"code":"K-1","title":"A","brief":"x","size":"S"},{"code":"K-2","title":"B","brief":"x","size":"S"},{"code":"K-3","title":"C","brief":"x","size":"S"}]"#;
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*MAKE_SPEC*) echo spec ;;\n*MAKE_CARDS*) printf '%s\\n' '{cards}' ;;\n\
         *) echo x >> \"$d/runs\"; n=$(wc -l < \"$d/runs\" | tr -d ' '); i=0\n\
         while [ ! -f \"$d/go$n\" ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; echo built ;;\nesac\n",
        state.display()
    );
    let cli = state.join("hermes");
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    for (id, prompt) in [
        ("agt_spec", "MAKE_SPEC"),
        ("agt_cards", "MAKE_CARDS"),
        ("agt_build", "BUILD"),
    ] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 120, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(
            &d.state().db,
            dirs.0.path(),
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    for (id, spec_skip) in [("flw_app", None), ("flw_skip", Some("input_is_spec"))] {
        let flow: FlowConfigFile = serde_json::from_value(flow_file(id, spec_skip))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        ok(&d, Method::POST, "/api/flows", graph).await?;
    }
    let body = json!({"name": "P", "description": "", "root_path": dirs.1.path()});
    let project = ok(&d, Method::POST, "/api/projects", body).await?;
    Ok((d, project["id"].clone()))
}

async fn launch(d: &RunningDaemon, project: &Value, extra: Value) -> TestResult<Session> {
    let mut req = json!({"project_id": project, "flow_id": "flw_app", "title": "a", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1, "delivery_policy": "Manual"});
    for (key, value) in extra.as_object().into_iter().flatten() {
        req[key] = value.clone();
    }
    Ok(serde_json::from_value(
        ok(d, Method::POST, "/api/sessions", req).await?,
    )?)
}

#[tokio::test]
async fn the_appetite_defaults_to_auto_and_a_trigger_keeps_the_sessions() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = start(&dirs).await?;
    use AppetiteChoice::{Auto, Large, Medium, Small};
    // A stored specification pinned with its step skipped: Auto takes its Size line.
    let spec = json!({"title": "Spec", "markdown_body": "Size: L\n# Spec", "author_label": null, "documents": null});
    let uri = format!("/api/projects/{}/specs", project.as_str().ok_or("no id")?);
    let spec_id = ok(&d, Method::POST, &uri, spec).await?["spec"]["id"].clone();
    // The brief decides only when the specification step was really skipped: not merely
    // because the brief is the specification, nor because another step was skipped.
    let (spec_brief, user, skip) = (json!("Size: S\nDo it"), json!("user"), json!("flw_skip"));
    let cases = [
        (json!({}), Some(Auto), None),
        (json!({"appetite": "large"}), Some(Large), Some(Large)),
        (
            json!({"input_is_spec": true, "brief": spec_brief}),
            Some(Auto),
            None,
        ),
        (
            json!({"input_is_spec": true, "brief": spec_brief, "cards_by": user}),
            Some(Auto),
            None,
        ),
        (
            json!({"input_is_spec": true, "brief": spec_brief, "flow_id": skip}),
            Some(Auto),
            Some(Small),
        ),
        (
            json!({"input_is_spec": true, "brief": "Do it", "flow_id": skip}),
            Some(Auto),
            Some(Medium),
        ),
        (json!({"spec_id": spec_id}), Some(Auto), Some(Large)),
    ];
    let mut large = None;
    for (extra, appetite, resolved) in cases {
        let s = launch(&d, &project, extra.clone()).await?;
        assert_eq!(
            (s.appetite, s.resolved_appetite),
            (appetite, resolved),
            "{extra}"
        );
        large = large.or((s.appetite == Some(Large)).then_some(s.id));
    }
    let uri = format!("/api/sessions/{}/to-trigger", large.ok_or("no session")?);
    let ask = json!({"kind": {"kind": "local_call"}, "daily_ceiling": 1});
    let made: TriggerConfig = serde_json::from_value(ok(&d, Method::POST, &uri, ask).await?)?;
    assert_eq!(made.launch.appetite, Some(Large));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn work_past_the_appetite_is_told_once_and_the_session_goes_on() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, project) = start(&dirs).await?;
    // Small: 15 minutes of the default policy (the flow names none).
    let sid = launch(&d, &project, json!({"appetite": "small"})).await?.id;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let pool = store.db().pool();
    let add = async |spans: &[(i64, i64)]| {
        for (start, end) in spans {
            sqlx::query(
                "INSERT INTO card_run_intervals (session_id, card_id, run_id, card_size, \
                 started_at_utc_ms, ended_at_utc_ms) VALUES (?1, 'crd_old', 'run_old', 'S', ?2, ?3)",
            )
            .bind(sid.as_str())
            .bind(start)
            .bind(end)
            .execute(pool)
            .await?;
        }
        TestResult::Ok(())
    };
    let runs =
        || std::fs::read_to_string(dirs.2.path().join("runs")).map_or(0, |r| r.lines().count());
    let go = |n: usize| std::fs::write(dirs.2.path().join(format!("go{n}")), "");
    let warned = async || -> TestResult<(i64, usize, usize)> {
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE session_id = ?1 AND kind = 'session.appetite_exceeded'",
        )
        .bind(sid.as_str())
        .fetch_one(pool)
        .await?;
        let s: Session = serde_json::from_value(
            ok(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
            )
            .await?,
        )?;
        let lines = (s.turns.iter().flat_map(|t| t.activity.iter()))
            .filter(|a| a.text.contains("Small appetite"))
            .count();
        let items = ok(&d, Method::GET, "/api/attention", Value::Null).await?;
        let items = (items["notices"].as_array().into_iter().flatten())
            .filter(|i| i["session_id"] == json!(sid) && i["kind"] == "AppetiteExceeded")
            .count();
        Ok((events, lines, items))
    };
    // 14 minutes of work side by side: counted once, it is below the appetite (summed, 19).
    add(&[(0, 600_000), (300_000, 840_000)]).await?;
    go(1)?;
    until("the second card runs", async || Ok(runs() == 2)).await?;
    assert_eq!(warned().await?, (0, 0, 0));
    // Two more minutes: the next finished run passes 15 minutes.
    add(&[(1_000_000, 1_120_000)]).await?;
    go(2)?;
    until("the third card runs", async || Ok(runs() == 3)).await?;
    assert_eq!(warned().await?, (1, 1, 1));
    let running: Session = serde_json::from_value(
        ok(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?,
    )?;
    assert_eq!(running.status, SessionStatus::Running);
    assert!(running.appetite_warned_at_utc_ms.is_some());
    // 14 + 2 minutes and the fake's own runs (seconds): summed, it would be 21 minutes.
    let line = (running.turns.iter().flat_map(|t| t.activity.iter()))
        .find(|a| a.text.contains("Small appetite"))
        .map(|a| a.text.clone())
        .unwrap_or_default();
    let minutes = line
        .split("taken ")
        .nth(1)
        .and_then(|r| r.split(' ').next());
    assert!(matches!(minutes, Some("16" | "17")), "{line}");
    go(3)?;
    until("the session completes", async || {
        let s = ok(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?;
        Ok(s["status"] == "Completed")
    })
    .await?;
    // Still one warning; the item went with the session's end.
    assert_eq!(warned().await?, (1, 1, 0));
    d.shutdown().await;
    Ok(())
}

/// A flow FILE's own appetite (Small is 1 minute): a graph saved through the API keeps it, it
/// reaches the session's snapshot, and the warning line names it.
#[tokio::test]
async fn a_flow_files_own_appetite_survives_a_graph_save_and_reaches_the_warning() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let mut file = flow_file("flw_one", None);
    file["appetite"] = json!({"small_minutes": 1});
    let path = dirs.0.path().join("flows/flw_one.json");
    std::fs::create_dir_all(dirs.0.path().join("flows"))?;
    std::fs::write(&path, serde_json::to_vec(&file)?)?;
    let (d, project) = start(&dirs).await?;
    let small = |p: &std::path::Path| -> TestResult<Value> {
        let saved: Value = serde_json::from_slice(&std::fs::read(p)?)?;
        Ok(saved["appetite"]["small_minutes"].clone())
    };
    assert_eq!(small(&path)?, json!(1));
    let graph = ok(&d, Method::GET, "/api/flows/flw_one", Value::Null).await?;
    ok(&d, Method::PUT, "/api/flows/flw_one", graph).await?;
    assert_eq!(small(&path)?, json!(1), "the graph save lost the appetite");
    let extra = json!({"flow_id": "flw_one", "appetite": "small"});
    let s = launch(&d, &project, extra).await?;
    let snap = (s.launch_snapshot.as_ref()).and_then(|l| l.flow.appetite);
    assert_eq!(snap.map(|a| a.small_minutes), Some(1));
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    sqlx::query(
        "INSERT INTO card_run_intervals (session_id, card_id, run_id, card_size, \
         started_at_utc_ms, ended_at_utc_ms) VALUES (?1, 'crd_old', 'run_old', 'S', 0, 90000)",
    )
    .bind(s.id.as_str())
    .execute(store.db().pool())
    .await?;
    let go = |n: usize| std::fs::write(dirs.2.path().join(format!("go{n}")), "");
    go(1)?;
    let uri = format!("/api/sessions/{}", s.id);
    let mut line = String::new();
    until("the warning line", async || {
        let now: Session = serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
        let found = (now.turns.iter().flat_map(|t| t.activity.iter()))
            .find(|a| a.text.contains("Small appetite"));
        line = found.map(|a| a.text.clone()).unwrap_or_default();
        Ok(!line.is_empty())
    })
    .await?;
    for n in 2..=3 {
        go(n)?;
    }
    d.shutdown().await;
    assert!(
        line.ends_with("past the Small appetite of 1 min. Work goes on."),
        "{line}"
    );
    Ok(())
}
