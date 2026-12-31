#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! FINDINGS #14: an agent whose CLI worked and then failed is shown with what that cost. Over a
//! fake Claude Code asset worker that reports its tokens but leaves its file outside its output
//! folder (its contract fails twice, as in the evidence), the failed step and its agent count the
//! tokens the CLI reported, as the Usage view does.
//!
//! FINDINGS #42: each agent of a step shows its own time and its latest try's tokens, never the
//! step's wall time or every attempt's tokens; the step itself keeps what all its runs spent.

mod support;

use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    InvocationRecord, LoginState, Session, SessionStatus, TurnStatus,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeClaude(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeClaude {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn git(dir: &std::path::Path, args: &[&str]) -> TestResult {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?} failed: {out:?}").into());
    }
    Ok(())
}

#[tokio::test]
async fn a_failed_agent_counts_the_tokens_its_cli_reported() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    git(ws.path(), &["init", "-b", "main"])?;
    std::fs::write(ws.path().join("README.md"), "# Art\n")?;
    git(ws.path(), &["add", "README.md"])?;
    git(ws.path(), &["commit", "-m", "initial"])?;
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fixture = std::fs::canonicalize(fixture.join("fake-cli-provider.mjs"))?;
    let cli = bin.path().join("claude");
    // The CLI works (and reports what it used), but writes its file outside `art`.
    let script = format!(
        "#!/bin/sh\nexport FAKE_CLI_TOKENS_IN=1200 FAKE_CLI_TOKENS_OUT=340 FAKE_CLI_DELIVERABLE=robot.png FAKE_CLI_RESULT_TEXT=Done.\nexec node '{}' --provider claude \"$@\"\n",
        fixture.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude(cli))).await?;
    let outcome = async {
        let agent = serde_json::from_value(json!({
            "id": "agt_f", "project_id": null, "name": "Failing Maker", "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "", "effort": null,
                "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []},
                "asset_worker": {"ways": ["template"], "output_path": "art"}},
            "output_contract": {"kind": "asset", "accepted_mimes": []}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        let saved = persist_global_agent_profile_file_first(
            &d.state().db,
            data.path(),
            &agent,
            registry,
            false,
            None,
        );
        saved.await.map_err(|e| format!("{e:?}"))?;
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_fail", "name": "fail", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "make", "order_index": 1, "title": "Make", "description": "", "output_kind": "Any"}],
            "inputs": [], "loops": [],
            "agents": [{"node_id": "agent-sprite", "label": "Sprite Maker", "agent_id": "agt_f", "turn_id": "make", "position": {"x": 1, "y": 0}}],
            "connections": [{"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "agent-sprite", "to_port": "prompt",
                "kind": "Forward", "interaction": "OutputHandoff"}],
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        let (status, body) = call(&d, Method::POST, "/api/flows", graph).await?;
        assert!(status.is_success(), "{status} {body}");
        let body = json!({"name": "P", "description": "", "root_path": ws.path()});
        let project = call(&d, Method::POST, "/api/projects", body).await?.1;
        let launch = json!({"project_id": project["id"], "flow_id": "flw_fail", "title": "fail",
            "brief": "Draw a robot.", "yolo_enabled": false, "turns": [], "max_rounds": 1});
        let (status, session) = call(&d, Method::POST, "/api/sessions", launch).await?;
        assert_eq!(status, StatusCode::CREATED, "{session}");
        let uri = format!("/api/sessions/{}", session["id"].as_str().unwrap_or_default());
        let (mut failed, mut last) = (None, String::new());
        for _ in 0..400 {
            let (_, body) = call(&d, Method::GET, &uri, Value::Null).await?;
            let s: Session = serde_json::from_value(body)?;
            let turn = s.turns.first().map(|t| t.status);
            if turn == Some(TurnStatus::Failed) && s.status != SessionStatus::Running {
                failed = Some(s);
                break;
            }
            last = format!("{:?} {turn:?}", s.status);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let s = failed.ok_or_else(|| format!("the step never failed: {last}"))?;
        let turn = s.turns.first().ok_or("no turn")?;
        let agent = turn.agents.first().ok_or("no agent")?;
        let reported = agent.reported_tokens.ok_or("nothing reported")?;
        // Its first try and its repair try, 1,200 in and 340 out each.
        assert_eq!(reported.input_tokens, Some(2400), "{reported:?}");
        let pair = |t: &flow_contracts::TokenUsage| (t.input_tokens, t.output_tokens);
        let cli = (
            reported.input_tokens.unwrap_or(0),
            reported.output_tokens.unwrap_or(0),
        );
        assert_eq!(pair(&agent.tokens), cli, "the agent counts what its CLI used");
        assert_eq!(pair(&turn.tokens), cli, "so does its step");
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// Reads the session until `reached` holds of it (at most 60 s).
async fn until(
    d: &RunningDaemon,
    uri: &str,
    what: &str,
    reached: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let mut last = String::new();
    for _ in 0..600 {
        let s: Session = serde_json::from_value(call(d, Method::GET, uri, Value::Null).await?.1)?;
        if reached(&s) {
            return Ok(s);
        }
        last = format!("{:?} {:?}", s.status, s.turns.first().map(|t| t.status));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("never reached {what}: {last}").into())
}

#[tokio::test]
async fn each_agent_shows_its_own_time_and_its_latest_trys_tokens() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fixture = std::fs::canonicalize(fixture.join("fake-cli-provider.mjs"))?;
    let (fake, dir) = (fixture.display(), bin.path().display());
    // The writer works 0.4 s; the reviewer fails after 0.2 s until `fixed` exists, then works
    // 0.3 s. Each reports what it used.
    let shim = format!(
        "#!/bin/sh\n\
         case \" $* \" in *\" --version \"*|*\" -V \"*) exec node '{fake}' --provider claude \"$@\" ;; esac\n\
         input=$(cat)\n\
         export FAKE_CLI_NO_DELIVERABLE=1\n\
         case \"$input\" in\n\
         *REVIEW_THE_DRAFT*) if [ -f '{dir}/fixed' ]; then\n\
           export FAKE_CLI_SLEEP_MS=300 FAKE_CLI_TOKENS_IN=300 FAKE_CLI_TOKENS_OUT=30 FAKE_CLI_RESULT_TEXT=Approved.\n\
         else\n\
           export FAKE_CLI_SLEEP_MS=200 FAKE_CLI_TOKENS_IN=900 FAKE_CLI_TOKENS_OUT=90 FAKE_CLI_RESULT_TEXT=Broken. FAKE_CLI_EXIT_CODE=1\n\
         fi ;;\n\
         *) export FAKE_CLI_SLEEP_MS=400 FAKE_CLI_TOKENS_IN=100 FAKE_CLI_TOKENS_OUT=10 FAKE_CLI_RESULT_TEXT=Written. ;;\n\
         esac\n\
         printf '%s' \"$input\" | exec node '{fake}' --provider claude \"$@\"\n"
    );
    let cli = bin.path().join("claude");
    std::fs::write(&cli, shim)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude(cli))).await?;
    let outcome = async {
        for (id, name, prompt) in [
            ("agt_writer", "Writer", "WRITE_THE_DRAFT"),
            ("agt_reviewer", "Reviewer", "REVIEW_THE_DRAFT"),
        ] {
            let agent = serde_json::from_value(json!({
                "id": id, "project_id": null, "name": name, "role": "worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "", "effort": null,
                    "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
                "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
                "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
            }))?;
            let registry = d.state().harness_registry.as_ref();
            let saved = persist_global_agent_profile_file_first(
                &d.state().db,
                data.path(),
                &agent,
                registry,
                false,
                None,
            );
            saved.await.map_err(|e| format!("{e:?}"))?;
        }
        let node = |node: &str, agent: &str, x: u32| {
            json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": "build", "position": {"x": x, "y": 0}})
        };
        let link = |from: &str, port: &str, to: &str| {
            json!({"id": format!("{from}-{to}"), "from_node": from, "from_port": port, "to_node": to,
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
        };
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_two", "name": "two", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "build", "order_index": 1, "title": "Build", "description": "", "output_kind": "Any"}],
            "inputs": [], "loops": [],
            "agents": [node("n_writer", "agt_writer", 1), node("n_reviewer", "agt_reviewer", 2)],
            "connections": [link("start", "out", "n_writer"), link("n_writer", "text", "n_reviewer")],
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        let (status, body) = call(&d, Method::POST, "/api/flows", graph).await?;
        assert!(status.is_success(), "{status} {body}");
        let body = json!({"name": "P", "description": "", "root_path": ws.path()});
        let project = call(&d, Method::POST, "/api/projects", body).await?.1;
        let launch = json!({"project_id": project["id"], "flow_id": "flw_two", "title": "two",
            "brief": "Write it up.", "yolo_enabled": false, "turns": [], "max_rounds": 1, "delivery_policy": "Manual"});
        let (status, session) = call(&d, Method::POST, "/api/sessions", launch).await?;
        assert_eq!(status, StatusCode::CREATED, "{session}");
        let sid = session["id"].as_str().unwrap_or_default().to_owned();
        let uri = format!("/api/sessions/{sid}");
        let step = |s: &Session, status| s.turns.first().is_some_and(|t| t.status == status);
        let s = until(&d, &uri, "Build failed", |s| step(s, TurnStatus::Failed)).await?;
        let build = s.turns.first().ok_or("no turn")?;
        std::fs::write(bin.path().join("fixed"), "")?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let retry = format!("/api/sessions/{sid}/turns/{}/retry", build.id);
        let (status, body) = call(&d, Method::POST, &retry, json!({})).await?;
        assert!(status.is_success(), "{status} {body}");
        let s = until(&d, &uri, "Build done", |s| step(s, TurnStatus::Done)).await?;
        let build = s.turns.first().ok_or("no turn")?;
        let (_, runs) = call(&d, Method::GET, &format!("{uri}/invocations"), Value::Null).await?;
        let runs: Vec<InvocationRecord> = serde_json::from_value(runs)?;
        let of = |agent: &str| -> Vec<&InvocationRecord> {
            (runs.iter())
                .filter(|r| r.agent_id.as_str() == agent && r.turn_id.as_ref() == Some(&build.id))
                .filter(|r| r.kind != Some(InvocationKind::Consult))
                .collect()
        };
        assert_eq!(of("agt_reviewer").len(), 2, "the reviewer failed once and ran again");
        let mut times = 0;
        for (id, tokens) in [("agt_writer", (100, 10)), ("agt_reviewer", (300, 30))] {
            let agent = (build.agents.iter())
                .find(|a| a.agent_id == Some(AgentId::from(id)))
                .ok_or(id)?;
            let latest = (of(id).into_iter())
                .max_by_key(|r| (r.started_at_utc_ms, r.id.clone()))
                .ok_or(id)?;
            let got = (agent.tokens.input_tokens, agent.tokens.output_tokens);
            assert_eq!(got, tokens, "{id}: its latest try's tokens, not every attempt's");
            assert_eq!(got, (latest.input_tokens, latest.output_tokens), "{id}");
            assert_eq!(agent.duration_ms, latest.duration_ms, "{id}: its own run's time");
            assert!(agent.duration_ms > 0, "{id}");
            let reported = agent.reported_tokens.and_then(|r| r.input_tokens);
            assert_eq!(reported, Some(tokens.0), "{id}");
            times += agent.duration_ms;
        }
        assert!(
            times < build.duration_ms,
            "the agents' own times ({times} ms) are not the step's wall time ({} ms)",
            build.duration_ms
        );
        // The step keeps what each of its tries spent, the failed one included.
        let spent: u64 = (runs.iter())
            .filter(|r| r.turn_id.as_ref() == Some(&build.id))
            .map(|r| r.input_tokens)
            .sum();
        assert!(build.tokens.input_tokens >= spent, "{:?}", build.tokens);
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}
