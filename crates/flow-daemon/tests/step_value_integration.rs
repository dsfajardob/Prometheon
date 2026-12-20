#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A step's value over a fake CLI that answers as the Claude class does (a JSON stream that
//! ends in a result envelope whose `result` is the answer): a verdict is read from the answer,
//! also when the step captured a file; a Text step with no file passes its check; the `Size:`
//! line is read from the answer, also when the step captured a file; and the verdict of a
//! step's checker is read from its answer, never from the envelope (SIZE-05).

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AppetiteChoice, CardExecutionState, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, Session, SessionCheckpoint,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeClaude(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeClaude {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            version: Some("2.1.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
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

/// What the Claude class's CLI prints for `answer`: an assistant message, then the result
/// envelope.
fn claude_stream(answer: &str) -> String {
    let lines = [
        json!({"type": "assistant", "message": {"model": "claude-opus-4-6", "content": [{"type": "text", "text": answer}]}}),
        json!({"type": "result", "subtype": "success", "is_error": false, "result": answer, "session_id": "ses_fake",
            "usage": {"input_tokens": 10, "output_tokens": 5}}),
    ];
    lines.map(|l| format!("{l}\n")).concat()
}

/// One answer of the fake CLI: the prompt marker, the answer and the file it writes to
/// `out/<marker>.md` first, if any.
type Answer<'a> = (&'a str, &'a str, Option<&'a str>);

/// Starts a daemon over `<root>/ws` whose fake Claude answers each prompt by the first marker
/// of `answers` it holds (`done` otherwise); saves a flow of `steps` (`(step, marker, extra)`,
/// one agent each, chained; `output_globs` and `check` (the checker's marker) in `extra` add
/// to the step's agents) and launches a session.
async fn launch(
    root: &Path,
    steps: &[(&str, &str, Value)],
    answers: &[Answer<'_>],
) -> TestResult<(RunningDaemon, String)> {
    let (ws, cli, dir) = (root.join("ws"), root.join("claude"), root.display());
    std::fs::create_dir_all(&ws)?;
    std::fs::write(root.join("done.jsonl"), claude_stream("done"))?;
    let mut markers = String::new();
    for (marker, answer, file) in answers {
        std::fs::write(root.join(format!("{marker}.jsonl")), claude_stream(answer))?;
        if let Some(file) = file {
            std::fs::write(root.join(format!("{marker}.file")), file)?;
        }
        markers.push_str(marker);
        markers.push(' ');
    }
    let script = format!(
        "#!/bin/sh\np=$(cat)\nfor m in {markers}; do case \"$p\" in *$m*)\n\
         [ -f '{dir}/'$m.file ] && mkdir -p out && cp '{dir}/'$m.file out/$m.md\n\
         exec cat '{dir}/'$m.jsonl ;; esac; done\nexec cat '{dir}/done.jsonl'\n"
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
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude(cli))).await?;
    let (_, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    let (mut turns, mut agents, mut connections, mut from) =
        (vec![], vec![], vec![], "start".to_owned());
    for (i, (step, marker, extra)) in steps.iter().enumerate() {
        let mut turn = json!({"id": step, "order_index": i + 1, "title": step, "description": ""});
        if let (Some(t), Some(e)) = (turn.as_object_mut(), extra.as_object()) {
            t.extend(e.clone());
        }
        let globs = (turn.as_object_mut()).and_then(|t| t.remove("output_globs"));
        let check = (turn.as_object_mut()).and_then(|t| t.remove("check"));
        let node = format!("n_{step}");
        let mut nodes = vec![(node.clone(), json!(marker), json!({"kind": "any"}))];
        if let (Some(check), Some(t)) = (check, turn.as_object_mut()) {
            let checker = format!("n_check_{step}");
            t.insert("check_by".to_owned(), json!(checker));
            nodes.push((checker, check, json!({"kind": "verdict"})));
        }
        turns.push(turn);
        for (j, (id, prompt, contract)) in nodes.into_iter().enumerate() {
            let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
            let profile = json!({"project_id": null, "name": format!("Value {id}"), "role": "Worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-opus-4-6", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
                "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
            let (status, body) = send(&d, Method::POST, "/api/agents", profile).await?;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            let globs = if j == 0 { globs.clone() } else { None };
            let kind = if j == 0 {
                json!(null)
            } else {
                json!("Verdict")
            };
            agents.push(json!({"node_id": id, "label": id, "agent_id": body["id"], "turn_id": step, "output_kind": kind,
                "output_globs": globs.unwrap_or(json!([])), "position": {"x": i + 1, "y": j}}));
        }
        let port = if from == "start" { "out" } else { "text" };
        connections.push(json!({"id": format!("{from}-{node}"), "from_node": from, "from_port": port, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = node;
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_value", "name": "value", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "agents": agents, "inputs": [], "loops": [], "connections": connections,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let req = json!({"project_id": project["id"], "flow_id": "flw_value", "title": "s", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok((d, body["id"].as_str().ok_or("no id")?.to_owned()))
}

/// Polls the session and its checkpoints (at most 30 s) until `done` returns something.
async fn wait_until<T>(
    d: &RunningDaemon,
    root: &Path,
    sid: &str,
    done: impl Fn(&Session, &[SessionCheckpoint]) -> Option<T>,
) -> TestResult<T> {
    for _ in 0..300 {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        let s: Session = serde_json::from_value(body)?;
        let cps = match d.state().workspaces.lookup(&root.join("ws")).await? {
            WorkspaceLookup::Open(store) => store.db().list_checkpoints(&s.id).await?,
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Vec::new(),
        };
        if let Some(found) = done(&s, &cps) {
            return Ok(found);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

/// The first attempt of step `step` once it ended: its state, its verdict and its error.
async fn first_attempt(
    d: &RunningDaemon,
    root: &Path,
    sid: &str,
    step: &str,
) -> TestResult<(CardExecutionState, Option<bool>, Option<String>)> {
    wait_until(d, root, sid, |s, cps| {
        let turn = s.turns.iter().find(|t| t.title == step)?;
        let cp = (cps.iter()).find(|c| c.turn_id == turn.id && c.attempt.get() == 1)?;
        let ended = matches!(
            cp.state,
            CardExecutionState::Succeeded | CardExecutionState::Failed
        );
        ended.then(|| (cp.state, cp.verdict_approved, cp.error.clone()))
    })
    .await
}

#[tokio::test]
async fn a_verdict_is_read_from_the_answer_with_or_without_a_captured_file() -> TestResult {
    // (the answer, the file the step captures, the verdict read)
    let cases = [
        ("approved\nAll good.", Some("approved\nnotes"), true),
        ("approved\nAll good.", None, true),
        ("rejected: the tests fail", None, false),
    ];
    for (answer, file, want) in cases {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let review = json!({"output_kind": "Verdict", "output_globs": ["out/*.md"]});
        let steps = [("review", "REVIEW_IT", review)];
        let (d, sid) = launch(&root, &steps, &[("REVIEW_IT", answer, file)]).await?;
        let got = first_attempt(&d, &root, &sid, "review").await;
        d.shutdown().await;
        let (state, verdict, error) = got?;
        assert_eq!(
            (state, verdict),
            (CardExecutionState::Succeeded, Some(want)),
            "{answer} {file:?}: {error:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_text_step_with_no_captured_file_passes_its_check() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let steps = [("write", "WRITE_TEXT", json!({"output_kind": "Text"}))];
    let answers = [("WRITE_TEXT", "# Notes\nThe answer.", None)];
    let (d, sid) = launch(&root, &steps, &answers).await?;
    let got = first_attempt(&d, &root, &sid, "write").await;
    d.shutdown().await;
    let (state, _, error) = got?;
    assert_eq!(state, CardExecutionState::Succeeded, "{error:?}");
    Ok(())
}

#[tokio::test]
async fn the_size_line_is_read_from_the_answer_also_when_a_file_was_captured() -> TestResult {
    let cards = r#"[{"code":"K-1","title":"One","brief":"x","size":"S"}]"#;
    for file in [Some("# Spec\nNo size here."), None] {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let spec = json!({"output_kind": "Text", "output_globs": ["out/*.md"]});
        let plan = json!({"output_kind": "Cards", "gate": {"kind": "select_items"}});
        let steps = [("spec", "WRITE_SPEC", spec), ("plan", "MAKE_CARDS", plan)];
        let answers = [
            ("MAKE_CARDS", cards, None),
            ("WRITE_SPEC", "Size: Small\n# Spec", file),
        ];
        let (d, sid) = launch(&root, &steps, &answers).await?;
        let got = wait_until(&d, &root, &sid, |s, cps| {
            let failed = cps.iter().any(|c| c.state == CardExecutionState::Failed);
            let size = s.resolved_appetite.map(Ok);
            size.or_else(|| failed.then(|| Err(format!("{cps:?}"))))
        })
        .await;
        d.shutdown().await;
        assert_eq!(got?, Ok(AppetiteChoice::Small), "{file:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_checker_verdict_is_read_from_its_answer() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    // The writer captures its file, so its own check passes whichever value it reads.
    let spec = json!({"output_kind": "Text", "check": "CHECK_SPEC", "output_globs": ["out/*.md"]});
    let steps = [("spec", "WRITE_SPEC", spec)];
    let answers = [
        ("CHECK_SPEC", "approved\nThe criteria are measurable.", None),
        ("WRITE_SPEC", "Written.", Some("# Spec\nCriteria.")),
    ];
    let (d, sid) = launch(&root, &steps, &answers).await?;
    let got = wait_until(&d, &root, &sid, |s, _| {
        let turn = s.turns.iter().find(|t| t.title == "spec")?;
        turn.spec_checks.as_ref()?.first().cloned()
    })
    .await;
    d.shutdown().await;
    let check = got?;
    assert!(check.passed, "{check:?}");
    Ok(())
}
