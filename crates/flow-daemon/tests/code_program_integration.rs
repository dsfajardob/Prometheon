#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A Code node that runs a program: a project file started by its runner, named inputs on stdin
//! and in `PROMETHEON_IN_*` (never arguments), the path kept inside the project folder, the time
//! limit killing the whole tree, lines streamed live and masked, the output read line by line
//! against its contract; a loop whose only member is a Code node and a code-only step feeding
//! the next one, through a session; the read-only view of a session's Code nodes, the test run
//! of a file and the file picker's listing. Only small local Node programs run (the fixtures in
//! `tests/fixtures/code-node/`): no network, no CLI.

mod support;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AssetStore, CliProviderDetector, CodeInputDef, CodeLanguage, CodeProgramDef, CodeRunner,
    EventFilter, EventPayload, EventStore as _, FlowConfigFile, FlowEngineBackend, FlowNode,
    FlowValue, HarnessDetection, LogStream, NodeExecutionRequest, NodeExecutor, NodeId, NodeKind,
    NodePosition, OutputKind, PortId, RunEvent, RunEventSink, RunId, SessionCodeNodesResponse,
    SessionId, WorkspacePaths, default_ports_for_kind, ports,
    projects_agents::{DataFieldDef, DataFieldType},
    traits::NodeExecutionFailure,
};
use flow_daemon::{
    CodeExecutor, DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector,
};
use flow_engine::{TurnRoundFlowEngine, executors::LeaseTrackingWorktreeDriver};
use flow_git_cas::{FsAssetStore, GitWorktreeDriver};
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tempfile::TempDir;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoClis;

#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

#[derive(Default)]
struct Recorded(Mutex<Vec<RunEvent>>);

#[async_trait]
impl RunEventSink for Recorded {
    async fn emit(&self, event: RunEvent) {
        self.0.lock().await.push(event);
    }
}

impl Recorded {
    /// What was streamed on `stream`, joined.
    async fn streamed(&self, stream: LogStream) -> String {
        let events = self.0.lock().await;
        (events.iter())
            .filter_map(|e| match e {
                RunEvent::NodeLogChunk {
                    stream: s, text, ..
                } if *s == stream => Some(text.as_str()),
                RunEvent::RunStateChanged { .. }
                | RunEvent::NodeStateChanged { .. }
                | RunEvent::NodeTelemetry { .. }
                | RunEvent::NodeLogChunk { .. }
                | RunEvent::NodeOutputProduced { .. }
                | RunEvent::LoopBreakTriggered { .. }
                | RunEvent::NodeLogSealed { .. }
                | RunEvent::GuardWarning(_) => None,
            })
            .collect()
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/fixtures/code-node/{name}"))
}

/// Copies the fixture `name` into the project folder `ws` as `scripts/<name>`.
fn put_script(ws: &Path, name: &str) -> TestResult<String> {
    std::fs::create_dir_all(ws.join("scripts"))?;
    std::fs::copy(fixture(name), ws.join("scripts").join(name))?;
    Ok(format!("scripts/{name}"))
}

fn field(name: &str, field_type: DataFieldType) -> DataFieldDef {
    DataFieldDef {
        name: name.to_owned(),
        field_type,
        required: true,
        description: None,
    }
}

fn input(name: &str, value: Option<Value>) -> CodeInputDef {
    CodeInputDef {
        name: name.to_owned(),
        value,
        required: None,
    }
}

/// A reviewed Data Code node `id` running `program`, its own text `script` (Shell).
fn code_node(
    id: &str,
    script: &str,
    program: Option<CodeProgramDef>,
    data_fields: Option<Vec<DataFieldDef>>,
    timeout_secs: u32,
) -> FlowNode {
    let kind = NodeKind::Code {
        language: CodeLanguage::Shell,
        script: script.to_owned(),
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs,
        env_names: Vec::new(),
        reviewed: true,
        data_fields,
        program,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn node_program(file: Option<String>, inputs: Vec<CodeInputDef>) -> CodeProgramDef {
    CodeProgramDef {
        file,
        runner: Some(CodeRunner::Node),
        args: None,
        inputs: Some(inputs),
    }
}

/// An executor over the plain (not Git) project folder `<root>/ws`, recording what it emits.
async fn executor(root: &Path) -> TestResult<(CodeExecutor, Arc<Recorded>, WorkspacePaths)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let paths = WorkspacePaths::of(&ws);
    let assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&paths.assets));
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(root.join("leases.db"))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await?;
    let raw = Arc::new(GitWorktreeDriver::new(pool, Arc::clone(&assets)));
    raw.init_schema().await?;
    let driver = Arc::new(LeaseTrackingWorktreeDriver::new(raw));
    let sink = Arc::new(Recorded::default());
    let exec = CodeExecutor::new(
        driver,
        assets,
        Arc::clone(&sink) as Arc<dyn RunEventSink>,
        false,
        None,
    )
    .with_grace_period_ms(100);
    Ok((exec, sink, paths))
}

fn request(
    paths: &WorkspacePaths,
    node: FlowNode,
    inputs: BTreeMap<PortId, FlowValue>,
) -> NodeExecutionRequest {
    let run = RunId::from(format!("run-{}", node.id));
    NodeExecutionRequest::new(
        run,
        paths.clone(),
        node,
        1,
        inputs,
        CancellationToken::new(),
        None,
    )
}

/// The node's failure sentence; empty when it succeeded.
fn failure_of(res: &flow_contracts::NodeExecutionResult) -> String {
    match &res.failure {
        Some(NodeExecutionFailure::Execution(msg)) => msg.clone(),
        Some(NodeExecutionFailure::Contract(err)) => err.to_string(),
        None => String::new(),
    }
}

fn result_of(res: &flow_contracts::NodeExecutionResult) -> Value {
    match res.outputs.get(&PortId::from(ports::HARNESS_OUT_RESULT)) {
        Some(FlowValue::Json(v)) => v.clone(),
        Some(
            FlowValue::Text(_) | FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip,
        )
        | None => Value::Null,
    }
}

/// A fixed value, a value by name from what the node was handed, and the session's given value
/// reach the program on stdin (`in`) and as `PROMETHEON_IN_<NAME>`, the same; never as
/// arguments (those are the author's fixed words). A required input with no value fails the
/// node before the program starts.
#[tokio::test]
async fn named_inputs_reach_stdin_and_the_environment_alike_and_never_the_arguments() -> TestResult
{
    let tmp = TempDir::new()?;
    let (exec, _sink, paths) = executor(tmp.path()).await?;
    let file = put_script(&paths.workspace_root, "echo-inputs.mjs")?;
    let mut program = node_program(
        Some(file.clone()),
        vec![
            input("n", Some(json!(10))),
            input("name", None),
            input("team", None),
            CodeInputDef {
                name: "note".to_owned(),
                value: None,
                required: Some(false),
            },
        ],
    );
    program.args = Some(vec!["--fixed".to_owned()]);
    let node = code_node("echo", "", Some(program), None, 30);
    let handed = BTreeMap::from([(
        PortId::from(ports::HARNESS_IN_FEEDBACK),
        FlowValue::Text(r#"{"name": "pikachu", "n": null}"#.to_owned()),
    )]);
    let mut req = request(&paths, node, handed);
    req.given = BTreeMap::from([("team".to_owned(), "red".to_owned())]);
    let res = exec.execute(req).await?;
    assert_eq!(failure_of(&res), "");
    let out = result_of(&res);
    let named = json!({"n": 10, "name": "pikachu", "team": "red"});
    assert_eq!(out["stdin_in"], named, "{out}");
    assert_eq!(
        out["env_in"],
        json!({"PROMETHEON_IN_N": "10", "PROMETHEON_IN_NAME": "pikachu", "PROMETHEON_IN_TEAM": "red"}),
        "{out}"
    );
    assert_eq!(out["argv"], json!(["--fixed"]), "{out}");

    let marker = paths.workspace_root.join("ran.txt");
    let script = format!("touch '{}'\n", marker.display());
    let program = CodeProgramDef {
        runner: Some(CodeRunner::Shell),
        inputs: Some(vec![input("n", None)]),
        ..CodeProgramDef::default()
    };
    let node = code_node("needs_n", &script, Some(program), None, 30);
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert_eq!(failure_of(&res), "Input 'n' has no value");
    assert!(!marker.exists(), "the program must not start");
    Ok(())
}

/// A file outside the project folder, a link that leaves it and a missing file are refused
/// before anything starts, in plain words; a file not committed runs as it is (D1).
#[tokio::test]
async fn a_program_file_must_be_a_file_inside_the_project_folder() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, _sink, paths) = executor(tmp.path()).await?;
    let ws = &paths.workspace_root;
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside)?;
    let marker = tmp.path().join("ran.txt");
    std::fs::write(
        outside.join("evil.mjs"),
        format!(
            "import {{ writeFileSync }} from 'node:fs'; writeFileSync('{}', 'ran'); console.log('ok: 1');\n",
            marker.display()
        ),
    )?;
    std::os::unix::fs::symlink(outside.join("evil.mjs"), ws.join("link.mjs"))?;
    std::os::unix::fs::symlink(&outside, ws.join("linked_dir"))?;
    for (file, want) in [
        (
            "../outside/evil.mjs",
            "must be a relative path inside the project folder",
        ),
        ("link.mjs", "is outside the project folder"),
        ("linked_dir/evil.mjs", "is outside the project folder"),
        ("scripts/missing.mjs", "was not found in"),
    ] {
        let program = node_program(Some(file.to_owned()), Vec::new());
        let node = code_node("outside", "", Some(program), None, 30);
        let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
        let failure = failure_of(&res);
        assert!(failure.contains(want), "{file}: {failure}");
    }
    assert!(!marker.exists(), "no refused program may start");
    Ok(())
}

/// A missing required field and a wrong type fail the node, the field named; a line the
/// contract does not declare stays a log line.
#[tokio::test]
async fn the_output_contract_fails_the_node_naming_the_field() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, _sink, paths) = executor(tmp.path()).await?;
    let file = put_script(&paths.workspace_root, "count.mjs")?;
    let program = || {
        Some(node_program(
            Some(file.clone()),
            vec![input("step", Some(json!(4)))],
        ))
    };
    let node = code_node(
        "count",
        "",
        program(),
        Some(vec![field("step", DataFieldType::Number)]),
        30,
    );
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert_eq!(
        (failure_of(&res), result_of(&res)),
        (String::new(), json!({"step": 5}))
    );
    for (fields, named) in [
        (
            vec![
                field("step", DataFieldType::Number),
                field("total", DataFieldType::Number),
            ],
            "'total'",
        ),
        (vec![field("step", DataFieldType::YesNo)], "'step'"),
    ] {
        let node = code_node("count", "", program(), Some(fields), 30);
        let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
        let failure = failure_of(&res);
        assert!(failure.contains(named), "{failure}");
    }
    Ok(())
}

/// At its time limit the program and the child it started are both killed.
#[tokio::test]
async fn a_program_over_its_time_limit_is_killed_with_its_children() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, _sink, paths) = executor(tmp.path()).await?;
    let file = put_script(&paths.workspace_root, "sleepy.mjs")?;
    let pid_file = tmp.path().join("pids.json");
    let inputs = vec![input("pid_file", Some(json!(pid_file)))];
    let node = code_node(
        "sleepy",
        "",
        Some(node_program(Some(file), inputs)),
        None,
        1,
    );
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert!(
        failure_of(&res).contains("timed out"),
        "{}",
        failure_of(&res)
    );
    let pids: Value = serde_json::from_str(&std::fs::read_to_string(&pid_file)?)?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    for key in ["pid", "child_pid"] {
        let pid = u32::try_from(pids[key].as_u64().ok_or("no pid")?)?;
        assert!(!flow_harnesses::is_process_alive(pid), "{key} {pid} lives");
    }
    Ok(())
}

/// A program that exits cleanly but leaves a child running in the background, holding its
/// stdout open, keeps what it printed: the child is stopped before the last read, not waited for.
#[cfg(unix)]
#[tokio::test]
async fn a_clean_exit_keeps_its_values_though_a_child_holds_stdout_open() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, _sink, paths) = executor(tmp.path()).await?;
    let script = "sleep 30 &\nprintf '{\"step\": 7}\\n'\n";
    let fields = vec![field("step", DataFieldType::Number)];
    let node = code_node("leaves_a_child", script, None, Some(fields), 20);
    let started = std::time::Instant::now();
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert_eq!(failure_of(&res), "");
    assert_eq!(result_of(&res), json!({"step": 7}));
    assert!(started.elapsed() < Duration::from_secs(10));
    Ok(())
}

/// A program whose output goes through a logger it started (`tee` into a file, then on, a beat
/// late) keeps its last line: after a clean exit the logger is given time to pass it on
/// before the process tree is stopped.
#[cfg(unix)]
#[tokio::test]
async fn a_clean_exit_waits_for_a_logger_passing_the_last_line_on() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, _sink, paths) = executor(tmp.path()).await?;
    let script = "mkfifo relay.fifo\n\
                  ( tee run.log < relay.fifo | { sleep 0.05; cat; } ) &\n\
                  exec > relay.fifo\n\
                  rm relay.fifo\n\
                  printf '{\"step\": 8}\\n'\n";
    let fields = vec![field("step", DataFieldType::Number)];
    let node = code_node("logs_through_tee", script, None, Some(fields), 20);
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert_eq!(failure_of(&res), "");
    assert_eq!(result_of(&res), json!({"step": 8}));
    let logged = std::fs::read_to_string(paths.workspace_root.join("run.log"))?;
    assert_eq!(logged.trim(), r#"{"step": 8}"#);
    Ok(())
}

/// A printed line is streamed as `Stdout` while the program still runs; more than 1 MB on
/// stdout fails the node instead of cutting its last values.
#[tokio::test]
async fn printed_lines_stream_live_and_more_than_1_mb_fails() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, sink, paths) = executor(tmp.path()).await?;
    let file = put_script(&paths.workspace_root, "wait-then-print.mjs")?;
    let release = tmp.path().join("release");
    let inputs = vec![input("release", Some(json!(release)))];
    let fields = vec![
        field("first", DataFieldType::Number),
        field("second", DataFieldType::Number),
    ];
    let node = code_node(
        "waits",
        "",
        Some(node_program(Some(file), inputs)),
        Some(fields),
        30,
    );
    let req = request(&paths, node, BTreeMap::new());
    let task = tokio::spawn(async move { exec.execute(req).await.map(|r| (r, exec)) });
    let mut seen = false;
    for _ in 0..500 {
        if sink.streamed(LogStream::Stdout).await.contains("first: 1") {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        seen && !task.is_finished(),
        "the first line must stream before the end"
    );
    std::fs::write(&release, "go")?;
    let (res, exec) = task.await??;
    assert_eq!(
        (failure_of(&res), result_of(&res)),
        (String::new(), json!({"first": 1, "second": 2}))
    );

    let file = put_script(&paths.workspace_root, "too-much.mjs")?;
    let fields = vec![field("count", DataFieldType::Number)];
    let node = code_node(
        "chatty",
        "",
        Some(node_program(Some(file), Vec::new())),
        Some(fields),
        30,
    );
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert_eq!(failure_of(&res), "The program printed more than 1 MB");
    Ok(())
}

/// A test key block (three lines, built here) and a key-shaped value printed on stdout are in
/// no streamed line, not in the kept log and not in the result.
#[tokio::test]
async fn a_key_printed_on_stdout_is_masked_everywhere_it_is_shown_or_kept() -> TestResult {
    let tmp = TempDir::new()?;
    let (exec, sink, paths) = executor(tmp.path()).await?;
    let (block, body, key) = fake_secrets()?;
    std::fs::write(paths.workspace_root.join("block.txt"), &block)?;
    let script = format!("cat block.txt\nprintf 'token: {key}\\n'\nprintf 'count: 3\\n'\n");
    let fields = vec![
        field("count", DataFieldType::Number),
        field("token", DataFieldType::Text),
    ];
    let node = code_node("masked", &script, None, Some(fields), 30);
    let res = exec.execute(request(&paths, node, BTreeMap::new())).await?;
    assert_eq!(failure_of(&res), "");
    let streamed = sink.streamed(LogStream::Stdout).await;
    let log_asset = res.log_asset.as_ref().ok_or("no log kept")?;
    let assets = FsAssetStore::new(&paths.assets);
    let log = std::fs::read_to_string(assets.blob_path(&log_asset.hash)?)?;
    let result = result_of(&res).to_string();
    for (what, text) in [("streamed", &streamed), ("log", &log), ("result", &result)] {
        assert!(!text.contains(&body), "{what} holds the key block: {text}");
        assert!(!text.contains(&key), "{what} holds the key: {text}");
    }
    assert!(
        streamed.contains("count: 3") && log.contains("count: 3"),
        "{streamed}"
    );
    Ok(())
}

/// A fake PEM key block of three body lines, its joined body and a key-shaped value, all made
/// from the shapes in `definitions/secret-patterns.json` (no real-looking key in the repo).
fn fake_secrets() -> TestResult<(String, String, String)> {
    let doc: Value =
        serde_json::from_str(include_str!("../../../definitions/secret-patterns.json"))?;
    let marker = &doc["line_markers"][0];
    let (starts, ends) = (
        marker["starts"].as_str().ok_or("no starts")?,
        marker["ends"].as_str().ok_or("no ends")?,
    );
    let lines: Vec<String> = (0..3)
        .map(|n| format!("Zm9v{n}YmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9v"))
        .collect();
    let end_word = ends.trim_end_matches('-').trim();
    let block = format!(
        "{starts}TEST {ends}\n{}\n-----END TEST {end_word}-----\n",
        lines.join("\n")
    );
    let shape = &doc["key_shapes"][0];
    let prefix = shape["prefix"].as_str().ok_or("no prefix")?;
    let min = usize::try_from(shape["min_length"].as_u64().ok_or("no min")?)?;
    let key = format!("{prefix}{}", "q7w8e9r0".repeat(min.div_ceil(8) + 1));
    Ok((block, lines[1].clone(), key))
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
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 8 << 20).await?);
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

async fn daemon(root: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?)
}

fn link(from: (&str, &str), to: (&str, &str), kind: &str) -> Value {
    json!({"id": format!("{}-{}-{}", from.0, to.0, to.1), "from_node": from.0, "from_port": from.1,
        "to_node": to.0, "to_port": to.1, "kind": kind, "interaction": "OutputHandoff"})
}

/// The flow of a session: step `count` is a loop whose only member is the Code node `counter`
/// (the project file `scripts/count.mjs`, not committed, runner Node) printing `step: n+1` from
/// its own last `step`; it breaks when `output.step > 5` or at `cap` rounds. Step `after` holds
/// only the Code node `after` (its own text), which reads `step` by name from the loop's value.
fn code_loop_flow(cap: u32) -> TestResult<FlowConfigFile> {
    let after = "const p = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));\n\
                 console.log(`seen: ${p.in.step}`);\n";
    let policy = json!({"max_iterations": cap, "max_duration_ms": 60000, "max_loop_tokens": null,
        "max_run_tokens": null, "break_on_quota_warning": false, "until_data": [],
        "exit_when": "output.step > 5"});
    let number = |name: &str| json!({"name": name, "field_type": "number", "required": true});
    Ok(serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_code_loop", "name": "code loop", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "count", "order_index": 1, "title": "Count", "description": ""},
                  {"id": "after", "order_index": 2, "title": "After", "description": ""}],
        "routers": [], "agents": [], "inputs": [],
        "loops": [{"node_id": "rounds", "label": "Rounds", "turn_id": "count",
            "member_node_ids": ["counter"], "policy": policy, "position": {"x": 2, "y": 0}}],
        "code_nodes": [
            {"node_id": "counter", "label": "Counter", "language": "Shell", "script": "",
             "output_kind": "Data", "timeout_secs": 30, "data_fields": [number("step")],
             "program": {"file": "scripts/count.mjs", "runner": "Node",
                         "inputs": [{"name": "step", "value": 0}]},
             "turn_id": "count", "parent_loop_id": "rounds", "position": {"x": 3, "y": 0}},
            {"node_id": "after", "label": "After", "language": "Shell", "script": after,
             "output_kind": "Data", "timeout_secs": 30, "data_fields": [number("seen")],
             "program": {"runner": "Node", "inputs": [{"name": "step"}]},
             "turn_id": "after", "position": {"x": 5, "y": 0}}
        ],
        "connections": [
            link(("start", "out"), ("rounds", "in"), "Forward"),
            link(("rounds", "continue"), ("counter", "feedback"), "Forward"),
            link(("counter", "result"), ("rounds", "feedback"), "LoopBack"),
            link(("rounds", "exit"), ("after", "feedback"), "Forward"),
        ],
    }))?)
}

/// Runs [`code_loop_flow`] with `cap` as a session over a Git project whose `scripts/count.mjs`
/// is not committed; returns the session, its Code nodes' view, the loop's break and the `after`
/// node's result.
async fn run_code_loop_session(
    root: &Path,
    cap: u32,
) -> TestResult<(Value, SessionCodeNodesResponse, Value, Value)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "base"])?;
    put_script(&ws, "count.mjs")?;
    let d = daemon(root).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", req).await?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&code_loop_flow(cap)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let req = json!({"project_id": project["id"], "flow_id": "flw_code_loop", "title": "c",
        "brief": "Count", "yolo_enabled": true, "turns": [], "delivery_policy": "Manual"});
    let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["id"].as_str().ok_or("no session id")?.to_owned();
    let mut session = Value::Null;
    for _ in 0..600 {
        session = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?
        .1;
        if matches!(
            session["status"].as_str(),
            Some("Completed" | "Failed" | "Stopped" | "NeedsYou")
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (status, view) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/code-nodes"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{view}");
    let view: SessionCodeNodesResponse = serde_json::from_value(view)?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace store not open".into());
    };
    let filter = EventFilter {
        session_id: Some(SessionId::new(&sid)),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 100_000).await?;
    let (mut broke, mut after) = (Value::Null, Value::Null);
    for e in &events {
        match &e.payload {
            EventPayload::Run(RunEvent::LoopBreakTriggered {
                node_id,
                iteration,
                reason,
                ..
            }) if node_id.as_str() == "rounds" => {
                broke = json!({"round": iteration, "reason": reason});
            }
            EventPayload::Run(RunEvent::NodeOutputProduced {
                node_id,
                port_id,
                value,
                ..
            }) if node_id.as_str() == "after" && port_id.as_str() == ports::HARNESS_OUT_RESULT => {
                after = serde_json::to_value(value)?;
            }
            EventPayload::Run(_) | EventPayload::Session(_) => {}
        }
    }
    d.shutdown().await;
    Ok((session, view, broke, after))
}

/// A loop whose only member is a Code node ends in the round that prints `step: 6`
/// (`output.step > 5`), each round reading its own last value by name; the code-only step after
/// it reads the loop's value by name. The session's view of its Code nodes shows where each
/// ended, the loop's cap, a typical time, the last value and the printed lines. With a cap of 3
/// the loop ends at its cap, normally, with its last value.
#[tokio::test]
async fn a_code_only_loop_breaks_on_its_output_and_a_code_only_step_reads_its_value() -> TestResult
{
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (session, view, broke, after) = run_code_loop_session(&root, 10).await?;
    assert_eq!(session["status"], "Completed", "{session}");
    assert_eq!(
        broke,
        json!({"round": 6, "reason": {"DataConditionMet": {"predicate_index": 0}}})
    );
    assert_eq!(after, json!({"Json": {"seen": 6}}), "{session}");
    let counter = (view.nodes.iter())
        .find(|n| n.node_id.as_str() == "counter")
        .ok_or("no counter")?;
    assert_eq!(
        (
            counter.status,
            counter.round,
            counter.max_rounds,
            counter.result.clone()
        ),
        (
            flow_contracts::NodeRunStatus::Succeeded,
            6,
            Some(10),
            Some(json!({"step": 6}))
        )
    );
    assert!(
        counter.typical_ms.is_some() && counter.samples == 6,
        "{counter:?}"
    );
    assert!(counter.started_at_utc_ms.is_none() && counter.last_ms.is_some());
    let printed: Vec<(LogStream, &str)> = (counter.log.iter())
        .map(|l| (l.stream, l.text.as_str()))
        .collect();
    assert!(
        printed.contains(&(LogStream::Stdout, "step: 6")),
        "{printed:?}"
    );
    assert!(
        printed.contains(&(LogStream::Stdout, "counting from 5")),
        "{printed:?}"
    );
    assert!(
        printed.contains(&(LogStream::Stderr, "round 6")),
        "{printed:?}"
    );
    let after_view = (view.nodes.iter())
        .find(|n| n.node_id.as_str() == "after")
        .ok_or("no after")?;
    assert_eq!(
        (after_view.max_rounds, after_view.result.clone()),
        (None, Some(json!({"seen": 6})))
    );

    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (session, _, broke, after) = run_code_loop_session(&root, 3).await?;
    assert_eq!(session["status"], "Completed", "{session}");
    assert_eq!(broke, json!({"round": 3, "reason": "MaxIterationsReached"}));
    assert_eq!(after, json!({"Json": {"seen": 3}}));
    Ok(())
}

/// The test run of a project file reads it from the project folder named in the request and
/// answers 422 without one; a key in the program's fixed words is refused (the test run's own
/// secret scan covers `program`); the file picker's listing holds the folder's files when asked.
#[tokio::test]
async fn the_test_run_of_a_file_needs_the_project_folder_and_scans_the_program() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let file = put_script(&ws, "count.mjs")?;
    let d = daemon(&root).await?;
    let program =
        json!({"file": file, "runner": "Node", "inputs": [{"name": "step", "value": 41}]});
    let fields = json!([{"name": "step", "field_type": "number", "required": true}]);
    let body = |root: Value, program: Value| {
        json!({"workspace_root": root, "language": "Shell", "script": "", "output_kind": "Data",
            "timeout_secs": 30, "data_fields": fields, "program": program})
    };
    let uri = "/api/flows/flw_code_loop/nodes/counter/test-run";
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&code_loop_flow(10)?)?;
    let (status, created) =
        send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let (status, ran) = send(&d, Method::POST, uri, body(json!(ws), program.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{ran}");
    assert_eq!(
        (ran["ok"].clone(), ran["parsed_output"].clone()),
        (json!(true), json!({"Json": {"step": 42}})),
        "{ran}"
    );
    assert!(
        ran["stderr"]
            .as_str()
            .is_some_and(|s| s.contains("round 1")),
        "{ran}"
    );

    let (status, refused) = send(&d, Method::POST, uri, body(json!(""), program.clone())).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    let (_, _, key) = fake_secrets()?;
    let mut keyed = program.clone();
    keyed["args"] = json!([key]);
    let (status, refused) = send(&d, Method::POST, uri, body(json!(ws), keyed)).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused.to_string().contains("forbidden_secret"),
        "{refused}"
    );

    // The answer shows stdout masked as one stream: a key block over three lines included.
    let (block, block_body, _) = fake_secrets()?;
    std::fs::write(ws.join("block.txt"), &block)?;
    let shell = json!({"workspace_root": ws, "language": "Shell", "output_kind": "Data",
        "script": format!("cat '{}'\nprintf 'count: 1\\n'\n", ws.join("block.txt").display()),
        "timeout_secs": 30, "data_fields": [], "program": {"runner": "Shell"}});
    let (status, ran) = send(&d, Method::POST, uri, shell).await?;
    assert_eq!(status, StatusCode::OK, "{ran}");
    let stdout = ran["stdout"].as_str().unwrap_or_default();
    assert!(
        !stdout.contains(&block_body) && stdout.contains("count: 1"),
        "{stdout}"
    );

    let uri = format!(
        "/api/fs/browse?path={}&include_files=true",
        ws.join("scripts").display()
    );
    let (status, listed) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["files"][0]["name"], "count.mjs", "{listed}");
    let uri = format!("/api/fs/browse?path={}", ws.join("scripts").display());
    let (_, listed) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(listed.get("files"), None, "{listed}");
    d.shutdown().await;
    Ok(())
}
