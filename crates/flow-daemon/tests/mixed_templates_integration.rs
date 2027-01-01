#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The two shipped mixed templates (MIXED-05). "Research, then build" puts a Research step
//! before the Standard product team and "Build, then release notes" a Release notes step after
//! each of its rounds. Both keep the team's four steps as `tpl_software_factory.json` has them
//! (a test fails on any drift) and compile in Rust to their golden files. Then each runs as a
//! session for two rounds over fake CLIs, never real ones: `tests/fixtures/fake-standard-team.mjs`
//! plays the team and `tests/fixtures/fake-mixed-team.mjs` the marked step. Two cards are
//! written; the person approves each at its gate but sends B to the next round once, so the team
//! builds again in round 2.

mod support;

use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, Session, SessionId, SessionStatus,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const RESEARCH: &str = "tpl_research_then_build";
const NOTES: &str = "tpl_build_then_release_notes";

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn read(path: &str) -> TestResult<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(repo(path))?)?)
}

fn flow(id: &str) -> TestResult<Value> {
    read(&format!("definitions/flows/{id}.json"))
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// The team's part of a flow: its unmarked steps (without their number, in order and title),
/// the agents, loops and routers of those steps without their place on the canvas, and the
/// connections and talk lines between those nodes.
fn team(flow: &Value) -> Value {
    let steps: Vec<Value> = (list(&flow["turns"]).filter(|t| t["segment"].is_null()))
        .map(|t| {
            let mut t = t.clone();
            let title = t["title"].as_str().unwrap_or_default();
            t["title"] = json!(title.trim_start_matches(|c: char| c.is_ascii_digit()));
            t["order_index"] = Value::Null;
            t
        })
        .collect();
    let in_team = |n: &&Value| steps.iter().any(|s| s["id"] == n["turn_id"]);
    let nodes = |key: &str| -> Vec<Value> {
        (list(&flow[key]).filter(in_team))
            .map(|n| {
                let mut n = n.clone();
                n["position"] = Value::Null;
                n
            })
            .collect()
    };
    let (agents, loops, routers) = (nodes("agents"), nodes("loops"), nodes("routers"));
    let ids: Vec<&Value> = [&agents, &loops, &routers]
        .into_iter()
        .flatten()
        .map(|n| &n["node_id"])
        .collect();
    let between = |key: &str, from: &str, to: &str| -> Vec<Value> {
        (list(&flow[key]).filter(|c| ids.contains(&&c[from]) && ids.contains(&&c[to])))
            .cloned()
            .collect()
    };
    json!({"steps": steps, "agents": agents, "loops": loops, "routers": routers,
        "connections": between("connections", "from_node", "to_node"),
        "talk_lines": between("talk_lines", "from_node", "to_node")})
}

/// A compiled flow as `packages/domain/src/testing/compiledFlowGolden.ts` reduces it.
fn golden(flow: &Value) -> TestResult<Value> {
    let config: FlowConfigFile = serde_json::from_value(flow.clone())?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    let mut nodes: Vec<Value> = list(&graph["nodes"])
        .map(|n| {
            let (tag, body) = (n["kind"].as_object().and_then(|k| k.iter().next()))
                .map_or(("", &Value::Null), |(t, b)| (t.as_str(), b));
            let agent = matches!(tag, "Agent" | "Harness");
            let agent_id = (body["agent_id"].as_str().map(str::trim)).filter(|id| agent && !id.is_empty());
            let meta = &n["ui_meta"];
            let mut members: Vec<&str> = list(&meta["loop_member_ids"]).filter_map(Value::as_str).collect();
            members.sort_unstable();
            let kind = if agent { "Agent" } else { tag };
            let output = if tag == "Agent" { body["required_output"].clone() } else { Value::Null };
            json!({"id": n["id"], "kind": kind, "agent_id": agent_id, "required_output": output,
                "step_id": meta["turn_id"], "parent_loop_id": meta["parent_loop_id"], "loop_member_ids": members})
        })
        .collect();
    nodes.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let keys = [
        "source_node",
        "source_port",
        "target_node",
        "target_port",
        "kind",
    ];
    let mut edges: Vec<Vec<String>> = list(&graph["edges"])
        .map(|e| {
            let mut row: Vec<String> = keys
                .iter()
                .map(|k| e[*k].as_str().unwrap_or_default().to_owned())
                .collect();
            row.push(
                e["interaction"]
                    .as_str()
                    .unwrap_or("OutputHandoff")
                    .to_owned(),
            );
            row
        })
        .collect();
    edges.sort();
    let edges: Vec<Value> = (edges.into_iter())
        .map(|row| {
            let names = keys.iter().copied().chain(["interaction"]);
            Value::Object(
                names
                    .map(str::to_owned)
                    .zip(row.into_iter().map(Value::from))
                    .collect(),
            )
        })
        .collect();
    let steps: Vec<&Value> = list(&graph["ui_meta"]["turns"]).map(|t| &t["id"]).collect();
    Ok(json!({"flow_id": graph["id"], "step_ids": steps, "nodes": nodes, "edges": edges}))
}

#[test]
fn both_templates_keep_the_standard_team_mark_one_step_and_match_their_golden_files() -> TestResult
{
    let want = team(&flow("tpl_software_factory")?);
    let research = flow(RESEARCH)?;
    for id in [RESEARCH, NOTES] {
        assert_eq!(
            team(&flow(id)?),
            want,
            "{id} drifted from the Standard product team"
        );
        let golden_file = read(&format!("tests/fixtures/compiled-flows/{id}.json"))?;
        assert_eq!(
            golden(&flow(id)?)?,
            golden_file,
            "{id}: run node scripts/export-compiled-flows.mjs"
        );
    }
    // Each drift of the team's part is seen.
    type Drift = (&'static str, fn(&mut Value));
    let drifts: [Drift; 5] = [
        ("a step", |f| f["turns"][3]["max_parallel_cards"] = json!(3)),
        ("an agent", |f| {
            f["agents"][6]["agent_id"] = json!("agt_starter_reviewer");
        }),
        ("a loop", |f| {
            f["loops"][0]["policy"]["max_iterations"] = json!(5);
        }),
        ("a router", |f| {
            f["routers"][0]["routes"][1]["when"] = json!("tag == 'web'");
        }),
        ("an inner connection", |f| {
            if let Some(c) = f["connections"].as_array_mut() {
                c.retain(|c| c["id"] != "edge-sf-qa-loopback");
            }
        }),
    ];
    for (what, drift) in drifts {
        let mut copy = research.clone();
        drift(&mut copy);
        assert_ne!(team(&copy), want, "{what} drifted unseen");
    }
    // The marked step of each: where it stands, its agent and file, and what it hands on.
    let marked = [
        (
            RESEARCH,
            "turn_0_research",
            "before",
            Value::Null,
            "agt_starter_researcher",
            "docs/research.md",
            vec![
                ("agent-pm-spec", "OutputHandoff"),
                ("agent-pm", "OutputHandoff"),
            ],
        ),
        (
            NOTES,
            "turn_6_release_notes",
            "after",
            json!("each_round"),
            "agt_starter_writer",
            "docs/release-notes.md",
            vec![("agent-writer", "NextRound")],
        ),
    ];
    for (id, step, segment, cadence, agent_id, file, hands) in marked {
        let f = flow(id)?;
        let s = list(&f["turns"])
            .find(|t| t["id"] == step)
            .ok_or("no marked step")?;
        assert_eq!(
            (&s["segment"], &s["after_cadence"]),
            (&json!(segment), &cadence),
            "{id}"
        );
        let a = list(&f["agents"])
            .find(|a| a["turn_id"] == step)
            .ok_or("no agent")?;
        assert_eq!(
            (&a["agent_id"], &a["output_globs"]),
            (&json!(agent_id), &json!([file])),
            "{id}"
        );
        let handed: Vec<(&str, &str)> = (list(&f["connections"]))
            .filter(|c| c["from_node"] == a["node_id"] && c["from_port"] == "text")
            .filter_map(|c| Some((c["to_node"].as_str()?, c["interaction"].as_str()?)))
            .collect();
        assert_eq!(handed, hands, "{id}");
    }
    Ok(())
}

struct FakeTeam(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |(id, binary): (&str, &str)| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.join(binary)),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        [("ClaudeCode", "claude"), ("Codex", "codex")]
            .into_iter()
            .map(found)
            .collect()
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
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn git(ws: &Path, args: &[&str]) -> TestResult {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(ws)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?}: {out:?}").into())
    }
}

/// Decides the open card gates of session `sid` as the person would: B is sent to the next round
/// once, in round 1; every other card is approved. A gate already decided answers 409 and is
/// read again on the next poll.
async fn decide_card_gates(
    d: &RunningDaemon,
    sid: &str,
    s: &Session,
    sent_back: &mut bool,
) -> TestResult {
    let (_, items) = send(d, Method::GET, "/api/attention", Value::Null).await?;
    let gates = (items["items"].as_array().into_iter().flatten())
        .filter(|i| i["session_id"] == sid && i["gate"]["kind"] == "approve_card")
        .map(|i| &i["gate"]);
    for gate in gates {
        let card = (s.cards.iter()).find(|c| gate["card_id"] == c.id.as_str());
        if let Some(b) = card.filter(|c| c.code == "B" && s.current_round == 1 && !*sent_back) {
            let id = &b.id;
            send(
                d,
                Method::POST,
                &format!("/api/sessions/{sid}/cards/{id}/return"),
                json!({}),
            )
            .await?;
            *sent_back = true;
        } else {
            let gate_id = gate["gate_id"].as_str().unwrap_or_default();
            let approve =
                json!({"expected_version": gate["version"], "decision": {"decision": "approve"}});
            send(
                d,
                Method::POST,
                &format!("/api/sessions/{sid}/gates/{gate_id}/decide"),
                approve,
            )
            .await?;
        }
    }
    Ok(())
}

/// What a session of a template did: the session as its driver left it, the marked step's calls
/// (`{role, round, prompt}`, by the fake of the marked step) and the team's prompts by round.
struct Ran {
    session: Session,
    calls: Vec<Value>,
    team: Vec<(u64, String)>,
}

/// Runs `template` in a temp Git repository on `main` with two cards the person wrote, A and B,
/// for at most two rounds: every gate resolves by itself except a card's, which the person
/// approves, once sending B to the next round instead. The agent of its marked step, `agent`, is the user's copy of the shipped one
/// (a user file wins by id) on the fake CLI, played by the fake mixed team as `role`.
async fn run(template: &str, agent: &str, role: &str) -> TestResult<Ran> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws, prompts, log) = (
        root.join("bin"),
        root.join("ws"),
        root.join("prompts"),
        root.join("calls.jsonl"),
    );
    for dir in [&bin, &ws, &prompts] {
        std::fs::create_dir_all(dir)?;
    }
    let fixture = |name: &str| std::fs::canonicalize(repo("tests/fixtures").join(name));
    // A call of the marked step names its role in the system prompt; every other call keeps its
    // run key and its prompt (on stdin) in a file of its own.
    let shim = format!(
        "#!/bin/sh\ncase \"$*\" in *MIXED_ROLE*) exec node '{}' \"$@\";; esac\nf='{}'/$$\n\
         printf '%s\\n' \"$PROMETHEON_RUN_KEY\" > \"$f\"\ntee -a \"$f\" | node '{}' \"$@\"\n",
        fixture("fake-mixed-team.mjs")?.display(),
        prompts.display(),
        fixture("fake-standard-team.mjs")?.display(),
    );
    for binary in ["claude", "codex"] {
        std::fs::write(bin.join(binary), &shim)?;
        std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
    }
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Notes\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-q", "-m", "init"])?;
    let mut copy = read(&format!("definitions/agents/{agent}.json"))?;
    copy["harness_class"] = json!("ClaudeCodeHarness");
    copy["provider"] = json!("ClaudeCode");
    copy["model"] = json!("claude-sonnet-4-6");
    copy["system_prompt"] = json!(format!("MIXED_ROLE {role} LOG_CALLS {}", log.display()));
    std::fs::create_dir_all(root.join("data/agents"))?;
    std::fs::write(
        root.join(format!("data/agents/{agent}.json")),
        copy.to_string(),
    )?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeTeam(bin))).await?;
    let req = json!({"name": "Notes", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
    let yolo = json!({"auto_resolve_gates": ["approve_output", "select_items", "approve_fix",
        "confirm_delivery", "limit_decision", "pre_turn_wait_for_me", "node_human_review"],
        "auto_answer_questions": true});
    let req = json!({"project_id": project["id"], "flow_id": template, "title": "Notes",
        "brief": "Notes.", "yolo_enabled": true, "yolo": yolo, "turns": [],
        "max_rounds": 2, "cards_by": "user", "delivery_policy": "AfterEachCard"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{template}: {body}");
    let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
    for code in ["A", "B"] {
        let card = json!({"code": code, "title": format!("Card {code}"), "brief": "Build it.",
            "acceptance_criteria": "It works.", "column": "Backlog", "tags": ["backend"],
            "depends_on_codes": []});
        let uri = format!("/api/sessions/{sid}/cards");
        let (status, body) = send(&d, Method::POST, &uri, card).await?;
        assert_eq!(status, StatusCode::CREATED, "{template}: {body}");
    }
    // The session once it ended and its driver is gone (at most 240 s), the person deciding the
    // card gates on the way: read before it, the driving flag says the session read after it
    // holds the driver's last write.
    let (mut session, mut sent_back) = (None, false);
    for _ in 0..12_000 {
        let driving = d
            .state()
            .session_drivers
            .driving(&SessionId::new(sid.as_str()));
        let s: Session = serde_json::from_value(
            send(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
            )
            .await?
            .1,
        )?;
        let ended = matches!(
            s.status,
            SessionStatus::Completed
                | SessionStatus::Failed
                | SessionStatus::Stopped
                | SessionStatus::StoppedAtLimit
        );
        if !driving && ended {
            session = Some(s);
            break;
        }
        if s.status == SessionStatus::NeedsYou {
            decide_card_gates(&d, &sid, &s, &mut sent_back).await?;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    d.shutdown().await;
    let session = session.ok_or_else(|| format!("{template}: not ended after 240 s"))?;
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let calls = text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    let mut team = Vec::new();
    for file in std::fs::read_dir(&prompts)? {
        let text = std::fs::read_to_string(file?.path())?;
        let key = text.lines().next().unwrap_or_default();
        let round = key.split("/r=").nth(1).map(|r| {
            r.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        });
        team.push((round.and_then(|r| r.parse().ok()).unwrap_or(0), text));
    }
    Ok(Ran {
        session,
        calls,
        team,
    })
}

/// How many calls of the marked step each round had.
fn per_round(calls: &[Value]) -> BTreeMap<u64, usize> {
    let mut seen = BTreeMap::new();
    for c in calls {
        *seen.entry(c["round"].as_u64().unwrap_or(0)).or_default() += 1;
    }
    seen
}

fn prompt_of(calls: &[Value], round: u64) -> &str {
    (calls.iter().find(|c| c["round"].as_u64() == Some(round)))
        .and_then(|c| c["prompt"].as_str())
        .unwrap_or_default()
}

#[tokio::test]
async fn both_templates_run_two_rounds_end_to_end_over_fake_clis() -> TestResult {
    let (research, notes) = tokio::try_join!(
        run(RESEARCH, "agt_starter_researcher", "research"),
        run(NOTES, "agt_starter_writer", "notes"),
    )?;
    for (id, ran) in [(RESEARCH, &research), (NOTES, &notes)] {
        let s = &ran.session;
        assert_eq!(
            (s.status, s.current_round),
            (SessionStatus::Completed, 2),
            "{id}: {:?}",
            s.turns
        );
    }
    // Research ran once, before the first round, and Spec was told its finding in both rounds.
    assert_eq!(per_round(&research.calls), BTreeMap::from([(1, 1)]));
    for round in [1, 2] {
        let told = (research.team.iter()).any(|(r, p)| {
            *r == round
                && p.contains("Write the product specification")
                && p.contains("RESEARCH-FINDING")
        });
        assert!(told, "Spec of round {round} was not told the research");
    }
    // Release notes ran after each round, told that round's finished work, and in round 2 its
    // own notes of round 1.
    assert_eq!(per_round(&notes.calls), BTreeMap::from([(1, 1), (2, 1)]));
    let (first, second) = (prompt_of(&notes.calls, 1), prompt_of(&notes.calls, 2));
    for (prompt, told, not_told) in [
        (
            first,
            [
                "## The finished work in round 1",
                "Card A (round 1): Card A",
            ],
            "NOTES-OF-ROUND",
        ),
        (
            second,
            ["## The finished work in round 2", "NOTES-OF-ROUND-1"],
            "Card A (round 1)",
        ),
    ] {
        for line in told {
            assert!(prompt.contains(line), "{line:?} missing: {prompt}");
        }
        // No placeholder is left unfilled, also in round 1 before any notes exist.
        for not_told in [not_told, "{{"] {
            assert!(!prompt.contains(not_told), "{not_told:?} in: {prompt}");
        }
    }
    Ok(())
}
