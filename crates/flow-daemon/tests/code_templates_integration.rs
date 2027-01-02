#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The shipped examples. Every one in `examples/` compiles in Rust to its golden file, passes the
//! daemon's checks with no error or warning and runs on Claude Code and Antigravity only; the two
//! Code node examples, "Example: Pokémon team" (`tpl_pokemon_team`) and "Example: calculator,
//! test first" (`tpl_calculator_tdd`), keep their programs. Then the
//! calculator example runs as a session over a copy of `examples/calculator-tdd/project`, its
//! agents played by `tests/fixtures/fake-calculator-team.mjs` (never a real CLI) on Claude Code
//! alone: the tests are written, the project's own `run_tests.py` shows them failing, and the
//! loop hands each test run to the implementer until no test fails. The Pokémon fetch runs
//! against a local stand-in for the PokeAPI, never the network.

mod support;

use std::{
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
    CliProviderDetector, EventFilter, EventPayload, EventStore as _, FlowConfigFile,
    FlowEngineBackend, HarnessDetection, HarnessId, LoginState, RunEvent, Session, SessionId,
    SessionStatus, ports, session_branch_name,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const POKEMON: &str = "tpl_pokemon_team";
const CALCULATOR: &str = "tpl_calculator_tdd";

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn read(path: &str) -> TestResult<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(repo(path))?)?)
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// A compiled flow as `packages/domain/src/testing/compiledFlowGolden.ts` reduces it.
fn golden(graph: &Value) -> Value {
    let mut nodes: Vec<Value> = list(&graph["nodes"])
        .map(|n| {
            let (tag, body) = (n["kind"].as_object().and_then(|k| k.iter().next()))
                .map_or(("", &Value::Null), |(t, b)| (t.as_str(), b));
            let agent = matches!(tag, "Agent" | "Harness");
            let agent_id = (body["agent_id"].as_str().map(str::trim))
                .filter(|id| agent && !id.is_empty());
            let meta = &n["ui_meta"];
            let mut members: Vec<&str> = list(&meta["loop_member_ids"])
                .filter_map(Value::as_str)
                .collect();
            members.sort_unstable();
            let kind = if agent { "Agent" } else { tag };
            let output = if tag == "Agent" {
                body["required_output"].clone()
            } else {
                Value::Null
            };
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
        "interaction",
    ];
    let mut edges: Vec<Vec<String>> = list(&graph["edges"])
        .map(|e| {
            (keys.iter())
                .map(|k| match (*k, e[*k].as_str()) {
                    (_, Some(v)) => v.to_owned(),
                    ("interaction", None) => "OutputHandoff".to_owned(),
                    (_, None) => String::new(),
                })
                .collect()
        })
        .collect();
    edges.sort();
    let edges: Vec<Value> = (edges.into_iter())
        .map(|row| {
            let names = keys.iter().map(|k| (*k).to_owned());
            Value::Object(names.zip(row.into_iter().map(Value::from)).collect())
        })
        .collect();
    let steps: Vec<&Value> = list(&graph["ui_meta"]["turns"]).map(|t| &t["id"]).collect();
    json!({"flow_id": graph["id"], "step_ids": steps, "nodes": nodes, "edges": edges})
}

fn compiled(id: &str) -> TestResult<Value> {
    let config: FlowConfigFile =
        serde_json::from_value(read(&format!("definitions/flows/{id}.json"))?)?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

/// The `program` of the Code node `id` in the compiled `graph`.
fn program_of<'a>(graph: &'a Value, id: &str) -> &'a Value {
    (list(&graph["nodes"]).find(|n| n["id"] == id))
        .map_or(&Value::Null, |n| &n["kind"]["Code"]["program"])
}

/// Every example in `examples/` can be run without Codex, as shipped: its template is an
/// "Example: " template that compiles to its golden file and passes the daemon's checks with no
/// error or warning; each agent node runs on Claude Code or Antigravity (its agent's CLI, or the
/// node's `provider`), and those are the example's `needs.clis`; a program file a Code node names
/// is in `project/`; every loop has a time limit; an app the example needs is passed to every
/// Code node by its variable, and its finder looks where the manifest says.
#[tokio::test]
async fn every_example_is_runnable_without_codex() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let d = daemon_with(tmp.path(), PathBuf::new(), &["ClaudeCode", "Antigravity"]).await?;
    let mut examples: Vec<PathBuf> = (std::fs::read_dir(repo("examples"))?)
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    examples.retain(|dir| dir.join("example.json").is_file());
    examples.sort();
    assert_eq!(examples.len(), 7, "{examples:?}");
    for dir in &examples {
        let manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("example.json"))?)?;
        let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert_eq!(manifest["id"], folder);
        let id = manifest["flow_id"]
            .as_str()
            .ok_or(format!("{folder}: no flow_id"))?;
        let file = read(&format!("definitions/flows/{id}.json"))?;
        let name = file["name"].as_str().unwrap_or_default();
        assert!(
            file["is_template"] == true && name.starts_with("Example: "),
            "{id}: {name}"
        );

        let graph = compiled(id)?;
        let want = read(&format!("tests/fixtures/compiled-flows/{id}.json"))?;
        assert_eq!(
            golden(&graph),
            want,
            "{id}: run node scripts/export-compiled-flows.mjs"
        );
        let uri = format!("/api/flows/{id}/validate");
        let (status, checked) = send(&d, Method::POST, &uri, json!({"graph": graph})).await?;
        assert_eq!(status, StatusCode::OK, "{id}: {checked}");
        assert_eq!(checked["errors"], json!([]), "{id}: {checked}");
        assert_eq!(checked["warnings"], json!([]), "{id}: {checked}");

        let mut clis = std::collections::BTreeSet::new();
        for node in list(&file["agents"]) {
            let agent_id = node["agent_id"].as_str().unwrap_or_default();
            let agent = read(&format!("definitions/agents/{agent_id}.json"))?;
            let cli = (node["overrides"]["provider"].as_str())
                .or(agent["provider"].as_str())
                .unwrap_or_default()
                .to_owned();
            assert!(
                matches!(cli.as_str(), "ClaudeCode" | "Antigravity"),
                "{id}: {} runs on {cli}",
                node["node_id"]
            );
            clis.insert(cli);
        }
        let needs: std::collections::BTreeSet<String> = (list(&manifest["needs"]["clis"]))
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect();
        assert_eq!(clis, needs, "{id}: the CLIs its agents run on");
        for node in list(&file["code_nodes"]) {
            if let Some(program) = node["program"]["file"].as_str() {
                assert!(
                    dir.join("project").join(program).is_file(),
                    "{id}: {program}"
                );
            }
        }
        for each in list(&file["loops"]) {
            let limit = each["policy"]["max_duration_ms"].as_u64();
            assert!(
                limit.is_some_and(|ms| ms > 0),
                "{id}: {} has no time limit",
                each["node_id"]
            );
        }
        for app in list(&manifest["needs"]["apps"]) {
            for node in list(&file["code_nodes"]) {
                assert!(
                    list(&node["env_names"]).any(|name| *name == app["env"]),
                    "{id}: {} is not passed {}",
                    node["node_id"],
                    app["env"]
                );
            }
            let finder = format!("find_{}.py", app["command"].as_str().unwrap_or_default());
            let out = std::process::Command::new("python3")
                .args(["-B", &finder, "--places"])
                .current_dir(dir.join("project"))
                .stdin(Stdio::null())
                .output()?;
            let places: Value = serde_json::from_slice(&out.stdout)?;
            assert_eq!(
                (&places["env"], &places["command"], &places["paths"]),
                (&app["env"], &app["command"], &app["paths"]),
                "{id}: {finder} --places"
            );
        }
    }
    d.shutdown().await;
    Ok(())
}

/// The Pokémon programs are the nodes' own text, in Python; the calculator's runs the project's
/// own file.
#[test]
fn the_code_examples_keep_their_programs() -> TestResult {
    let pokemon = compiled(POKEMON)?;
    for node in ["code-fetch-one", "code-write-team"] {
        let program = program_of(&pokemon, node);
        assert_eq!(
            (&program["runner"], &program["file"]),
            (&json!("Python"), &Value::Null),
            "{node}"
        );
    }
    let calculator = compiled(CALCULATOR)?;
    for node in ["code-first-run", "code-run-tests"] {
        let program = program_of(&calculator, node);
        assert_eq!(program["file"], "run_tests.py", "{node}");
    }
    Ok(())
}

/// The CLIs of `.1` found at `.0`, all signed in.
struct FakeTeam(PathBuf, &'static [&'static str]);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |id: &str| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        self.1.iter().map(|id| found(id)).collect()
    }
}

async fn daemon(root: &Path, cli: PathBuf) -> TestResult<RunningDaemon> {
    daemon_with(root, cli, &["ClaudeCode"]).await
}

async fn daemon_with(
    root: &Path,
    cli: PathBuf,
    clis: &'static [&'static str],
) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeTeam(cli, clis));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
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

fn git(ws: &Path, args: &[&str]) -> TestResult<String> {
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
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git {args:?}: {out:?}").into())
    }
}

/// Copies the starting files of `examples/<example>/project` into `ws`, folders included.
fn copy_project(example: &str, ws: &Path) -> TestResult {
    fn walk(from: &Path, to: &Path) -> TestResult {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &target)?;
            } else {
                std::fs::copy(entry.path(), target)?;
            }
        }
        Ok(())
    }
    walk(&repo(&format!("examples/{example}/project")), ws)
}

fn has_python3() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A stand-in for the PokeAPI on a local port, for the connections the test makes: `pikachu`
/// (and `25`) is known, `blocked` and any request with Python's own User-Agent are refused
/// (403, as the real service does), any other name is unknown (404).
fn fake_pokeapi(connections: usize) -> TestResult<String> {
    use std::io::{BufRead as _, BufReader, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}/api/v2", listener.local_addr()?);
    std::thread::spawn(move || {
        for stream in listener.incoming().take(connections).flatten() {
            let mut reader = BufReader::new(&stream);
            let (mut path, mut agent, mut line) = (String::new(), String::new(), String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                let lower = line.to_ascii_lowercase();
                if let Some(p) = line.strip_prefix("GET ") {
                    p.split(' ')
                        .next()
                        .unwrap_or_default()
                        .clone_into(&mut path);
                } else if let Some(a) = lower.strip_prefix("user-agent:") {
                    a.trim().clone_into(&mut agent);
                }
                line.clear();
            }
            let name = path.rsplit('/').next().unwrap_or_default();
            let (status, body) = if agent.starts_with("python-urllib") || name == "blocked" {
                ("403 Forbidden", String::new())
            } else if name == "pikachu" || name == "25" {
                let pikachu = json!({"name": "pikachu",
                    "types": [{"type": {"name": "electric"}}],
                    "abilities": [{"ability": {"name": "static"}}, {"ability": {"name": "lightning-rod"}}]});
                ("200 OK", pikachu.to_string())
            } else {
                ("404 Not Found", String::new())
            };
            let _ = write!(
                &stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Ok(base)
}

/// The Pokémon "Fetch one" program, run as its node runs it (its text on python3, its inputs as
/// JSON on stdin under `in`) against a local stand-in for the PokeAPI: never the network.
/// Its exit status, stdout and stderr.
fn fetch_one(base: &str, inputs: &Value) -> TestResult<(bool, String, String)> {
    use std::io::Write as _;
    let graph = compiled(POKEMON)?;
    let node = list(&graph["nodes"]).find(|n| n["id"] == "code-fetch-one");
    let script = node
        .and_then(|n| n["kind"]["Code"]["script"].as_str())
        .ok_or("no script")?;
    let dir = tempfile::TempDir::new()?;
    let file = dir.path().join("fetch_one.py");
    std::fs::write(&file, script)?;
    let mut child = std::process::Command::new("python3")
        .arg(&file)
        .current_dir(dir.path())
        .env("POKEAPI_BASE_URL", base)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = json!({"in": inputs}).to_string();
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(stdin.as_bytes())?;
    let out = child.wait_with_output()?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// The values "Fetch one" printed, read against its own fields as the node reads them.
fn fetched(stdout: &str) -> TestResult<Value> {
    let graph = compiled(POKEMON)?;
    let node = list(&graph["nodes"]).find(|n| n["id"] == "code-fetch-one");
    let fields: Vec<flow_contracts::projects_agents::DataFieldDef> = serde_json::from_value(
        node.map_or(Value::Null, |n| n["kind"]["Code"]["data_fields"].clone()),
    )?;
    let parsed = flow_engine::parse_code_stdout(
        &flow_engine::mask_code_stdout(stdout),
        flow_contracts::OutputKind::Data,
        Some(&fields),
    )?;
    Ok(parsed.json)
}

/// A name the PokeAPI does not know is skipped and said why; any other refusal (403, which is
/// what the real service answers Python's own User-Agent) fails the node with the reason. Names
/// are cleaned first, and a Pokémon already in the team (25 is pikachu) is skipped too.
#[tokio::test]
async fn the_pokemon_fetch_skips_unknown_names_and_fails_on_any_other_refusal() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let base = fake_pokeapi(4)?;
    let start = json!({"names": ["Pikachu", "pikachu", "x y", "25", "nobody"], "pokemons": [],
        "skipped": [], "times_asked": 0});
    let (ok, stdout, _) = fetch_one(&base, &start)?;
    assert!(ok, "{stdout}");
    assert!(stdout.contains("Leaving out 'x y'"), "{stdout}");
    let round_1 = fetched(&stdout)?;
    assert_eq!(round_1["names"], json!(["pikachu", "25", "nobody"]));
    assert_eq!(round_1["pokemons"][0]["types"], json!(["electric"]));

    let (ok, stdout, _) = fetch_one(&base, &round_1)?;
    assert!(ok, "{stdout}");
    assert!(
        stdout.contains("25 is pikachu, already in the team"),
        "{stdout}"
    );
    let round_2 = fetched(&stdout)?;
    assert_eq!(round_2["pokemons"].as_array().map(Vec::len), Some(1));

    let (ok, stdout, _) = fetch_one(&base, &round_2)?;
    assert!(ok, "{stdout}");
    assert!(
        stdout.contains("knows no Pokemon called nobody, skipping it"),
        "{stdout}"
    );
    let round_3 = fetched(&stdout)?;
    assert_eq!(
        (
            &round_3["skipped"],
            &round_3["wanted"],
            &round_3["fetched_pokemons"]
        ),
        (&json!(["25", "nobody"]), &json!(1), &json!(1))
    );

    let blocked = json!({"names": ["blocked"], "pokemons": [], "skipped": [], "times_asked": 0});
    let (ok, _, stderr) = fetch_one(&base, &blocked)?;
    assert!(!ok);
    assert!(
        stderr.contains("answered 403 Forbidden for blocked"),
        "{stderr}"
    );
    Ok(())
}

/// What a session's Code nodes printed and where its loop broke.
#[derive(Default)]
struct Seen {
    first_run: Value,
    rounds: Vec<Value>,
    broke: Value,
}

/// The calculator example as a person runs it: its `project/` copied, `git init && git add -A &&
/// git commit -m Start`, a session of the template. Round 1 of the loop adds a naive division
/// that still fails the division-by-zero test; told that test in round 2, the implementer adds
/// the check, and the loop ends on `output.total > 0 and output.failed == 0`. Only Claude Code
/// is installed: the implementer's agent is a Codex one, and the template's node puts it on
/// Claude Code.
#[tokio::test]
async fn the_calculator_example_turns_its_failing_tests_green_in_a_loop() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: python3 is not installed");
        return Ok(());
    }
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, log) = (root.join("ws"), root.join("calls.jsonl"));
    copy_project("calculator-tdd", &ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-q", "-m", "Start"])?;
    let fake = std::fs::canonicalize(repo("tests/fixtures/fake-calculator-team.mjs"))?;
    let cli = root.join("claude");
    std::fs::write(
        &cli,
        format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display()),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    // Both agents of the template, played by the fake. Their CLIs stay as shipped: the test
    // writer's is Claude Code, the implementer's is Codex until the template's node moves it.
    std::fs::create_dir_all(root.join("data/agents"))?;
    for (agent, role) in [
        ("agt_starter_breaker", "tests"),
        ("agt_starter_backend", "implement"),
    ] {
        let mut copy = read(&format!("definitions/agents/{agent}.json"))?;
        copy["system_prompt"] = json!(format!("CALC_ROLE {role} LOG_CALLS {}", log.display()));
        std::fs::write(
            root.join(format!("data/agents/{agent}.json")),
            copy.to_string(),
        )?;
    }
    let d = daemon(&root, cli).await?;
    let req = json!({"name": "Calculator", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
    let yolo = json!({"auto_resolve_gates": ["approve_output", "select_items", "approve_fix",
        "confirm_delivery", "limit_decision", "pre_turn_wait_for_me", "node_human_review"],
        "auto_answer_questions": true});
    let req = json!({"project_id": project["id"], "flow_id": CALCULATOR, "title": "Divide",
        "brief": "Add division.", "yolo_enabled": true, "yolo": yolo, "turns": [],
        "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
    let mut session = None;
    for _ in 0..1200 {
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
                | SessionStatus::NeedsYou
        );
        if !driving && ended {
            session = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let session = session.ok_or("the session did not end in 120 s")?;
    let seen = seen(&d, &ws, &sid).await?;
    d.shutdown().await;
    assert_eq!(
        session.status,
        SessionStatus::Completed,
        "{:?}",
        session.turns
    );

    // Before division exists both division tests fail, the three others pass.
    assert_eq!(
        (
            &seen.first_run["passed"],
            &seen.first_run["failed"],
            &seen.first_run["total"]
        ),
        (&json!(3), &json!(2), &json!(5)),
        "{}",
        seen.first_run
    );
    // Round 1 leaves division by zero failing; round 2 passes and the loop ends on its output.
    let failed: Vec<&Value> = seen.rounds.iter().map(|r| &r["failed"]).collect();
    assert_eq!(failed, [&json!(1), &json!(0)], "{:?}", seen.rounds);
    assert!(
        (seen.rounds[0]["failures"].as_str()).is_some_and(|f| f.contains("test_divide_by_zero")),
        "{}",
        seen.rounds[0]
    );
    assert_eq!(
        seen.broke,
        json!({"round": 2, "reason": {"DataConditionMet": {"predicate_index": 0}}})
    );
    // The implementer of round 2 was handed round 1's test run, the test writer never touched
    // calc.py, and the session's branch holds the division.
    let calls: Vec<Value> = (std::fs::read_to_string(&log)?.lines())
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let roles: Vec<&str> = calls.iter().filter_map(|c| c["role"].as_str()).collect();
    assert_eq!(roles, ["tests", "implement", "implement"]);
    let told = calls[2]["prompt"].as_str().unwrap_or_default();
    assert!(told.contains("test_divide_by_zero"), "{told}");
    let branch = session_branch_name(&session.id);
    let calc = git(&ws, &["show", &format!("{branch}:calc.py")])?;
    assert!(
        calc.contains("cannot divide by zero") && calc.contains("return a / b"),
        "{calc}"
    );
    let log = git(
        &ws,
        &[
            "log",
            "--format=%s",
            "--name-only",
            &format!("main..{branch}"),
        ],
    )?;
    let tests_commit = log.split("Division tests").nth(1).unwrap_or_default();
    assert!(
        tests_commit.trim_start().starts_with("test_division.py"),
        "{log}"
    );
    assert_eq!(
        git(&ws, &["show", "main:calc.py"])?,
        std::fs::read_to_string(repo("examples/calculator-tdd/project/calc.py"))?
    );
    Ok(())
}

/// The results of the calculator session's two Code nodes, in order, and its loop's break.
async fn seen(d: &RunningDaemon, ws: &Path, sid: &str) -> TestResult<Seen> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace store not open".into());
    };
    let filter = EventFilter {
        session_id: Some(SessionId::new(sid)),
        run_id: None,
    };
    let mut seen = Seen::default();
    for e in store.db().event_store().replay(&filter, 0, 100_000).await? {
        match e.payload {
            EventPayload::Run(RunEvent::NodeOutputProduced {
                node_id,
                port_id,
                value,
                ..
            }) if port_id.as_str() == ports::HARNESS_OUT_RESULT => {
                let value = serde_json::to_value(value)?["Json"].clone();
                match node_id.as_str() {
                    "code-first-run" => seen.first_run = value,
                    "code-run-tests" => seen.rounds.push(value),
                    _ => {}
                }
            }
            EventPayload::Run(RunEvent::LoopBreakTriggered {
                node_id,
                iteration,
                reason,
                ..
            }) if node_id.as_str() == "loop-green" => {
                seen.broke = json!({"round": iteration, "reason": reason});
            }
            EventPayload::Run(_) | EventPayload::Session(_) => {}
        }
    }
    Ok(seen)
}
