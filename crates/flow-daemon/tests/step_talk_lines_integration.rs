#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Talk lines in a session's runs, over a fake CLI that asks through the run's tool endpoint.
//! A step's run keeps its in-step talk lines and hands cross-step peers alongside the graph as
//! answer-only peers: the checked step runs and its check runs, both its in-step question and
//! its cross-step question are answered, and a per-card run keeps one owner of two. A peer the
//! flow or the session tells what to say answers as its node: its consult gets the node's own
//! prompt words, never its agent's own task template.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    BoardColumn, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionStatus,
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

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
}

const QUESTION: &str = "Which field comes first?";

/// The fake CLI (Node): `ONE` asks `w2` and `o1` through the tool endpoint and logs both
/// outcomes in `asks.log`, `ASK_ADV` asks `adv`; a consult (its prompt holds the question) logs
/// its command line in `consults.log` and answers `BRIGHT-42` when its prompt carries the
/// advisor's rule, `FIELD-ANSWER` otherwise;
/// `CHECK` approves; `PLAN` gives card K-1 tagged `a`; an owner logs `<prompt word> <card>`.
/// `SPEC_SIZE` answers a Small spec; `MAKE_PLAN` writes `docs/plan.md` and answers three L
/// cards, two of them put off once its prompt carries the plan check's refusal.
fn fake_cli(root: &Path) -> TestResult<std::path::PathBuf> {
    let (cli, r) = (root.join("hermes"), root.display());
    let script = format!(
        r#"#!/usr/bin/env node
const fs = require('node:fs');
const p = process.argv.slice(2).join(' ');
const log = (f, t) => fs.appendFileSync('{r}/' + f, t + '\n');
async function ask(to) {{
  const body = {{ jsonrpc: '2.0', id: 1, method: 'tools/call',
    params: {{ name: 'ask_agent', arguments: {{ agent_id: to, question: '{QUESTION}' }} }} }};
  try {{
    const reply = await fetch(process.env.PROMETHEON_TOOL_URL, {{ method: 'POST',
      headers: {{ authorization: 'Bearer ' + process.env.PROMETHEON_RUN_TICKET, 'content-type': 'application/json' }},
      body: JSON.stringify(body), signal: AbortSignal.timeout(30000) }});
    const res = (await reply.json()).result ?? {{}};
    const c = res.structuredContent ?? {{}};
    return to + ' ' + (res.isError ? 'refused: ' + c.reason : 'answered: ' + c.text);
  }} catch (e) {{ return to + ' failed: ' + e; }}
}}
(async () => {{
  if (p.includes('{QUESTION}')) {{
    log('consults.log', p);
    return console.log(p.includes('ADVISOR_RULE') ? 'BRIGHT-42' : 'FIELD-ANSWER');
  }}
  if (p.includes('ASK_ADV')) {{ log('asks.log', await ask('adv')); return console.log('asked'); }}
  if (p.includes('ONE')) {{ log('asks.log', await ask('w2')); log('asks.log', await ask('o1')); return console.log('one'); }}
  if (p.includes('TWO')) return console.log('two');
  if (p.includes('CHECK')) {{ log('checks.log', 'check'); return console.log('approved'); }}
  if (p.includes('MAKE_PLAN')) {{
    const fixed = p.includes('too big for the appetite');
    fs.mkdirSync('docs', {{ recursive: true }});
    fs.writeFileSync('docs/plan.md', fixed ? 'plan 2\n' : 'plan 1\n');
    const card = (n, later) => ({{ code: 'K-' + n, title: 'C' + n, brief: 'x', size: 'L', later }});
    return console.log(JSON.stringify([card(1, false), card(2, fixed), card(3, fixed)]));
  }}
  if (p.includes('SPEC_SIZE')) return console.log('Size: Small\n# Spec');
  if (p.includes('PLAN')) return console.log('[{{"code":"K-1","title":"One","brief":"x","tags":["a"]}}]');
  const owner = p.match(/OWNER_\w+ card=\S+/);
  if (owner) log('runs.log', owner[0]);
  console.log('built');
}})();
"#
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    Ok(cli)
}

fn link(from: (&str, &str), to: (&str, &str)) -> Value {
    let id = format!("{}-{}-{}", from.0, to.0, to.1);
    json!({"id": id, "from_node": from.0, "from_port": from.1, "to_node": to.0, "to_port": to.1, "kind": "Forward", "interaction": "OutputHandoff"})
}

fn talk(id: &str, from: &str, to: &str, step: Option<&str>) -> Value {
    json!({"id": id, "from_node": from, "to_node": to, "direction": "two_way", "turn_id": step})
}

/// Boots the daemon over the fake CLI with a project of `<root>/ws` (made if missing).
async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(fake_cli(root)?));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let project = send(&d, Method::POST, "/api/projects", req).await?;
    Ok((d, project))
}

/// Saves one agent per `(node, step, prompt, kind, output file)` and gives its flow binding.
async fn add_agents(
    d: &RunningDaemon,
    nodes: &[(&str, &str, &str, &str, Option<&str>)],
) -> TestResult<Vec<Value>> {
    let mut agents = Vec::new();
    for &(node, step, prompt, kind, file) in nodes {
        let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
        let contract = match kind {
            "Verdict" | "Cards" => json!({"kind": kind.to_lowercase()}),
            _ => json!({"kind": "any"}),
        };
        let profile = json!({"project_id": null, "name": format!("Talk test {node}"), "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
            "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let body = send(d, Method::POST, "/api/agents", profile).await?;
        agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "output_kind": kind,
            "output_globs": file.into_iter().collect::<Vec<_>>(), "position": {"x": 1, "y": 0}}));
    }
    Ok(agents)
}

/// Step `talk` (writers `w1`, `w2`, checked by `chk`), step `plan` (card K-1, no gate) and
/// the per-card step `build` (router `rt`: tag `a` to `o1`, the rest to `o2`).
#[tokio::test]
async fn a_steps_run_keeps_the_talk_lines_it_can_use() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root).await?;
    let agents = add_agents(
        &d,
        &[
            ("w1", "talk", "ONE", "Text", None),
            ("w2", "talk", "TWO", "Text", None),
            ("chk", "talk", "CHECK", "Verdict", None),
            ("n_plan", "plan", "PLAN", "Cards", None),
            ("o1", "build", "OWNER_A card={{card.code}}", "Any", None),
            ("o2", "build", "OWNER_B card={{card.code}}", "Any", None),
        ],
    )
    .await?;
    let routes = json!([{"id": "r_a", "when": "tag == 'a'", "is_default": false}, {"id": "rest", "is_default": true}]);
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_talk", "name": "talk", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "talk", "order_index": 1, "title": "talk", "description": "", "output_kind": "Text", "check_by": "chk"},
            {"id": "plan", "order_index": 2, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 3, "title": "build", "description": "", "step_mode": "per_card_loop"}],
        "routers": [{"node_id": "rt", "label": "rt", "turn_id": "build", "position": {"x": 2, "y": 0}, "routes": routes}],
        "agents": agents, "inputs": [], "loops": [], "code_nodes": [],
        "connections": [link(("start", "out"), ("w1", "prompt")), link(("w1", "text"), ("w2", "prompt")),
            link(("w2", "text"), ("chk", "prompt")), link(("w2", "text"), ("n_plan", "prompt")),
            link(("n_plan", "text"), ("rt", "in")), link(("rt", "r_a"), ("o1", "feedback")),
            link(("rt", "rest"), ("o2", "feedback"))],
        "talk_lines": [talk("t_in", "w1", "w2", Some("talk")), talk("t_cross", "w1", "o1", None),
            talk("t_owners", "o1", "o2", Some("build"))],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_talk", "title": "t", "brief": "Goal", "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    let mut last = None;
    for _ in 0..400 {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
        let done = s.cards.len() == 1 && s.cards.iter().all(|c| c.column == BoardColumn::Done);
        if done || s.status == SessionStatus::Failed {
            break;
        }
        last = Some(format!("{:?} {:?}", s.status, s.turns));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let uri = format!("/api/conversations?session_id={sid}");
    let talks = send(&d, Method::GET, &uri, Value::Null).await?.to_string();
    d.shutdown().await;
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
    assert_eq!(
        read("runs.log"),
        "OWNER_A card=K-1\n",
        "K-1 never ran with its owner alone: {last:?}"
    );
    assert_eq!(read("checks.log"), "check\n");
    // Both the in-step peer and the cross-step answer-only peer answer and are recorded.
    assert_eq!(
        read("asks.log"),
        "w2 answered: FIELD-ANSWER\no1 answered: FIELD-ANSWER\n"
    );
    assert!(
        talks.contains(QUESTION) && talks.contains("FIELD-ANSWER"),
        "{talks}"
    );
    Ok(())
}

/// The advisor agent's own task template: work to do, which a consult of it is never told.
const ADVISOR_TASK: &str = "ADVISOR_TASK: implement this card and commit it.";
/// What the flow or the session tells the advisor node to answer.
const ADVISOR_RULE: &str = "ADVISOR_RULE: when the writer asks, answer exactly BRIGHT-42.";

/// What came of the writer's consult of the advisor: what the writer heard (`asks.log`), the
/// consult's record and the prompt its CLI got (`consults.log`).
struct Advice {
    asks: String,
    consult: Value,
    sent: String,
}

/// Runs a session where the writer `w1` asks the advisor `adv` (agent prompt [`ADVISOR_TASK`])
/// along a talk line, with `node_prompt` as the main prompt the advisor's flow node sets and
/// `session_changes` as the session's change for it.
async fn consult_the_advisor(
    node_prompt: Option<&str>,
    session_changes: Value,
) -> TestResult<Advice> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root).await?;
    let mut agents = add_agents(
        &d,
        &[
            ("w1", "talk", "ASK_ADV", "Text", None),
            ("adv", "talk", ADVISOR_TASK, "Text", None),
        ],
    )
    .await?;
    if let (Some(adv), Some(prompt)) = (agents.get_mut(1), node_prompt) {
        adv["overrides"] = json!({"main_prompt": prompt});
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_advice", "name": "advice", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "talk", "order_index": 1, "title": "talk", "description": "", "output_kind": "Text"}],
        "agents": agents, "inputs": [], "loops": [], "code_nodes": [],
        "connections": [link(("start", "out"), ("w1", "prompt")), link(("start", "out"), ("adv", "prompt"))],
        "talk_lines": [talk("t_adv", "w1", "adv", Some("talk"))],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_advice", "title": "a", "brief": "BRIEF-TEXT",
        "yolo_enabled": false, "turns": [], "max_rounds": 1,
        "node_overrides": [{"node_id": "adv", "changes": session_changes}]});
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    let mut consult = None;
    for _ in 0..400 {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
        let uri = format!("/api/sessions/{sid}/invocations");
        let invocations = send(&d, Method::GET, &uri, Value::Null).await?;
        consult = (invocations.as_array().into_iter().flatten())
            .find(|i| i["kind"] == "consult")
            .cloned();
        if (consult.is_some() && s.status == SessionStatus::Completed)
            || s.status == SessionStatus::Failed
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
    let consult = consult.ok_or("the advisor was never consulted")?;
    assert_eq!(consult["node_id"], "adv");
    Ok(Advice {
        asks: read("asks.log"),
        consult,
        sent: read("consults.log"),
    })
}

/// Checks that the consult's record holds the advisor node's own words and then the question,
/// and that its CLI got the words, never the brief or the agent's own task.
fn assert_told_the_rule(advice: &Advice) {
    assert_eq!(advice.asks, "adv answered: BRIGHT-42\n");
    let main = &advice.consult["prompt"]["main_parts"];
    assert_eq!(main[0]["origin"], "MainTemplate", "{main}");
    assert_eq!(main[0]["content"], ADVISOR_RULE, "{main}");
    assert_eq!(main[1]["origin"], "PeerQuestion", "{main}");
    let question = main[1]["content"].as_str().unwrap_or_default();
    assert!(
        question.ends_with(&format!("Question: {QUESTION}")),
        "{question}"
    );
    assert!(!main.to_string().contains("BRIEF-TEXT"), "{main}");
    let sent = &advice.sent;
    assert!(
        sent.contains(ADVISOR_RULE) && !sent.contains(ADVISOR_TASK),
        "{sent}"
    );
}

/// Night-20261230 #39: the advisor's flow node tells it what to answer (its own agent's prompt
/// does not), and the session's change for the node moves it to another model. The writer's
/// consult of it gets the node's own words, without the brief its work run is handed, and on
/// the session's model; the writer gets the answer they lead to.
#[tokio::test]
async fn a_consulted_peer_answers_as_its_node_in_the_flow() -> TestResult {
    let node_prompt = format!("{ADVISOR_RULE}\n\n{{{{brief}}}}");
    let advice = consult_the_advisor(Some(&node_prompt), json!({"model": "hermes-fast"})).await?;
    assert_told_the_rule(&advice);
    assert!(
        advice.sent.contains("--model hermes-fast"),
        "{}",
        advice.sent
    );
    Ok(())
}

/// A main prompt only the session gives the advisor node is its own words too.
#[tokio::test]
async fn a_consult_is_told_the_prompt_the_session_gave_its_node() -> TestResult {
    let advice = consult_the_advisor(None, json!({"main_prompt": ADVISOR_RULE})).await?;
    assert_told_the_rule(&advice);
    Ok(())
}

/// A node that keeps its agent's own task template (a shipped developer's "Implement this
/// card…") is consulted without it: that is work, and its system prompt carries its role. The
/// consult gets the question alone, and its record no template part.
#[tokio::test]
async fn a_consult_is_never_told_the_agents_own_task() -> TestResult {
    let advice = consult_the_advisor(None, json!({"model": "hermes-fast"})).await?;
    assert_eq!(advice.asks, "adv answered: FIELD-ANSWER\n");
    let main = &advice.consult["prompt"]["main_parts"];
    let origins: Vec<&Value> = (main.as_array().into_iter().flatten())
        .map(|p| &p["origin"])
        .collect();
    assert_eq!(origins, [&json!("PeerQuestion")], "{main}");
    let question = main[0]["content"].as_str().unwrap_or_default();
    assert!(question.contains("change nothing"), "{question}");
    assert!(!advice.sent.contains(ADVISOR_TASK), "{}", advice.sent);
    assert!(advice.sent.contains(QUESTION), "{}", advice.sent);
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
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
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// In a Git workspace the plan check refuses the first plan, whose node (handed the spec step's
/// workspace) committed its captured file; the repair starts from the session branch, so the
/// repaired plan and its file go on it, and the selection gate opens.
#[tokio::test]
async fn a_repaired_plan_goes_on_the_session_branch() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "base"])?;
    let base = git(&ws, &["rev-parse", "HEAD"])?;
    let (d, project) = boot(&root).await?;
    let agents = add_agents(
        &d,
        &[
            ("n_spec", "spec", "SPEC_SIZE", "Text", None),
            ("n_plan", "plan", "MAKE_PLAN", "Cards", Some("docs/plan.md")),
            ("n_build", "build", "BUILD", "Any", None),
        ],
    )
    .await?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_plan", "name": "plan", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text"},
            {"id": "plan", "order_index": 2, "title": "plan", "description": "", "output_kind": "Cards", "gate": {"kind": "select_items"}},
            {"id": "build", "order_index": 3, "title": "build", "description": "", "step_mode": "per_card_loop"}],
        "agents": agents, "inputs": [], "loops": [],
        "connections": [link(("start", "out"), ("n_spec", "prompt")), link(("n_spec", "text"), ("n_plan", "prompt")),
            link(("n_spec", "workspace"), ("n_plan", "workspace")),
            link(("n_plan", "text"), ("n_build", "prompt"))],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_plan", "title": "p", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    let mut gate = None;
    for _ in 0..400 {
        let items = send(&d, Method::GET, "/api/attention", Value::Null).await?;
        let open = (items["items"].as_array().into_iter().flatten())
            .any(|i| i["session_id"] == json!(sid) && i["gate"]["kind"] == "select_items");
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
        if open || s.status == SessionStatus::Failed {
            gate = Some((open, s));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let (open, s) = gate.ok_or("the session never reached the gate")?;
    let activity: Vec<&str> = (s.turns.iter().flat_map(|t| &t.activity))
        .map(|a| a.text.as_str())
        .collect();
    assert!(open, "{:?} {activity:?}", s.status);
    let later: Vec<&str> = (s.cards.iter().filter(|c| c.later == Some(true)))
        .map(|c| c.code.as_str())
        .collect();
    assert_eq!(later, ["K-2", "K-3"]);
    let branch = git(
        &ws,
        &[
            "branch",
            "--list",
            "--format=%(refname:short)",
            "prometheon/session-*",
        ],
    )?;
    let plan = git(&ws, &["show", &format!("{branch}:docs/plan.md")])?;
    assert_eq!(plan, "plan 2");
    // The first answer stays in the branch's history, under the repaired one.
    let touched = git(&ws, &["log", "--format=%H", &branch, "--", "docs/plan.md"])?;
    let touched: Vec<&str> = touched.lines().collect();
    let newest = *touched.first().ok_or("no commit touched the plan file")?;
    let oldest = *touched.last().ok_or("no commit touched the plan file")?;
    assert_ne!(newest, oldest, "{touched:?}");
    let first = git(&ws, &["show", &format!("{oldest}:docs/plan.md")])?;
    assert_eq!(first, "plan 1");
    git(&ws, &["merge-base", "--is-ancestor", oldest, newest])?;
    // The person's own branch and folder are as they were.
    assert_eq!(git(&ws, &["rev-parse", "main"])?, base);
    assert_eq!(git(&ws, &["status", "--porcelain"])?, "");
    assert!(!ws.join("docs/plan.md").exists());
    Ok(())
}
