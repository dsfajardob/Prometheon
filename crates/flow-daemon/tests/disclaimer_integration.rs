#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeMap, path::Path};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    CliProviderDetector, HarnessDetection, Session, SessionId, SessionStatus,
    session_runtime::PauseReason,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

mod support;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// No CLI is installed, so no launch past the gate can start a real one.
struct NoClis;

#[async_trait::async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

const CHILD: &str = "PROMETHEON_DISCLAIMER_CHILD";

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let target = to.join(path.file_name().unwrap_or_default());
        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map(drop)?;
        }
    }
    Ok(())
}

/// Every file under `roots` but SQLite's shared-memory index (readers write to it).
fn snapshot(roots: &[&Path]) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for path in std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
        {
            if path.is_dir() {
                walk(&path, out);
            } else if !path.to_string_lossy().ends_with("-shm") {
                out.insert(
                    path.display().to_string(),
                    std::fs::read(&path).unwrap_or_default(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    for root in roots {
        walk(root, &mut out);
    }
    out
}

/// Each launch path, blocked before acceptance, past the gate after it, and blocked again once
/// the disclaimer's version is raised. Runs in a child pointed at a copy of the definitions.
#[tokio::test]
async fn launches_need_the_current_disclaimer_version_accepted() -> TestResult {
    let tmp = TempDir::new()?;
    if std::env::var_os(CHILD).is_none() {
        let defs = tmp.path().join("definitions");
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions"),
            &defs,
        )?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "launches_need_the_current_disclaimer_version_accepted",
            ])
            .env(CHILD, "1")
            .env("FLOW_DEFINITIONS_DIR", &defs)
            .output()?;
        let log = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        return if out.status.success() {
            Ok(())
        } else {
            Err(format!("child failed:\n{log}").into())
        };
    }
    let (data, ws) = (tmp.path().join("data"), tmp.path().join("ws"));
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, std::sync::Arc::new(NoClis)).await?;
    let (st, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    assert_eq!(st, 201, "{project}");
    let turn = json!({"title": "T", "round": 1, "requires": "", "human_gate": false, "loop_label": null, "agent_names": [],
        "output_spec": {"requirement": "None", "expected_kind": null, "description": ""}});
    let session = json!({"project_id": project["id"], "project_name": null, "title": "S", "brief": "", "yolo_enabled": false, "turns": [turn]});
    let pid = project["id"].as_str().unwrap_or_default();
    let launches = [
        ("/api/sessions".to_owned(), session.clone()),
        // A shipped flow: refused inside RunManager, the choke point of every run.
        (
            format!("/api/projects/{pid}/flows/flw_single_agent/runs"),
            json!({"brief": "Go", "spec_id": null}),
        ),
        ("/api/sessions/ses_x/resume".to_owned(), json!({})),
        ("/api/agents/agt_x/test".to_owned(), json!({})),
        ("/api/agents/agt_x/prepare".to_owned(), json!({})),
        ("/api/flows/flw_x/nodes/n1/test-run".to_owned(), json!({})),
        ("/api/recovery/resume-all".to_owned(), json!({})),
        ("/api/builder/chats/bch_x/messages".to_owned(), json!({})),
    ];
    let required = |body: &Value| body["fields"][0]["code"] == "DISCLAIMER_REQUIRED";
    for (uri, body) in &launches {
        let (st, answer) = send(&d, Method::POST, uri, body.clone()).await?;
        assert!(
            st == 409 && required(&answer),
            "{uri} before acceptance: {st} {answer}"
        );
    }
    let (_, view) = send(&d, Method::GET, "/api/disclaimer", Value::Null).await?;
    assert_eq!(
        (
            view["status"]["status"].as_str(),
            view["disclaimer"]["text_version"].as_u64()
        ),
        (Some("not_accepted"), Some(1))
    );

    // Accepting another version is refused; accepting the current one writes only the settings.
    let (st, _) = send(
        &d,
        Method::POST,
        "/api/disclaimer/accept",
        json!({"text_version": 2}),
    )
    .await?;
    assert_eq!(st, 409);
    let before = snapshot(&[&data, &ws]);
    let (st, view) = send(
        &d,
        Method::POST,
        "/api/disclaimer/accept",
        json!({"text_version": 1}),
    )
    .await?;
    assert_eq!(
        (st, view["status"]["status"].as_str()),
        (200, Some("accepted")),
        "{view}"
    );
    let after = snapshot(&[&data, &ws]);
    let changed: Vec<_> = after
        .iter()
        .filter(|(k, v)| before.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    assert_eq!(
        changed,
        vec![data.join("settings.json").display().to_string()]
    );
    // A settings write keeps the acceptance.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({"start_page": "flows"}),
    )
    .await?;
    assert_eq!(st, 200);
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("settings.json"))?)?;
    assert_eq!(stored["disclaimer_acceptance"]["text_version"], 1);

    for (uri, body) in &launches {
        let (st, answer) = send(&d, Method::POST, uri, body.clone()).await?;
        assert!(!required(&answer), "{uri} after acceptance: {st} {answer}");
        if uri == "/api/sessions" {
            assert_eq!(st, 201, "{answer}");
        }
    }

    // A raised version needs a new acceptance.
    let file = Path::new(&std::env::var("FLOW_DEFINITIONS_DIR")?).join("disclaimer.json");
    std::fs::write(
        &file,
        std::fs::read_to_string(&file)?.replacen("\"text_version\": 1", "\"text_version\": 2", 1),
    )?;
    let (_, view) = send(&d, Method::GET, "/api/disclaimer", Value::Null).await?;
    assert_eq!(view["status"]["status"], "outdated_version", "{view}");
    let (st, answer) = send(&d, Method::POST, "/api/sessions", session.clone()).await?;
    assert!(
        st == 409 && required(&answer),
        "after the bump: {st} {answer}"
    );
    // A text that does not parse is the app's fault: 500, never the refusal no accept could pass.
    std::fs::write(&file, "{ not json")?;
    let (st, answer) = send(&d, Method::POST, "/api/sessions", session).await?;
    assert!(
        st == 500 && !required(&answer),
        "broken disclaimer: {st} {answer}"
    );
    d.shutdown().await;
    Ok(())
}

struct FakeHermes(std::path::PathBuf);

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

type Dirs = (TempDir, TempDir, TempDir);

/// Boots on `dirs` (data, workspace, bin) with a fake Hermes that logs each call to
/// `bin/calls.log`; `accept` stores the current acceptance before the start.
async fn boot(dirs: &Dirs, accept: bool) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let config = if accept {
        support::accepted(config)
    } else {
        config
    };
    let cli = FakeHermes(dirs.2.path().join("hermes"));
    Ok(start_daemon_with_detector(config, std::sync::Arc::new(cli)).await?)
}

/// A one-step flow session, accepted, waiting at the step's "wait for me" gate: no run yet.
#[cfg(unix)]
async fn gated_session(dirs: &Dirs) -> TestResult<(RunningDaemon, Session, Value)> {
    use std::os::unix::fs::PermissionsExt;
    let (bin, ws) = (dirs.2.path(), dirs.1.path());
    let log = bin.join("calls.log").display().to_string();
    std::fs::write(
        bin.join("hermes"),
        format!("#!/bin/sh\necho \"$*\" >> '{log}'\necho done\n"),
    )?;
    std::fs::set_permissions(bin.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    let d = boot(dirs, true).await?;
    let agent: flow_contracts::AgentProfile = serde_json::from_value(json!({
        "id": "agt_ok", "project_id": null, "name": "ok", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    flow_daemon::agent_configs::persist_global_agent_profile_file_first(
        &d.state().db,
        dirs.0.path(),
        &agent,
        registry,
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let flow: flow_contracts::FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_gate", "name": "gate", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Any",
            "gate": {"kind": "pre_turn_wait_for_me"}}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_build", "label": "n_build", "agent_id": "agt_ok", "turn_id": "build", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_build", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    use flow_contracts::FlowEngineBackend;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
    assert_eq!(
        send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?)
            .await?
            .0,
        201
    );
    let (_, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_gate", "title": "g", "brief": "Goal", "yolo_enabled": false, "turns": []});
    let (st, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, 201, "{session}");
    let session: Session = serde_json::from_value(session)?;
    for _ in 0..300 {
        let (_, items) = send(&d, Method::GET, "/api/attention", Value::Null).await?;
        let gate = items["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| i["session_id"] == json!(session.id) && i["gate"].is_object());
        if let Some(item) = gate {
            return Ok((d, session, item["gate"].clone()));
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err("no gate opened".into())
}

async fn wait_session(
    d: &RunningDaemon,
    sid: &SessionId,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..300 {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let session: Session = serde_json::from_value(body)?;
        if done(&session) {
            return Ok(session);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err("the session never got there".into())
}

/// A decision taken while the disclaimer is not accepted starts no run: the session pauses with
/// the notice, a resume is refused until the user accepts, and then it runs.
#[cfg(unix)]
#[tokio::test]
async fn a_gate_decided_without_acceptance_pauses_the_session_and_starts_nothing() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s, gate) = gated_session(&dirs).await?;
    std::fs::write(dirs.0.path().join("settings.json"), "{}")?;
    let decide = format!(
        "/api/sessions/{}/gates/{}/decide",
        s.id,
        gate["gate_id"].as_str().unwrap_or_default()
    );
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    assert_eq!(send(&d, Method::POST, &decide, approve).await?.0, 202);
    let notice = Some(PauseReason::DisclaimerRequired);
    let paused = wait_session(&d, &s.id, |x| x.pause_reason == notice).await?;
    assert_eq!(paused.status, SessionStatus::Paused);
    let calls = dirs.2.path().join("calls.log");
    assert!(!calls.exists(), "a run started without acceptance");
    let resume = format!("/api/sessions/{}/resume", s.id);
    let (st, body) = send(&d, Method::POST, &resume, json!({})).await?;
    assert_eq!(
        (st, &body["fields"][0]["code"]),
        (409, &json!("DISCLAIMER_REQUIRED"))
    );
    assert_eq!(
        send(
            &d,
            Method::POST,
            "/api/disclaimer/accept",
            json!({"text_version": 1})
        )
        .await?
        .0,
        200
    );
    assert_eq!(send(&d, Method::POST, &resume, json!({})).await?.0, 202);
    wait_session(&d, &s.id, |x| x.status == SessionStatus::Completed).await?;
    assert!(calls.exists(), "the resume after accepting ran the step");
    d.shutdown().await;
    Ok(())
}

/// With the auto-resume policy and no acceptance, a restart resumes nothing.
#[cfg(unix)]
#[tokio::test]
async fn auto_resume_at_boot_without_acceptance_resumes_nothing() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s, _) = gated_session(&dirs).await?;
    d.shutdown().await;
    // What a daemon killed while the session was running leaves.
    let store_db = &flow_contracts::WorkspacePaths::of(dirs.1.path()).store_db;
    let db = flow_daemon::WorkspaceDb::connect(store_db).await?;
    let mut running = db.get_session(&s.id, None).await?.ok_or("no session")?;
    let read = running.updated_at_utc_ms;
    running.status = SessionStatus::Running;
    db.update_session(&running, read).await?;
    db.pool().close().await;
    std::fs::write(
        dirs.0.path().join("settings.json"),
        r#"{"after_restart":"auto_resume"}"#,
    )?;
    let d = boot(&dirs, false).await?;
    let db = flow_daemon::WorkspaceDb::connect(store_db).await?;
    let after = db.get_session(&s.id, None).await?.ok_or("no session")?;
    db.pool().close().await;
    assert_eq!(
        (after.status, after.pause_reason),
        (SessionStatus::Paused, Some(PauseReason::Restart))
    );
    d.shutdown().await;
    Ok(())
}

/// The record of one billed run of `usd` in session `sid` (FTR-PRICING).
fn billed_run(
    sid: &SessionId,
    dir: &Path,
    usd: f64,
) -> TestResult<(
    flow_contracts::session_runtime::InvocationPlan,
    flow_contracts::session_runtime::InvocationResult,
)> {
    let tools =
        json!({"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []});
    let agent = json!({
        "schema_version": 1, "agent_id": "agt_ok", "name": "ok", "role": "worker", "category": "Cli",
        "harness_class": "HermesHarness", "provider": "Hermes", "model": "hermes-default", "system_prompt": "",
        "main_prompt": "", "output_contract": {"kind": "any"}, "fallback_models": [], "capabilities": [],
        "fallback_when_judging": false, "budgets": {"timeout_secs": 60}, "tools": tools,
    });
    let plan = serde_json::from_value(json!({
        "invocation_id": "inv_billed", "kind": "work", "run_id": "run_billed", "node_id": "n_build",
        "agent_id": "agt_ok", "iteration": 1, "session_id": sid, "budgets": {"timeout_secs": 60},
        "agent_snapshot": agent,
        "invocation": {"system_prompt": "", "prompt": "Go", "conversation": {"mode": "fresh"}, "permissions": tools,
            "working_dir": dir, "extra_dirs": [], "mcp_servers": [], "scratch_dir": dir},
        "prompt": flow_contracts::ComposedPromptBundle::default(),
        "grants": flow_contracts::ToolGrantSet::default(),
    }))?;
    let result = serde_json::from_value(json!({
        "invocation_id": "inv_billed", "started_at_utc_ms": 1, "duration_ms": 5,
        "output_validation": [], "usage": [],
        "cost": {"cost_usd": usd, "source": "cli_reported", "billing_class": "billed", "partial": true},
    }))?;
    Ok((plan, result))
}

/// A session whose billed runs reached its cost limit starts nothing more: deciding the gate
/// pauses it at the limit with no CLI started, and it runs once the limit is raised.
#[cfg(unix)]
#[tokio::test]
async fn a_session_at_its_cost_limit_pauses_before_the_next_step() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s, gate) = gated_session(&dirs).await?;
    let limit = format!("/api/sessions/{}/cost-limit", s.id);
    assert_eq!(
        send(&d, Method::PUT, &limit, json!({"max_billed_usd": 5.0}))
            .await?
            .0,
        200
    );
    let store = d.state().workspaces.open(dirs.1.path()).await?;
    let (plan, result) = billed_run(&s.id, dirs.1.path(), 6.0)?;
    store.db().record_invocation(&plan, &result).await?;
    let decide = format!(
        "/api/sessions/{}/gates/{}/decide",
        s.id,
        gate["gate_id"].as_str().unwrap_or_default()
    );
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    assert_eq!(send(&d, Method::POST, &decide, approve).await?.0, 202);
    let at_limit = Some(PauseReason::Limit {
        kind: flow_contracts::session_runtime::LimitKind::BilledCost,
    });
    let paused = wait_session(&d, &s.id, |x| x.pause_reason == at_limit).await?;
    assert_eq!(paused.status, SessionStatus::Paused);
    let calls = dirs.2.path().join("calls.log");
    assert!(!calls.exists(), "a run started past the cost limit");
    let (_, view) = send(&d, Method::GET, &limit, Value::Null).await?;
    // The run moved and one attempt had no price: its $6 floor counts toward the limit, and
    // the run is named as not fully priced.
    let read = (view["max_billed_usd"].as_f64(), view["billed_usd"].as_f64());
    assert_eq!(read, (Some(5.0), Some(6.0)), "{view}");
    assert_eq!(view["billed_unpriced_runs"], 1, "{view}");
    // A new limit at or below what is billed would not lift the pause: refused.
    assert_eq!(
        send(&d, Method::PUT, &limit, json!({"max_billed_usd": 6.0}))
            .await?
            .0,
        422
    );
    assert_eq!(
        send(&d, Method::PUT, &limit, json!({"max_billed_usd": 10.0}))
            .await?
            .0,
        200
    );
    let resume = format!("/api/sessions/{}/resume", s.id);
    assert_eq!(send(&d, Method::POST, &resume, json!({})).await?.0, 202);
    wait_session(&d, &s.id, |x| x.status == SessionStatus::Completed).await?;
    assert!(
        calls.exists(),
        "the resume after raising the limit ran the step"
    );
    d.shutdown().await;
    Ok(())
}
