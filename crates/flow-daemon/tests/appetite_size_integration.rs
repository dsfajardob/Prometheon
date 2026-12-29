#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Sizing a plan while it is made (SIZE-02), over a fake Hermes CLI that logs its prompts: an
//! Auto session takes the size the spec's first line names (Medium without one), a plan past
//! the appetite is refused once and its excess cards end up later, and a new card on a board
//! that already holds cards must name its size (a card a person makes is M).

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AppetiteChoice, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            version: Some("1.0.0-fake".to_owned()),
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

const L_CARDS: &str = r#"[{"code":"K-1","title":"One","brief":"x","size":"L"},{"code":"K-2","title":"Two","brief":"x","size":"L"},{"code":"K-3","title":"Three","brief":"x","size":"L"}]"#;

/// Starts a daemon over `<root>/ws` whose fake Hermes logs each prompt in `prompts.log` and
/// answers from the files in `answers` (`<marker>` or, for a repair, `<marker>.fix`); saves a
/// flow of `steps` (`(step, marker, extra)`, one agent each, chained) and launches a session.
async fn launch(
    root: &Path,
    steps: &[(&str, &str, Value)],
    answers: &[(&str, &str)],
) -> TestResult<(RunningDaemon, String)> {
    let (ws, cli, dir) = (root.join("ws"), root.join("hermes"), root.display());
    std::fs::create_dir_all(&ws)?;
    for (name, text) in answers {
        std::fs::write(root.join(name), text)?;
    }
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n====\\n' \"$*\" >> '{dir}/prompts.log'\n\
         case \"$*\" in *WRITE_FILE*) mkdir -p docs; printf 'Size: Large\\n# Spec\\n' > docs/spec.md\n\
         echo 'The specification is in the file.'; exit 0 ;; esac\n\
         for m in WRITE_SPEC MAKE_CARDS MORE_CARDS; do case \"$*\" in *$m*)\n\
         case \"$*\" in *'Fix your last output'*) [ -f '{dir}/'$m.fix ] && exec cat '{dir}/'$m.fix ;; esac\n\
         exec cat '{dir}/'$m ;; esac; done\necho built\n"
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
    let (mut turns, mut agents, mut connections, mut from) =
        (vec![], vec![], vec![], "start".to_owned());
    for (i, (step, marker, extra)) in steps.iter().enumerate() {
        let mut turn = json!({"id": step, "order_index": i + 1, "title": step, "description": ""});
        if let (Some(t), Some(e)) = (turn.as_object_mut(), extra.as_object()) {
            t.extend(e.clone());
        }
        // `output_globs` and `output_contract` in `extra` belong to the step's agent.
        let globs = (turn.as_object_mut()).and_then(|t| t.remove("output_globs"));
        let contract = (turn.as_object_mut()).and_then(|t| t.remove("output_contract"));
        turns.push(turn);
        let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": format!("Size {step}"), "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": marker, "tools": tools},
            "output_contract": contract.unwrap_or(json!({"kind": "any"})), "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let (status, body) = send(&d, Method::POST, "/api/agents", profile).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let node = format!("n_{step}");
        agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "output_globs": globs.unwrap_or(json!([])), "position": {"x": i + 1, "y": 0}}));
        let port = if from == "start" { "out" } else { "text" };
        connections.push(json!({"id": format!("{from}-{node}"), "from_node": from, "from_port": port, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = node;
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_size", "name": "size", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "agents": agents, "inputs": [], "loops": [], "connections": connections,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let req = json!({"project_id": project["id"], "flow_id": "flw_size", "title": "s", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok((d, body["id"].as_str().ok_or("no id")?.to_owned()))
}

/// The session once its select-cards gate is open.
async fn at_select_gate(d: &RunningDaemon, sid: &str) -> TestResult<Session> {
    for _ in 0..600 {
        let (_, items) = send(d, Method::GET, "/api/attention", Value::Null).await?;
        let open = (items["items"].as_array().into_iter().flatten())
            .any(|i| i["session_id"] == json!(sid) && i["gate"]["kind"] == "select_items");
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        if open {
            return Ok(serde_json::from_value(body)?);
        }
        if body["status"] == "Failed" {
            return Err(format!("the session failed: {body}").into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("no select-cards gate opened".into())
}

fn spec_flow() -> [(&'static str, &'static str, Value); 3] {
    [
        ("spec", "WRITE_SPEC", json!({"output_kind": "Text"})),
        (
            "plan",
            "MAKE_CARDS",
            json!({"output_kind": "Cards", "gate": {"kind": "select_items"}}),
        ),
        ("build", "BUILD", json!({"step_mode": "per_card_loop"})),
    ]
}

#[tokio::test]
async fn auto_takes_the_spec_size_and_a_plan_past_it_is_refused_once() -> TestResult {
    let marked = r#"[{"code":"K-1","title":"One","brief":"x","size":"L"},{"code":"K-2","title":"Two","brief":"x","size":"L","later":true},{"code":"K-3","title":"Three","brief":"x","size":"L","later":true}]"#;
    // (spec text, the repair's answer, size held to, cards later, a repair asked, the note)
    let cases = [
        (
            "Size: Small\n# Spec",
            Some(marked),
            AppetiteChoice::Small,
            ["K-2", "K-3"].as_slice(),
            true,
            false,
        ),
        (
            "Size: Small\n# Spec",
            None,
            AppetiteChoice::Small,
            ["K-2", "K-3"].as_slice(),
            true,
            true,
        ),
        (
            "# Spec",
            None,
            AppetiteChoice::Medium,
            [].as_slice(),
            false,
            false,
        ),
    ];
    for (spec, fix, held, later, repaired, noted) in cases {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let mut answers = vec![("WRITE_SPEC", spec), ("MAKE_CARDS", L_CARDS)];
        answers.extend(fix.map(|f| ("MAKE_CARDS.fix", f)));
        let (d, sid) = launch(&root, &spec_flow(), &answers).await?;
        let s = at_select_gate(&d, &sid).await?;
        d.shutdown().await;
        assert_eq!(s.resolved_appetite, Some(held), "{spec}");
        let got: Vec<&str> = (s.cards.iter())
            .filter(|c| c.later == Some(true))
            .map(|c| c.code.as_str())
            .collect();
        assert_eq!(
            (got.as_slice(), s.cards.len()),
            (later, 3),
            "{spec} {fix:?}"
        );
        let prompts = std::fs::read_to_string(root.join("prompts.log"))?;
        let spec_prompt = prompts
            .split("====")
            .find(|p| p.contains("WRITE_SPEC"))
            .unwrap_or_default();
        assert!(
            spec_prompt.contains("Start your answer with one line `Size: Small`"),
            "{spec_prompt}"
        );
        let plan_prompt = prompts
            .split("====")
            .find(|p| p.contains("MAKE_CARDS"))
            .unwrap_or_default();
        let want = format!("appetite is {held:?}: about");
        assert!(
            plan_prompt.contains(&want) && plan_prompt.contains("an L card 8-20"),
            "{plan_prompt}"
        );
        let refusal = "too big for the appetite: its cards take about 42 minutes and at most 22.5 minutes fit";
        assert_eq!(
            prompts.contains(refusal) && prompts.contains("hand it in again: K-2, K-3."),
            repaired,
            "{prompts}"
        );
        let activity =
            s.turns
                .iter()
                .flat_map(|t| &t.activity)
                .fold(String::new(), |mut out, a| {
                    use std::fmt::Write as _;
                    let _ = write!(out, "{a:?}");
                    out
                });
        assert_eq!(
            activity.contains("Cards K-2, K-3 did not fit the appetite"),
            noted,
            "{activity}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_follow_up_card_must_name_its_size_and_a_persons_card_is_m() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let steps = [
        ("plan", "MAKE_CARDS", json!({"output_kind": "Cards"})),
        (
            "more",
            "MORE_CARDS",
            json!({"output_kind": "Cards", "gate": {"kind": "select_items"}}),
        ),
        ("build", "BUILD", json!({"step_mode": "per_card_loop"})),
    ];
    let answers = [
        (
            "MAKE_CARDS",
            r#"[{"code":"K-1","title":"One","brief":"x"}]"#,
        ),
        (
            "MORE_CARDS",
            r#"[{"code":"K-2","title":"Two","brief":"y"}]"#,
        ),
        (
            "MORE_CARDS.fix",
            r#"[{"code":"K-2","title":"Two","brief":"y","size":"S"}]"#,
        ),
    ];
    let (d, sid) = launch(&root, &steps, &answers).await?;
    let s = at_select_gate(&d, &sid).await?;
    let sizes: Vec<_> = s
        .cards
        .iter()
        .map(|c| (c.code.as_str(), format!("{:?}", c.size)))
        .collect();
    // A first plan on an empty board may leave the size out (M); the follow-up card may not.
    assert_eq!(sizes, [("K-1", "M".to_owned()), ("K-2", "S".to_owned())]);
    let prompts = std::fs::read_to_string(root.join("prompts.log"))?;
    assert!(
        prompts.contains(
            "each new card must name its size (\"size\": \"S\", \"M\" or \"L\"); these do not: K-2."
        ),
        "{prompts}"
    );
    assert_eq!(s.resolved_appetite, Some(AppetiteChoice::Medium));
    let card =
        json!({"title": "T", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    let (status, body) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        card,
    )
    .await?;
    d.shutdown().await;
    assert_eq!(
        (status, &body["cards"][2]["size"]),
        (StatusCode::CREATED, &json!("M")),
        "{body}"
    );
    Ok(())
}

/// A spec agent that writes the specification to a file and answers with a short note: the
/// size is read from the one file its node's `output_globs` match.
#[tokio::test]
async fn auto_reads_the_size_from_the_spec_file_when_the_answer_names_none() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [_, plan, build] = spec_flow();
    let spec = (
        "spec",
        "WRITE_FILE",
        json!({"output_kind": "Text", "output_globs": ["docs/*.md"]}),
    );
    let (d, sid) = launch(&root, &[spec, plan, build], &[("MAKE_CARDS", L_CARDS)]).await?;
    let s = at_select_gate(&d, &sid).await;
    d.shutdown().await;
    let s = s?;
    let spec_file = std::fs::read_to_string(root.join("ws/docs/spec.md"))?;
    assert!(spec_file.starts_with("Size: Large"), "{spec_file}");
    assert_eq!(s.resolved_appetite, Some(AppetiteChoice::Large));
    Ok(())
}

/// In a Git repository the spec step works on its branch: the declared specification an
/// earlier session committed with `Size: Small` decides only when the step rewrote it.
#[tokio::test]
async fn in_a_repository_only_a_spec_file_the_step_rewrote_names_the_size() -> TestResult {
    // (the spec agent's marker, the size held to)
    let cases = [
        ("WRITE_SPEC", AppetiteChoice::Medium),
        ("WRITE_FILE", AppetiteChoice::Large),
    ];
    for (marker, held) in cases {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = root.join("ws");
        std::fs::create_dir_all(ws.join("docs"))?;
        std::fs::write(ws.join("docs/spec.md"), "Size: Small\n# An old spec\n")?;
        let git_config = support::test_git_config().ok_or("no git config")?;
        for args in [
            &["init", "-q"][..],
            &["add", "-A"],
            &["commit", "-q", "-m", "old"],
        ] {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&ws)
                .env("GIT_CONFIG_GLOBAL", &git_config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(std::process::Stdio::null())
                .output()?;
            assert!(out.status.success(), "git {args:?}: {out:?}");
        }
        let [_, plan, build] = spec_flow();
        let contract = json!({"kind": "text", "expected_files": ["docs/spec.md"]});
        let extra = json!({"output_kind": "Text", "output_contract": contract});
        let answers = [("WRITE_SPEC", "# Spec"), ("MAKE_CARDS", L_CARDS)];
        let (d, sid) = launch(&root, &[("spec", marker, extra), plan, build], &answers).await?;
        let s = at_select_gate(&d, &sid).await;
        d.shutdown().await;
        assert_eq!(s?.resolved_appetite, Some(held), "{marker}");
    }
    Ok(())
}

/// A card the plan put off stays put off when a later cards step sends it with `later: false`.
#[tokio::test]
async fn a_card_put_off_stays_put_off_when_sent_again_with_later_false() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let steps = [
        ("plan", "MAKE_CARDS", json!({"output_kind": "Cards"})),
        (
            "more",
            "MORE_CARDS",
            json!({"output_kind": "Cards", "gate": {"kind": "select_items"}}),
        ),
        ("build", "BUILD", json!({"step_mode": "per_card_loop"})),
    ];
    let answers = [
        (
            "MAKE_CARDS",
            r#"[{"code":"K-1","title":"One","brief":"x"},{"code":"K-2","title":"Two","brief":"x","later":true}]"#,
        ),
        (
            "MORE_CARDS",
            r#"[{"code":"K-2","title":"Two","brief":"y","size":"S","later":false}]"#,
        ),
    ];
    let (d, sid) = launch(&root, &steps, &answers).await?;
    let s = at_select_gate(&d, &sid).await;
    d.shutdown().await;
    let s = s?;
    let k2 = s.cards.iter().find(|c| c.code == "K-2").ok_or("no K-2")?;
    assert_eq!((k2.brief.as_str(), k2.later), ("y", Some(true)));
    Ok(())
}
