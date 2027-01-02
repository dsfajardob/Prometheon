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
    AgentConfigFile, AgentId, AppetiteChoice, CardExecutionState, CliProviderDetector,
    FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, OutputContract,
    Session, SessionCheckpoint, SessionStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    session_driver::{node_is_disabled, step_value_node},
    start_daemon_with_detector,
};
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
        ("rejected\nThe tests fail.", None, false),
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

#[test]
fn every_shipped_flows_step_value_node_is_pinned_and_the_id_order_mismatches_are_listed()
-> TestResult {
    let defs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");
    let mut agents = std::collections::BTreeMap::<AgentId, OutputContract>::new();
    for entry in std::fs::read_dir(defs.join("agents"))? {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let cfg: AgentConfigFile = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
            agents.insert(cfg.agent_id, cfg.output_contract);
        }
    }
    let mut flow_paths: Vec<_> = std::fs::read_dir(defs.join("flows"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    flow_paths.sort();

    let (mut all_steps, mut id_mismatches) = (Vec::new(), Vec::new());
    for path in &flow_paths {
        let flow: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
        let mut steps = flow.turns.clone();
        steps.sort_by_key(|s| s.order_index);
        for step in &steps {
            let right = step_value_node(&graph, step, &agents, &node_is_disabled)
                .ok_or_else(|| format!("{}/{}: no value node", flow.flow_id, step.id))?
                .id
                .as_str();
            let mut ids: Vec<&str> = (graph.nodes.iter())
                .filter(|n| {
                    n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
                        && !node_is_disabled(n)
                })
                .map(|n| n.id.as_str())
                .collect();
            ids.sort_unstable();
            let by_id = ids.last().copied().unwrap_or_default();
            if by_id != right {
                id_mismatches.push(format!("{}/{}: {by_id} -> {right}", flow.flow_id, step.id));
            }
            all_steps.push(format!("{}/{} -> {right}", flow.flow_id, step.id));
        }
    }

    assert_eq!(
        all_steps,
        [
            "flw_single_agent/turn_1_work -> worker",
            "tpl_blender_scene/turn_1_find -> code-find-blender",
            "tpl_blender_scene/turn_2_scene -> agent-critic",
            "tpl_bounded_loop/turn_1_iterate -> harness-loop-body",
            "tpl_bounded_loop/turn_2_summary -> harness-exit",
            "tpl_build_then_release_notes/turn_1_spec -> agent-pm-spec",
            "tpl_build_then_release_notes/turn_2_plan -> agent-pm",
            "tpl_build_then_release_notes/turn_3_impl -> agent-qa",
            "tpl_build_then_release_notes/turn_6_release_notes -> agent-writer",
            "tpl_calculator_tdd/turn_1_tests -> agent-tests",
            "tpl_calculator_tdd/turn_2_red -> code-first-run",
            "tpl_calculator_tdd/turn_3_green -> code-run-tests",
            "tpl_code_qa_loop/turn_1_design -> agent-architect",
            "tpl_code_qa_loop/turn_2_verify -> agent-qa",
            "tpl_code_qa_loop/turn_3_docs -> agent-writer",
            "tpl_converter_board/turn_1_plan -> agent-pm",
            "tpl_converter_board/turn_2_build -> agent-qa",
            "tpl_direct_cli_harness/turn_1_exec -> agent-antigravity",
            "tpl_game_dev/turn_1_plan -> agent-pm",
            "tpl_game_dev/turn_2_build -> agent-qa",
            "tpl_game_studio/turn_1_art -> team-art",
            "tpl_game_studio/turn_2_game -> team-game",
            "tpl_game_studio/turn_3_launch -> team-marketing",
            "tpl_game_studio_loop/turn_1_passes -> team-studio",
            "tpl_image_assets/turn_1_make -> agent-code",
            "tpl_marketing/turn_1_message -> agent-marketer",
            "tpl_marketing/turn_2_copy -> agent-copywriter",
            "tpl_nano_banana_studio/turn_1_brief -> agent-pm",
            "tpl_nano_banana_studio/turn_2_studio -> agent-qa",
            "tpl_nano_banana_studio/turn_3_integrate -> agent-frontend-dev",
            "tpl_parallel_fanout/turn_1_branches -> harness-branch-a",
            "tpl_picture_page/turn_1_look -> agent-director",
            "tpl_picture_page/turn_2_pictures -> agent-painter",
            "tpl_picture_page/turn_3_page -> code-check-page",
            "tpl_plain_words/turn_1_talk -> agent-writer",
            "tpl_plain_words/turn_2_count -> code-count",
            "tpl_pokemon_team/turn_1_names -> agent-names",
            "tpl_pokemon_team/turn_2_fetch -> code-fetch-one",
            "tpl_pokemon_team/turn_3_write -> code-write-team",
            "tpl_pokemon_team/turn_4_present -> agent-presenter",
            "tpl_release_notes_git/turn_1_history -> code-read-history",
            "tpl_release_notes_git/turn_2_notes -> code-check-notes",
            "tpl_research_report/turn_1_gather -> agent-researcher",
            "tpl_research_report/turn_2_verify -> agent-reviewer",
            "tpl_research_report/turn_3_report -> agent-writer",
            "tpl_research_then_build/turn_0_research -> agent-researcher",
            "tpl_research_then_build/turn_1_spec -> agent-pm-spec",
            "tpl_research_then_build/turn_2_plan -> agent-pm",
            "tpl_research_then_build/turn_3_impl -> agent-qa",
            "tpl_review_my_code/turn_1_audit -> agent-reviewer",
            "tpl_review_my_code/turn_2_report -> agent-writer",
            "tpl_small_fix/turn_1_plan -> agent-fix-planner",
            "tpl_small_fix/turn_2_implement -> agent-reviewer",
            "tpl_small_fix/turn_3_summary -> agent-writer",
            "tpl_software_factory/turn_1_spec -> agent-pm-spec",
            "tpl_software_factory/turn_2_plan -> agent-pm",
            "tpl_software_factory/turn_3_impl -> agent-qa",
            "tpl_tool_assets/turn_1_make -> agent-model",
        ]
    );
    // The 16 of 58 steps where sorting by node id named another node, with the right node.
    assert_eq!(
        id_mismatches,
        [
            "tpl_blender_scene/turn_2_scene: loop-scene -> agent-critic",
            "tpl_bounded_loop/turn_1_iterate: loop-controller -> harness-loop-body",
            "tpl_build_then_release_notes/turn_3_impl: impl-router -> agent-qa",
            "tpl_calculator_tdd/turn_3_green: loop-green -> code-run-tests",
            "tpl_code_qa_loop/turn_2_verify: verify-loop -> agent-qa",
            "tpl_converter_board/turn_2_build: card-owner -> agent-qa",
            "tpl_game_dev/turn_2_build: flow-art-tool -> agent-qa",
            "tpl_image_assets/turn_1_make: code-svg-png -> agent-code",
            "tpl_nano_banana_studio/turn_2_studio: asset-loop -> agent-qa",
            "tpl_parallel_fanout/turn_1_branches: harness-branch-b -> harness-branch-a",
            "tpl_picture_page/turn_3_page: loop-page -> code-check-page",
            "tpl_pokemon_team/turn_2_fetch: loop-fetch -> code-fetch-one",
            "tpl_research_then_build/turn_3_impl: impl-router -> agent-qa",
            "tpl_small_fix/turn_2_implement: fix-loop -> agent-reviewer",
            "tpl_software_factory/turn_3_impl: impl-router -> agent-qa",
            "tpl_tool_assets/turn_1_make: agent-sprite -> agent-model",
        ]
    );

    // Matching declared kind wins (first by flow node order); loops, routers and off nodes never give it.
    let ag = |id: &str, aid: &str, kind: &str, y: i32| json!({"node_id": id, "label": id, "agent_id": aid, "output_kind": kind, "turn_id": "s1", "position": {"x": 1, "y": y}});
    let edge = |id: &str, from: &str, fp: &str, to: &str, tp: &str| json!({"id": id, "from_node": from, "from_port": fp, "to_node": to, "to_port": tp, "kind": "Forward", "interaction": "OutputHandoff"});
    let multi: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_tie", "name": "tie", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "s1", "order_index": 1, "title": "S1", "description": "", "output_kind": "Cards"}],
        "inputs": [],
        "agents": [ag("z_verdict", "agt_starter_qa", "Verdict", 0), ag("m_cards_1", "agt_starter_pm", "Cards", 1), ag("y_cards_2", "agt_starter_pm", "Cards", 2)],
        "loops": [{"node_id": "zz_loop", "label": "L", "turn_id": "s1", "member_node_ids": ["z_verdict"],
            "policy": {"max_iterations": 2, "break_on_quota_warning": false, "until_data": []}, "position": {"x": 2, "y": 0}}],
        "routers": [{"node_id": "zz_router", "label": "R", "turn_id": "s1", "routes": [], "position": {"x": 3, "y": 0}}],
        "connections": [
            edge("e1", "start", "out", "z_verdict", "prompt"),
            edge("e2", "start", "out", "m_cards_1", "prompt"),
            edge("e3", "start", "out", "y_cards_2", "prompt"),
            edge("e4", "y_cards_2", "result", "zz_router", "in"),
        ],
    }))?;
    let multi_graph = TurnRoundFlowEngine.compile_config_to_graph(&multi)?;
    let s1 = multi.turns.first().ok_or("no s1")?;
    let pick = |off: &[&str]| {
        step_value_node(&multi_graph, s1, &agents, &|n| off.contains(&n.id.as_str()))
            .map(|n| n.id.as_str())
    };
    assert_eq!(pick(&[]), Some("m_cards_1"));
    assert_eq!(pick(&["m_cards_1"]), Some("y_cards_2"));
    assert_eq!(pick(&["m_cards_1", "y_cards_2"]), Some("z_verdict"));
    assert_eq!(pick(&["m_cards_1", "y_cards_2", "z_verdict"]), None);
    Ok(())
}

async fn run_to_end(d: &RunningDaemon, root: &Path, req: Value) -> TestResult<Session> {
    let (st, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no session id")?;
    let s = wait_until(d, root, sid, |s, _| {
        matches!(
            s.status,
            SessionStatus::Completed | SessionStatus::Failed | SessionStatus::NeedsYou
        )
        .then(|| s.clone())
    })
    .await?;
    assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);
    Ok(s)
}

#[tokio::test]
async fn a_shipped_flow_ending_a_step_in_two_agents_hands_the_next_step_and_summary_the_right_ones_value()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, cli, dir) = (root.join("ws"), root.join("claude"), root.display());
    std::fs::create_dir_all(&ws)?;
    for (name, text) in [
        ("reviewer.jsonl", "approved\nFROM-REVIEWER-AUDIT"),
        ("qa.jsonl", "approved\nFROM-QA-AUDIT"),
        ("writer.jsonl", "# Review Report\nDistilled findings."),
        (
            "cards1.jsonl",
            r#"[{"code":"K-1","title":"First","brief":"From first Cards node"}]"#,
        ),
        (
            "cards2.jsonl",
            r#"[{"code":"K-2","title":"Second","brief":"From second Cards node"}]"#,
        ),
        ("done.jsonl", "done"),
    ] {
        std::fs::write(root.join(name), claude_stream(text))?;
    }
    let script = format!(
        "#!/bin/sh\np=$(cat)\ncase \"$p\" in\n\
         *'security and architecture audit'*) printf '%s\\n' \"$p\" >> '{dir}/reviewer.log'; exec cat '{dir}/reviewer.jsonl' ;;\n\
         *'audit of edge cases'*) printf '%s\\n' \"$p\" >> '{dir}/qa.log'; exec cat '{dir}/qa.jsonl' ;;\n\
         *'Distill the audit findings'*) printf '%s\\n' \"$p\" > '{dir}/writer.prompt'; exec cat '{dir}/writer.jsonl' ;;\n\
         *MAKE_CARDS_ONE*) exec cat '{dir}/cards1.jsonl' ;;\n\
         *MAKE_CARDS_TWO*) exec cat '{dir}/cards2.jsonl' ;;\n\
         *SIDE_VERDICT_LAST_ID*) exec cat '{dir}/qa.jsonl' ;;\n\
         *) exec cat '{dir}/done.jsonl' ;;\nesac\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let cfg = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(cfg), Arc::new(FakeClaude(cli))).await?;
    let outcome = async {
        let (st, project) = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "P", "description": "", "root_path": ws}),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{project}");

        // Shipped `tpl_review_my_code`: `turn_1_audit` ends in `agent-reviewer` and `agent-qa`.
        // Both run; `agent-reviewer` (first in flow node order) feeds Summary and `turn_2_report`.
        let s = run_to_end(
            &d,
            &root,
            json!({"project_id": project["id"], "flow_id": "tpl_review_my_code", "title": "Audit",
                "brief": "Audit workspace", "yolo_enabled": true, "turns": [], "delivery_policy": "Manual"}),
        )
        .await?;
        assert!(!std::fs::read_to_string(root.join("reviewer.log"))?.is_empty());
        assert!(!std::fs::read_to_string(root.join("qa.log"))?.is_empty());
        let summary = &s.turns[0].outputs.first().ok_or("no audit output")?.summary;
        assert!(
            summary.contains("FROM-REVIEWER-AUDIT") && !summary.contains("FROM-QA-AUDIT"),
            "{summary}"
        );
        let writer_prompt = std::fs::read_to_string(root.join("writer.prompt"))?;
        assert!(
            writer_prompt.contains("FROM-REVIEWER-AUDIT")
                && !writer_prompt.contains("FROM-QA-AUDIT")
                && !writer_prompt.contains("session_id"),
            "{writer_prompt}"
        );

        // `Cards` step ending in three agents (`z_side` Verdict sorting last by id, `a_cards`
        // Cards first, `b_cards` Cards second): contract check and cards read `a_cards`, and
        // when `a_cards` is off (`disabled_node_ids`), `b_cards` gives the step's value instead.
        let ag = |id: &str, aid: &str, kind: &str, prompt: &str, y: i32| {
            json!({"node_id": id, "label": id, "agent_id": aid, "output_kind": kind,
                "overrides": {"main_prompt": prompt}, "turn_id": "s_plan", "position": {"x": 1, "y": y}})
        };
        let edge = |id: &str, to: &str| {
            json!({"id": id, "from_node": "start", "from_port": "out", "to_node": to,
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
        };
        let cards_flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_cards_kind", "name": "cards kind", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "s_plan", "order_index": 1, "title": "Plan", "description": "", "output_kind": "Cards"}],
            "inputs": [], "loops": [],
            "agents": [
                ag("z_side", "agt_starter_qa", "Verdict", "SIDE_VERDICT_LAST_ID", 0),
                ag("a_cards", "agt_starter_pm", "Cards", "MAKE_CARDS_ONE", 1),
                ag("b_cards", "agt_starter_architect", "Cards", "MAKE_CARDS_TWO", 2),
            ],
            "connections": [edge("e1", "z_side"), edge("e2", "a_cards"), edge("e3", "b_cards")],
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&cards_flow)?)?;
        let (st, body) = send(&d, Method::POST, "/api/flows", graph).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");

        let s_all = run_to_end(
            &d,
            &root,
            json!({"project_id": project["id"], "flow_id": "flw_cards_kind", "title": "Cards 1",
                "brief": "Plan", "yolo_enabled": true, "turns": [], "delivery_policy": "Manual"}),
        )
        .await?;
        assert_eq!(
            s_all.cards.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(),
            ["K-1"]
        );

        let s_off = run_to_end(
            &d,
            &root,
            json!({"project_id": project["id"], "flow_id": "flw_cards_kind", "title": "Cards 2",
                "brief": "Plan", "yolo_enabled": true, "turns": [],
                "disabled_node_ids": ["a_cards"], "delivery_policy": "Manual"}),
        )
        .await?;
        assert_eq!(
            s_off.cards.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(),
            ["K-2"]
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}
