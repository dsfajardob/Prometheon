#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! End-to-end runtime integration tests for `QUESTIONS-04B`:
//! - Ending an asking invocation & step run as `Cancelled` without output-repair or downstream
//!   node execution, while still counting its tokens and excluding it from agent failure stats.
//! - Freeing the asking card's parallel concurrency slot (`UnitPhase::Asked`) immediately so
//!   sibling cards run, entering `NeedsYou` / `WaitingForYou` only once nothing else can move.
//! - Resuming via `POST /api/sessions/{id}/cards/{card_id}/questions/answer` in the card's
//!   existing worktree (preserving files written before asking) with backtick-fenced untrusted
//!   Q&A injected on every later run of that node for that scope.
//! - Preserving `Asked` state across a daemon restart and completing after answering.
//! - Refusing an asking of only already-known questions and failing the card as a run without
//!   output (AC5).
//! - Holding turn-level (`card_id: None`) questions, gating a 2nd turn asking on `ask_more: true`,
//!   and accepting answers while `Paused` without starting any CLI until `Resume` (AC4 & AC6).
//! - `QUESTIONS-09`: a work run is granted its step's `app_tools`, so `submit_output` records
//!   decisions over HTTP and its output is the step's output; a step without them is refused.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentPerformanceCardPayload, AgentProfile, AnswerQuestionsResponse, BoardColumn,
    CliProviderDetector, FlowConfigFile, FlowEngineBackend as _, FlowGraph, GateDecision,
    HarnessDetection, HarnessId, InvocationRecord, LoginState, RunDetailsResponse, RunStatus,
    Session, SessionCard, SessionDecisionsResponse, SessionQuestionsResponse, SessionStatus,
    TurnStatus, WorkspacePaths, session_runtime::OpenGate,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(60);

struct FakeClaudeDetector(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeClaudeDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("2.1.0-fake".to_owned()),
            resolved_path: Some(self.0.join("claude")),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult<()> {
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

fn init_git_repo(ws: &Path) -> TestResult<()> {
    std::fs::create_dir_all(ws)?;
    git(ws, &["init", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Test Repo\n")?;
    git(ws, &["add", "README.md"])?;
    git(ws, &["commit", "-m", "initial"])?;
    Ok(())
}

/// Installs a `claude` shim backed by `tests/fixtures/fake-cli-provider.mjs` that dispatches
/// per-invocation behavior from `<script_dir>/dispatch.mjs`, recording every prompt, cwd, and
/// pre-existing file check into `<rec_dir>/invocations.jsonl` and its stderr (the fake CLI's
/// tool call statuses) into `<rec_dir>/stderr.log`.
fn install_scripted_claude_shim(bin_dir: &Path, rec_dir: &Path, dispatch_js: &Path) -> TestResult {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let wrapper = bin_dir.join("claude-wrapper.mjs");
    let wrapper_src = format!(
        r"import {{ spawnSync }} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {{ pathToFileURL }} from 'node:url';

const {{ decide }} = await import(pathToFileURL('{dispatch}').href);

const argv = process.argv.slice(2);
if (argv.includes('--version') || argv.includes('-V')) {{
  const r = spawnSync('node', ['{fixture}', '--provider', 'claude', ...argv], {{ stdio: 'inherit' }});
  process.exit(r.status ?? 0);
}}

let stdin = '';
if (!process.stdin.isTTY) {{
  try {{
    stdin = fs.readFileSync(0, 'utf8');
  }} catch {{
    stdin = '';
  }}
}}
const cwd = process.cwd();
const nodeId = process.env.FLOW_NODE_ID ?? '';
const recFile = path.join('{rec}', 'invocations.jsonl');
fs.mkdirSync('{rec}', {{ recursive: true }});

let seq = 1;
if (fs.existsSync(recFile)) {{
  const lines = fs.readFileSync(recFile, 'utf8').trim().split('\n').filter(Boolean);
  seq = lines.length + 1;
}}

const plan = decide({{ seq, nodeId, stdin, cwd, fs, path }}) ?? {{}};
const entry = {{
  seq,
  nodeId,
  cwd,
  stdin,
  preExistingNote: fs.existsSync(path.join(cwd, 'pre-ask-notes.txt'))
    ? fs.readFileSync(path.join(cwd, 'pre-ask-notes.txt'), 'utf8')
    : null,
  plan,
}};
fs.appendFileSync(recFile, `${{JSON.stringify(entry)}}\n`, 'utf8');

const env = {{ ...process.env, ...(plan.env ?? {{}}) }};
const r = spawnSync('node', ['{fixture}', '--provider', 'claude', ...argv], {{
  input: stdin,
  encoding: 'utf8',
  env,
}});
// `plan.hold_while`: a CLI still finishing, kept alive (at most a minute) while that file is there.
const holdUntil = Date.now() + 60000;
while (plan.hold_while && fs.existsSync(plan.hold_while) && Date.now() < holdUntil) {{
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
}}
if (r.stdout) process.stdout.write(r.stdout);
if (r.stderr) process.stderr.write(r.stderr);
fs.appendFileSync(path.join('{rec}', 'stderr.log'), r.stderr ?? '', 'utf8');
process.exit(r.status ?? 0);
",
        dispatch = dispatch_js.display(),
        fixture = fixture.display(),
        rec = rec_dir.display(),
    );
    std::fs::write(&wrapper, wrapper_src)?;
    let shim = bin_dir.join("claude");
    let shim_src = format!(
        "#!/usr/bin/env sh\nexec node '{}' \"$@\"\n",
        wrapper.display()
    );
    std::fs::write(&shim, shim_src)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn boot_daemon(data_dir: &Path, bin_dir: &Path) -> TestResult<RunningDaemon> {
    let detector = Arc::new(FakeClaudeDetector(bin_dir.to_path_buf()));
    Ok(start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        detector,
    )
    .await?)
}

async fn send_raw(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let payload = if let Some(val) = body {
        Body::from(serde_json::to_vec(&val)?)
    } else {
        req = req.header(header::CONTENT_LENGTH, "0");
        Body::empty()
    };
    let resp = tokio::time::timeout(WAIT, d.router().oneshot(req.body(payload)?)).await??;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn send_json<T: DeserializeOwned>(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<T> {
    let (status, val) = send_raw(d, method, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {val}").into());
    }
    Ok(serde_json::from_value(val)?)
}

async fn create_worker_agent(
    d: &RunningDaemon,
    name: &str,
    contract: Value,
) -> TestResult<AgentId> {
    let created: AgentProfile = send_json(
        d,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": name,
            "role": "Engineer",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "system_prompt": "You build software cleanly.",
                "main_prompt": "{{brief}}",
                "tools": {
                    "read": true,
                    "edit": true,
                    "shell": false,
                    "web": false,
                    "library_item_ids": []
                }
            },
            "output_contract": contract,
            "budgets": { "timeout_secs": 30 }
        })),
    )
    .await?;
    Ok(created.id)
}

async fn wait_session(
    d: &RunningDaemon,
    ws: &Path,
    sid: &str,
    pred: impl Fn(&Session, &[OpenGate]) -> bool,
) -> TestResult<(Session, Vec<OpenGate>)> {
    let start = Instant::now();
    loop {
        let s: Session = send_json(d, Method::GET, &format!("/api/sessions/{sid}"), None).await?;
        let gates = match d.state().workspaces.lookup(ws).await? {
            WorkspaceLookup::Open(store) => store
                .db()
                .list_gates(Some(&s.id))
                .await?
                .into_iter()
                .filter_map(|(g, is_open)| is_open.then_some(g))
                .collect(),
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Vec::new(),
        };
        if pred(&s, &gates) {
            return Ok((s, gates));
        }
        if start.elapsed() >= WAIT {
            return Err(format!(
                "timed out waiting for session {sid}: status={:?}, turns={:?}, cards={:?}, gates={gates:?}",
                s.status, s.turns, s.cards
            )
            .into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn read_recorded_invocations(rec_dir: &Path) -> TestResult<Vec<Value>> {
    let path = rec_dir.join("invocations.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(path)?;
    Ok(raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str)
        .collect::<Result<Vec<_>, _>>()?)
}

fn card_by_code<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
    s.cards
        .iter()
        .find(|c| c.code == code)
        .ok_or_else(|| format!("missing card {code} in {:?}", s.cards).into())
}

/// Covers AC1, AC2, AC3, AC6 & AC7 (scenarios 1 & 2):
/// - Per-card 2-node step (`node_writer -> node_downstream`, `max_parallel_cards = 1`) + a
///   2nd gated review step (`stp_review`, `approve_card`).
/// - Card `C1`'s `node_writer` writes `pre-ask-notes.txt` and calls `ask_user`:
///   - `C1`'s step run ends as `RunStatus::Cancelled` with zero output-repair attempts, and
///     `node_downstream` does NOT start!
///   - `C1`'s concurrency slot frees at once so sibling card `C2` runs (`node_writer` ->
///     `node_downstream`), passes, and reaches its `approve_card` gate!
///   - Once `C2` is approved to `Done` and nothing else can move, the build turn holds in
///     `WaitingForYou` (`waiting for your answer on C1`) and the session enters `NeedsYou`.
///   - AC2 counts: `C1` stays `InProgress` (never `Blocked`), `sent_back_count == 0`,
///     `stopped_by == None`, `C1`'s asking tokens ARE counted in `turn.tokens` and run usage,
///     and `GET /api/agents/{id}/card` does NOT count `C1`'s asking invocation as a failed run.
///   - `pre-ask-notes.txt` is already preserved in `C1`'s card worktree.
/// - Answering `C1` via `POST /api/sessions/{id}/cards/{card_id}/questions/answer` resumes
///   `node_writer` in `C1`'s existing worktree (preserving `pre-ask-notes.txt`!) with the
///   fenced untrusted Q&A in its prompt, runs `node_downstream`, and reaches `stp_review`.
/// - Sending `C1` back once at `stp_review` runs `node_writer` a 3rd time and proves that
///   **every later run** of `node_writer` for `C1` STILL receives the fenced Q&A!
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn card_asking_ends_without_repair_or_downstream_frees_slot_preserves_worktree_and_keeps_fenced_answers()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;

    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        r"export function decide({ nodeId, stdin, cwd, fs, path }) {
  const isC1 = stdin.includes('CARD_C1_MARKER');
  if (nodeId === 'node_writer' && isC1 && !stdin.includes('## Answers to your questions')) {
    return {
      env: {
        FAKE_CLI_PRE_ASK_FILE: 'pre-ask-notes.txt',
        FAKE_CLI_PRE_ASK_CONTENT: 'draft written before ask_user\n',
        FAKE_CLI_TOKENS_IN: '175',
        FAKE_CLI_TOKENS_OUT: '65',
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [{
            question: 'Which storage engine?',
            why: 'Decides schema types.',
            choices: ['SQLite', 'Postgres'],
            default_answer: 'SQLite',
          }],
        }),
      },
    };
  }
  if (nodeId === 'node_writer' && isC1) {
    const notePath = path.join(cwd, 'pre-ask-notes.txt');
    const kept = fs.existsSync(notePath) ? fs.readFileSync(notePath, 'utf8').trim() : 'MISSING';
    return {
      env: {
        FAKE_CLI_DELIVERABLE: 'c1-impl.txt',
        FAKE_CLI_DELIVERABLE_CONTENT: `kept=${kept}\n`,
        FAKE_CLI_RESULT_TEXT: `Implemented C1 with kept=${kept}`,
        FAKE_CLI_TOKENS_IN: '110',
        FAKE_CLI_TOKENS_OUT: '40',
      },
    };
  }
  if (nodeId === 'node_reviewer') {
    return {
      env: {
        FAKE_CLI_NO_DELIVERABLE: '1',
        FAKE_CLI_RESULT_TEXT: JSON.stringify({ verdict: 'approved', summary: 'Looks great.' }),
      },
    };
  }
  return {
    env: {
      FAKE_CLI_DELIVERABLE: `${nodeId}-out.txt`,
      FAKE_CLI_DELIVERABLE_CONTENT: `work by ${nodeId}\n`,
      FAKE_CLI_RESULT_TEXT: `Completed ${nodeId}`,
      FAKE_CLI_TOKENS_IN: '100',
      FAKE_CLI_TOKENS_OUT: '50',
    },
  };
}
",
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let code_agent = create_worker_agent(
        &d,
        "Code Builder",
        json!({ "kind": "code", "check_command": null }),
    )
    .await?;
    let polish_agent = create_worker_agent(
        &d,
        "Code Polisher",
        json!({ "kind": "code", "check_command": null }),
    )
    .await?;
    let review_agent =
        create_worker_agent(&d, "Card Reviewer", json!({ "kind": "verdict" })).await?;

    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_card_questions",
        "name": "Card Questions Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 800.0, "y": 0.0 } },
        "turns": [
            {
                "id": "stp_build",
                "order_index": 1,
                "title": "Build",
                "description": "",
                "step_mode": "per_card_loop",
                "max_parallel_cards": 1,
                "output_kind": "Code",
                "output_name": "code"
            },
            {
                "id": "stp_review",
                "order_index": 2,
                "title": "Review",
                "description": "",
                "step_mode": "per_card_loop",
                "max_parallel_cards": 1,
                "output_kind": "Verdict",
                "gate": { "kind": "approve_card" }
            }
        ],
        "inputs": [],
        "agents": [
            {
                "node_id": "node_writer",
                "label": "Writer",
                "agent_id": code_agent,
                "turn_id": "stp_build",
                "output_kind": "Code",
                "position": { "x": 200.0, "y": 0.0 }
            },
            {
                "node_id": "node_downstream",
                "label": "Downstream Polisher",
                "agent_id": polish_agent,
                "turn_id": "stp_build",
                "output_kind": "Code",
                "position": { "x": 400.0, "y": 0.0 }
            },
            {
                "node_id": "node_reviewer",
                "label": "Reviewer",
                "agent_id": review_agent,
                "turn_id": "stp_review",
                "output_kind": "Verdict",
                "position": { "x": 600.0, "y": 0.0 }
            }
        ],
        "loops": [],
        "connections": [
            {
                "id": "e1",
                "from_node": "start",
                "from_port": "out",
                "to_node": "node_writer",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e2",
                "from_node": "node_writer",
                "from_port": "workspace",
                "to_node": "node_downstream",
                "to_port": "workspace",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e3",
                "from_node": "node_downstream",
                "from_port": "workspace",
                "to_node": "node_reviewer",
                "to_port": "workspace",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ]
    }))?;
    let graph: FlowGraph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        &d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;

    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "QuestionsRuntimeProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_card_questions",
            "title": "Runtime Questions",
            "brief": "Ship cards cleanly.",
            "yolo_enabled": false,
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();

    for (code, brief) in [
        ("C1", "Build storage layer CARD_C1_MARKER"),
        ("C2", "Build metrics endpoint CARD_C2_MARKER"),
    ] {
        let _: Session = send_json(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards"),
            Some(json!({
                "code": code,
                "title": format!("Card {code}"),
                "brief": brief,
                "column": "Backlog",
                "tags": [],
                "depends_on_codes": []
            })),
        )
        .await?;
    }

    // With `max_parallel_cards = 1`, C1 asks and immediately frees its slot so C2 runs both
    // `node_writer` and `node_downstream` and reaches its `approve_card` gate in `HumanReview`!
    let (s_mid, gates_mid) = wait_session(&d, &ws_dir, &sid, |s, g| {
        let c2_gated = card_by_code(s, "C2")
            .is_ok_and(|c2| g.iter().any(|gate| gate.card_id.as_ref() == Some(&c2.id)));
        let c1_waiting = card_by_code(s, "C1").is_ok_and(|c1| c1.column == BoardColumn::InProgress);
        c2_gated && c1_waiting
    })
    .await?;

    let c1 = card_by_code(&s_mid, "C1")?.clone();
    let c2 = card_by_code(&s_mid, "C2")?.clone();

    // Verify C1's `node_downstream` NEVER ran during C1's asking run, and zero repair ran!
    let recs_before = read_recorded_invocations(&rec_dir)?;
    let c1_runs_before: Vec<&Value> = recs_before
        .iter()
        .filter(|r| {
            r["stdin"]
                .as_str()
                .is_some_and(|s| s.contains("CARD_C1_MARKER"))
        })
        .collect();
    assert_eq!(
        c1_runs_before.len(),
        1,
        "C1 must run only node_writer once (no repair, no node_downstream): {c1_runs_before:?}"
    );
    assert_eq!(c1_runs_before[0]["nodeId"], "node_writer");

    // Approve C2's gate so C2 finishes to `Done`; NOW nothing else in the session can move,
    // so `stp_build` enters `WaitingForYou` (`waiting for your answer on C1`) and session is `NeedsYou`!
    let c2_gate = gates_mid
        .iter()
        .find(|g| g.card_id.as_ref() == Some(&c2.id))
        .ok_or("missing C2 gate")?;
    let _: Value = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/gates/{}/decide", c2_gate.gate_id),
        Some(json!({
            "expected_version": c2_gate.version,
            "decision": GateDecision::Approve
        })),
    )
    .await?;

    let (s_waiting, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        let c2_done = card_by_code(s, "C2").is_ok_and(|c| c.column == BoardColumn::Done);
        let build_waiting = s
            .turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::WaitingForYou);
        c2_done && build_waiting && s.status == SessionStatus::NeedsYou
    })
    .await?;

    let c1_waiting = card_by_code(&s_waiting, "C1")?;
    assert_eq!(c1_waiting.column, BoardColumn::InProgress);
    assert_eq!(c1_waiting.sent_back_count, 0);
    assert_eq!(c1_waiting.qa_not_passed_flag, None);
    assert_eq!(c1_waiting.stopped_by, None);
    let build_turn = s_waiting.turns.first().ok_or("build turn")?;
    assert_eq!(build_turn.stopped_by, None);
    assert!(
        build_turn
            .activity
            .iter()
            .any(|a| a.text.contains("waiting for your answer on C1")),
        "expected HoldReason::Answers activity on build turn: {:?}",
        build_turn.activity
    );

    // AC2 counts:
    // 1) `build_turn.tokens` includes C1's asking tokens (175 in + 65 out) + C2's two nodes (200 in + 100 out).
    assert_eq!(build_turn.tokens.input_tokens, 375);
    assert_eq!(build_turn.tokens.output_tokens, 165);
    // 2) Agent Performance Card (`GET /api/agents/{id}/card`) counts ONLY C2's completed
    //    `node_writer` invocation (`total_real_runs == 1`), excluding C1's asking invocation!
    let perf_card: AgentPerformanceCardPayload = send_json(
        &d,
        Method::GET,
        &format!("/api/agents/{code_agent}/card"),
        None,
    )
    .await?;
    assert_eq!(
        perf_card.record.total_real_runs, 1,
        "asking invocation must not count as a completed/failed run in agent stats: {perf_card:?}"
    );

    // Verify `pre-ask-notes.txt` is already preserved in C1's card worktree while waiting!
    let folder_id = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("folder_id")?;
    let c1_wt = WorkspacePaths::of(&ws_dir)
        .card_worktree(&s_waiting.id, folder_id, &c1.id)
        .ok_or("c1 worktree path")?;
    assert_eq!(
        std::fs::read_to_string(c1_wt.join("pre-ask-notes.txt"))?,
        "draft written before ask_user\n"
    );

    // Verify C1's asking run row in `store.db` ended `RunStatus::Cancelled` with zero validation errors.
    let store = d.state().workspaces.open(&ws_dir).await?;
    let c1_qs: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/cards/{}/questions", c1.id),
        None,
    )
    .await?;
    assert_eq!(c1_qs.questions.len(), 1);
    let q1 = &c1_qs.questions[0];
    let asking_run_id: String = sqlx::query_scalar("SELECT run_id FROM invocations WHERE id = ?1")
        .bind(&q1.invocation_id)
        .fetch_one(store.db().pool())
        .await?;
    let asking_run_details: RunDetailsResponse =
        send_json(&d, Method::GET, &format!("/api/runs/{asking_run_id}"), None).await?;
    assert_eq!(asking_run_details.summary.status, RunStatus::Cancelled);
    assert_eq!(asking_run_details.summary.total_tokens.input_tokens, 175);
    assert_eq!(asking_run_details.summary.total_tokens.output_tokens, 65);
    let asking_run_invs: Vec<InvocationRecord> = send_json(
        &d,
        Method::GET,
        &format!("/api/runs/{asking_run_id}/invocations"),
        None,
    )
    .await?;
    assert_eq!(asking_run_invs.len(), 1);
    assert!(asking_run_invs[0].output_validation.is_empty());
    assert_eq!(asking_run_invs[0].input_tokens, 175);
    assert_eq!(asking_run_invs[0].output_tokens, 65);

    // Answer C1's question via `POST /api/sessions/{id}/cards/{card_id}/questions/answer`!
    let ans_resp: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards/{}/questions/answer", c1.id),
        Some(json!({
            "answers": [{
                "question_id": q1.id,
                "mode": "choice",
                "answer": "Postgres"
            }]
        })),
    )
    .await?;
    assert_eq!(ans_resp.pending, 0);

    // C1 resumes in its existing worktree (preserving `pre-ask-notes.txt`!), runs `node_downstream`,
    // and reaches `stp_review`'s `approve_card` gate!
    let (_, gates_c1_review) = wait_session(&d, &ws_dir, &sid, |_, g| {
        g.iter().any(|gate| gate.card_id.as_ref() == Some(&c1.id))
    })
    .await?;

    // Send C1 back once at `stp_review` to trigger a 3rd run of `node_writer` on C1 and verify
    // that EVERY later run of `node_writer` for C1 keeps the fenced Q&A!
    let c1_gate_1 = gates_c1_review
        .iter()
        .find(|g| g.card_id.as_ref() == Some(&c1.id))
        .ok_or("c1 review gate 1")?;
    let _: Value = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/gates/{}/decide", c1_gate_1.gate_id),
        Some(json!({
            "expected_version": c1_gate_1.version,
            "decision": GateDecision::SendBack {
                note: "Add an index on created_at.".to_owned()
            }
        })),
    )
    .await?;

    let (_, gates_c1_review_2) = wait_session(&d, &ws_dir, &sid, |s, g| {
        let sent_back = card_by_code(s, "C1").is_ok_and(|c| c.sent_back_count == 1);
        sent_back
            && g.iter().any(|gate| {
                gate.card_id.as_ref() == Some(&c1.id) && gate.gate_id != c1_gate_1.gate_id
            })
    })
    .await?;
    let c1_gate_2 = gates_c1_review_2
        .iter()
        .find(|g| g.card_id.as_ref() == Some(&c1.id))
        .ok_or("c1 review gate 2")?;
    let _: Value = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/gates/{}/decide", c1_gate_2.gate_id),
        Some(json!({
            "expected_version": c1_gate_2.version,
            "decision": GateDecision::Approve
        })),
    )
    .await?;

    let (s_done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed
    })
    .await?;
    assert_eq!(card_by_code(&s_done, "C1")?.column, BoardColumn::Done);
    assert_eq!(card_by_code(&s_done, "C2")?.column, BoardColumn::Done);

    // Inspect recorded `node_writer` invocations for C1:
    // - Invocation 0: initial asking run (no `## Answers to your questions` yet).
    // - Invocation 1: resumed run after answer (`preExistingNote == "draft written before ask_user\n"`,
    //   fenced `Which storage engine?` and fenced `Postgres` present in prompt!).
    // - Invocation 2: later rerun after send-back (`preExistingNote == "draft written before ask_user\n"`,
    //   fenced `Which storage engine?` and fenced `Postgres` STILL present in prompt!).
    let all_recs = read_recorded_invocations(&rec_dir)?;
    let c1_writer_recs: Vec<&Value> = all_recs
        .iter()
        .filter(|r| {
            r["nodeId"] == "node_writer"
                && r["stdin"]
                    .as_str()
                    .is_some_and(|s| s.contains("CARD_C1_MARKER"))
        })
        .collect();
    assert_eq!(c1_writer_recs.len(), 3, "{c1_writer_recs:?}");
    for (idx, rec) in c1_writer_recs[1..].iter().enumerate() {
        assert_eq!(
            rec["preExistingNote"].as_str(),
            Some("draft written before ask_user\n"),
            "run {} lost pre-ask file in worktree: {rec}",
            idx + 2
        );
        let prompt = rec["stdin"].as_str().unwrap_or_default();
        assert!(
            prompt.contains("## Answers to your questions")
                && prompt.contains("```\nWhich storage engine?\n```")
                && prompt.contains("```\nPostgres\n```"),
            "run {} missing fenced Q&A in prompt: {prompt}",
            idx + 2
        );
    }

    d.shutdown().await;
    Ok(())
}

/// Covers AC7 (scenarios 3 & 4):
/// - Scenario 3: Daemon restart while a card's question is pending — after restart, the session
///   still waits in `NeedsYou` (`TurnStatus::WaitingForYou`, card `InProgress`, not paused/failed/
///   blocked), and answering resumes and completes the session.
/// - Scenario 4 (AC5): An asking of ONLY already-known questions is refused by `ask_user` (storing
///   no pending rows), so exiting without valid output fails the card (`BoardColumn::Blocked`)
///   like any normal run without output.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_question_survives_daemon_restart_and_only_known_asking_fails_without_output()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;

    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        r"export function decide({ stdin }) {
  const isOnlyKnown = stdin.includes('ONLY_KNOWN_CARD');
  const hasAnswers = stdin.includes('## Answers to your questions');
  if (!hasAnswers) {
    return {
      env: {
        FAKE_CLI_NO_DELIVERABLE: '1',
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [{
            question: 'Which cache layer?',
            why: 'Decides TTL eviction.',
            choices: ['Redis', 'In-memory'],
            default_answer: 'In-memory',
          }],
        }),
      },
    };
  }
  if (isOnlyKnown) {
    // Round 2 asks ONLY the already-known question (case/whitespace variant) and commits NO code!
    return {
      env: {
        FAKE_CLI_NO_DELIVERABLE: '1',
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [{
            question: '  which   CACHE layer? ',
            why: 'Asked again.',
            choices: ['Redis', 'In-memory'],
            default_answer: 'In-memory',
          }],
        }),
      },
    };
  }
  return {
    env: {
      FAKE_CLI_DELIVERABLE: 'cache.rs',
      FAKE_CLI_DELIVERABLE_CONTENT: 'pub struct Cache;\n',
      FAKE_CLI_RESULT_TEXT: 'Built cache layer.',
    },
  };
}
",
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d1 = boot_daemon(&data_dir, &bin_dir).await?;
    let code_agent = create_worker_agent(
        &d1,
        "Restart Builder",
        json!({ "kind": "code", "check_command": null }),
    )
    .await?;

    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_restart_questions",
        "name": "Restart Questions Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "turns": [{
            "id": "stp_code",
            "order_index": 1,
            "title": "Code",
            "description": "",
            "step_mode": "per_card_loop",
            "max_parallel_cards": 1,
            "output_kind": "Code"
        }],
        "inputs": [],
        "agents": [{
            "node_id": "node_coder",
            "label": "Coder",
            "agent_id": code_agent,
            "turn_id": "stp_code",
            "output_kind": "Code",
            "position": { "x": 200.0, "y": 0.0 }
        }],
        "loops": [],
        "connections": [{
            "id": "e1",
            "from_node": "start",
            "from_port": "out",
            "to_node": "node_coder",
            "to_port": "prompt",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }]
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        &d1,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;

    let project: Value = send_json(
        &d1,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "RestartProj", "description": "", "root_path": ws_dir })),
    )
    .await?;

    // --- Part A: Daemon restart while question is pending ---
    let s1: Session = send_json(
        &d1,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_restart_questions",
            "title": "Restart Waiting Session",
            "brief": "Build cache.",
            "yolo_enabled": false,
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid1 = s1.id.as_str().to_owned();
    let _: Session = send_json(
        &d1,
        Method::POST,
        &format!("/api/sessions/{sid1}/cards"),
        Some(json!({
            "code": "R1",
            "title": "Restart Card",
            "brief": "Implement cache RESTART_CARD",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;

    let (before_restart, _) = wait_session(&d1, &ws_dir, &sid1, |s, _| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    let r1_card = card_by_code(&before_restart, "R1")?.clone();
    assert_eq!(r1_card.column, BoardColumn::InProgress);

    // Shut down daemon 1 and start daemon 2 against the same data_dir & workspace!
    d1.shutdown().await;
    let d2 = boot_daemon(&data_dir, &bin_dir).await?;

    let after_restart: Session =
        send_json(&d2, Method::GET, &format!("/api/sessions/{sid1}"), None).await?;
    assert_eq!(after_restart.status, SessionStatus::NeedsYou);
    assert_eq!(after_restart.pause_reason, None);
    assert_eq!(
        after_restart.turns.first().map(|t| t.status),
        Some(TurnStatus::WaitingForYou)
    );
    let r1_after = card_by_code(&after_restart, "R1")?;
    assert_eq!(r1_after.column, BoardColumn::InProgress);
    assert_eq!(r1_after.stopped_by, None);

    let pending_qs: SessionQuestionsResponse = send_json(
        &d2,
        Method::GET,
        &format!("/api/sessions/{sid1}/cards/{}/questions", r1_card.id),
        None,
    )
    .await?;
    assert_eq!(pending_qs.questions.len(), 1);
    assert!(pending_qs.questions[0].answered_by.is_none());

    // Answer on daemon 2 -> resumes and completes the session!
    let _: AnswerQuestionsResponse = send_json(
        &d2,
        Method::POST,
        &format!("/api/sessions/{sid1}/cards/{}/questions/answer", r1_card.id),
        Some(json!({
            "answers": [{
                "question_id": pending_qs.questions[0].id,
                "mode": "choice",
                "answer": "Redis"
            }]
        })),
    )
    .await?;

    let (completed_s1, _) = wait_session(&d2, &ws_dir, &sid1, |s, _| {
        s.status == SessionStatus::Completed
    })
    .await?;
    assert_eq!(card_by_code(&completed_s1, "R1")?.column, BoardColumn::Done);

    // --- Part B (AC5): Asking ONLY already-known questions is refused and fails the card! ---
    let s2: Session = send_json(
        &d2,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_restart_questions",
            "title": "Only Known Refusal Session",
            "brief": "Build cache.",
            "yolo_enabled": false,
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid2 = s2.id.as_str().to_owned();
    let _: Session = send_json(
        &d2,
        Method::POST,
        &format!("/api/sessions/{sid2}/cards"),
        Some(json!({
            "code": "K1",
            "title": "Only Known Card",
            "brief": "Implement cache ONLY_KNOWN_CARD",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;

    let (s2_waiting, _) = wait_session(&d2, &ws_dir, &sid2, |s, _| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    let k1_card = card_by_code(&s2_waiting, "K1")?.clone();
    let k1_qs: SessionQuestionsResponse = send_json(
        &d2,
        Method::GET,
        &format!("/api/sessions/{sid2}/cards/{}/questions", k1_card.id),
        None,
    )
    .await?;
    assert_eq!(k1_qs.questions.len(), 1);

    // Answer round 1; round 2 asks ONLY `"  which   CACHE layer? "` (refused as `OnlyKnown`)
    // and produces no commits, so K1 fails its Code check (plus its 1 repair) and moves to `Blocked`!
    let _: AnswerQuestionsResponse = send_json(
        &d2,
        Method::POST,
        &format!("/api/sessions/{sid2}/cards/{}/questions/answer", k1_card.id),
        Some(json!({
            "answers": [{
                "question_id": k1_qs.questions[0].id,
                "mode": "choice",
                "answer": "Redis"
            }]
        })),
    )
    .await?;

    let (s2_failed, _) = wait_session(&d2, &ws_dir, &sid2, |s, _| {
        card_by_code(s, "K1").is_ok_and(|c| c.column == BoardColumn::Blocked)
    })
    .await?;
    assert_eq!(card_by_code(&s2_failed, "K1")?.column, BoardColumn::Blocked);
    let k1_qs_after: SessionQuestionsResponse = send_json(
        &d2,
        Method::GET,
        &format!("/api/sessions/{sid2}/cards/{}/questions", k1_card.id),
        None,
    )
    .await?;
    assert_eq!(
        k1_qs_after.questions.len(),
        1,
        "refused OnlyKnown asking must record zero new user_questions rows"
    );

    d2.shutdown().await;
    Ok(())
}

/// Covers AC4, AC6 & AC7 (scenario 5):
/// - Turn-level questions (`card_id == None`) hold the turn in `WaitingForYou` (`NeedsYou`).
/// - Answering while the session is `Paused` stores the answer, spawns NO driver and starts NO
///   CLI while `Paused`, and resuming immediately runs the turn node with the fenced answer!
/// - A turn node can ask a 2nd time ONLY when the round-1 answer had `ask_more: true`:
///   - With `ask_more: true`, round 2's asking is accepted and holds the turn again; answering
///     completes the session.
///   - Without `ask_more: true`, round 2's asking is refused (`AskMoreNeeded`) and the node
///     settles the point itself and completes the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_level_questions_respect_paused_sessions_and_gate_second_round_on_ask_more()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;

    let ask_result_dir = root.join("ask_results");
    std::fs::create_dir_all(&ask_result_dir)?;
    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        format!(
            r"export function decide({{ seq, stdin }}) {{
  const hasQ1 = stdin.includes('Which API style?');
  const hasQ2 = stdin.includes('Which pagination cursor?');
  if (!hasQ1) {{
    return {{
      env: {{
        FAKE_CLI_NO_DELIVERABLE: '1',
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({{
          questions: [{{
            question: 'Which API style?',
            why: 'Shapes route layout.',
            choices: ['REST', 'GraphQL'],
            default_answer: 'REST',
          }}],
        }}),
      }},
    }};
  }}
  if (!hasQ2) {{
    // Try a 2nd asking! With `ask_more: true` it succeeds (and exits without deliverable);
    // without `ask_more: true` it is refused, and `FAKE_CLI_RESULT_TEXT` hands in the spec text!
    return {{
      env: {{
        FAKE_CLI_NO_DELIVERABLE: '1',
        FAKE_CLI_RESULT_TEXT: 'Spec finalized after round 1.',
        FAKE_CLI_ASK_USER_RESULT_FILE: `{res_dir}/round2_${{seq}}.json`,
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({{
          questions: [{{
            question: 'Which pagination cursor?',
            why: 'Shapes list responses.',
            choices: ['Opaque token', 'Offset'],
            default_answer: 'Opaque token',
          }}],
        }}),
      }},
    }};
  }}
  return {{
    env: {{
      FAKE_CLI_NO_DELIVERABLE: '1',
      FAKE_CLI_RESULT_TEXT: 'Spec finalized with both answers.',
    }},
  }};
}}
",
            res_dir = ask_result_dir.display()
        ),
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let spec_agent = create_worker_agent(
        &d,
        "Spec Writer",
        json!({ "kind": "text", "expected_files": [] }),
    )
    .await?;

    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_turn_questions",
        "name": "Turn Questions Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "turns": [{
            "id": "stp_spec",
            "order_index": 1,
            "title": "Specification",
            "description": "",
            "output_kind": "Text",
            "output_name": "spec"
        }],
        "inputs": [],
        "agents": [{
            "node_id": "node_spec",
            "label": "Spec Agent",
            "agent_id": spec_agent,
            "turn_id": "stp_spec",
            "output_kind": "Text",
            "position": { "x": 200.0, "y": 0.0 }
        }],
        "loops": [],
        "connections": [{
            "id": "e1",
            "from_node": "start",
            "from_port": "out",
            "to_node": "node_spec",
            "to_port": "prompt",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }]
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        &d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;

    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "TurnQuestionsProj", "description": "", "root_path": ws_dir })),
    )
    .await?;

    // --- Session 1: Answered while PAUSED with `ask_more: true` ---
    let s1: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_turn_questions",
            "title": "Turn Ask More Session",
            "brief": "Design the API.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid1 = s1.id.as_str().to_owned();

    let (s1_wait1, _) = wait_session(&d, &ws_dir, &sid1, |s, _| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    assert!(
        s1_wait1.turns[0]
            .activity
            .iter()
            .any(|a| a.text == "On hold: waiting for your answer"),
        "expected turn-level HoldReason::Answers([]): {:?}",
        s1_wait1.turns[0].activity
    );

    // Pause the session and wait for its driver to settle.
    let (pause_st, _) = send_raw(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/pause"),
        Some(json!({})),
    )
    .await?;
    assert_eq!(pause_st, StatusCode::ACCEPTED);
    wait_session(&d, &ws_dir, &sid1, |s, _| s.status == SessionStatus::Paused).await?;
    for _ in 0..200 {
        if !d.state().session_drivers.driving(&s1.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let inv_count_while_paused = read_recorded_invocations(&rec_dir)?.len();

    let q1_list: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid1}/questions"),
        None,
    )
    .await?;
    assert_eq!(q1_list.questions.len(), 1);
    assert_eq!(q1_list.questions[0].card_id, None);

    // Answer while PAUSED with `ask_more: true` -> starts NO driver and NO CLI!
    let ans1: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/questions/answer"),
        Some(json!({
            "answers": [{
                "question_id": q1_list.questions[0].id,
                "mode": "choice",
                "answer": "GraphQL"
            }],
            "ask_more": true
        })),
    )
    .await?;
    assert_eq!(ans1.pending, 0);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !d.state().session_drivers.driving(&s1.id),
        "answering while Paused must not wake a driver"
    );
    assert_eq!(
        read_recorded_invocations(&rec_dir)?.len(),
        inv_count_while_paused,
        "answering while Paused must not start any CLI"
    );
    let still_paused: Session =
        send_json(&d, Method::GET, &format!("/api/sessions/{sid1}"), None).await?;
    assert_eq!(still_paused.status, SessionStatus::Paused);

    // Resume the paused session -> immediately runs round 2 (which succeeds in asking a 2nd
    // question because `ask_more: true` was set on round 1!) and holds in `NeedsYou` again!
    let (resume_st, _) = send_raw(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/resume"),
        Some(json!({})),
    )
    .await?;
    assert_eq!(resume_st, StatusCode::ACCEPTED);

    wait_session(&d, &ws_dir, &sid1, |s, _| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    let q2_list: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid1}/questions"),
        None,
    )
    .await?;
    assert_eq!(q2_list.questions.len(), 2);
    assert_eq!(q2_list.questions[1].round_number, 2);
    assert_eq!(q2_list.questions[1].prompt_text, "Which pagination cursor?");

    // Answer round 2 -> completes Session 1!
    let _: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/questions/answer"),
        Some(json!({
            "answers": [{
                "question_id": q2_list.questions[1].id,
                "mode": "default"
            }]
        })),
    )
    .await?;
    wait_session(&d, &ws_dir, &sid1, |s, _| {
        s.status == SessionStatus::Completed
    })
    .await?;

    // --- Session 2: Answered WITHOUT `ask_more` -> 2nd turn asking is REFUSED! ---
    let s2: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_turn_questions",
            "title": "Turn No Ask More Session",
            "brief": "Design the API once.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid2 = s2.id.as_str().to_owned();

    wait_session(&d, &ws_dir, &sid2, |s, _| {
        s.status == SessionStatus::NeedsYou
    })
    .await?;
    let s2_qs: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid2}/questions"),
        None,
    )
    .await?;
    assert_eq!(s2_qs.questions.len(), 1);

    let _: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid2}/questions/answer"),
        Some(json!({
            "answers": [{
                "question_id": s2_qs.questions[0].id,
                "mode": "choice",
                "answer": "REST"
            }]
        })),
    )
    .await?;

    // Because `ask_more` was omitted, round 2's `ask_user` call is refused (`AskMoreNeeded`),
    // zero new questions are stored, and the node's text result completes the session!
    wait_session(&d, &ws_dir, &sid2, |s, _| {
        s.status == SessionStatus::Completed
    })
    .await?;
    let s2_qs_after: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid2}/questions"),
        None,
    )
    .await?;
    assert_eq!(
        s2_qs_after.questions.len(),
        1,
        "2nd turn asking without ask_more must be refused"
    );

    d.shutdown().await;
    Ok(())
}

/// An answer sent while the CLI that asked is still finishing (its run has not ended) is held:
/// the run then ends as one that asked, its node runs again at once with the answer in its
/// prompt and the session completes. It never fails the step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_before_the_asking_run_ends_is_held_and_the_step_goes_on() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;
    // The first run asks, then keeps its CLI alive while `hold` is there.
    let hold = root.join("hold");
    std::fs::write(&hold, "")?;
    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        format!(
            r"export function decide({{ seq }}) {{
  if (seq === 1) {{
    return {{
      hold_while: '{hold}',
      env: {{
        FAKE_CLI_NO_DELIVERABLE: '1',
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({{
          questions: [{{
            question: 'Which API style?',
            why: 'Shapes route layout.',
            choices: ['REST', 'GraphQL'],
            default_answer: 'REST',
          }}],
        }}),
      }},
    }};
  }}
  return {{ env: {{ FAKE_CLI_NO_DELIVERABLE: '1', FAKE_CLI_RESULT_TEXT: 'Spec written.' }} }};
}}
",
            hold = hold.display()
        ),
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let spec_agent = create_worker_agent(
        &d,
        "Spec Writer",
        json!({ "kind": "text", "expected_files": [] }),
    )
    .await?;
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_early_answer",
        "name": "Early Answer Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "turns": [{
            "id": "stp_spec",
            "order_index": 1,
            "title": "Specification",
            "description": "",
            "output_kind": "Text",
            "output_name": "spec"
        }],
        "inputs": [],
        "agents": [{
            "node_id": "node_spec",
            "label": "Spec Agent",
            "agent_id": spec_agent,
            "turn_id": "stp_spec",
            "output_kind": "Text",
            "position": { "x": 200.0, "y": 0.0 }
        }],
        "loops": [],
        "connections": [{
            "id": "e1",
            "from_node": "start",
            "from_port": "out",
            "to_node": "node_spec",
            "to_port": "prompt",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }]
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        &d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;
    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "EarlyAnswerProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let s: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_early_answer",
            "title": "Early Answer Session",
            "brief": "Design the API.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid = s.id.as_str().to_owned();

    // The question is there while its CLI still runs: answer it at once.
    let uri = format!("/api/sessions/{sid}/questions");
    let started = Instant::now();
    let asked = loop {
        let list: SessionQuestionsResponse = send_json(&d, Method::GET, &uri, None).await?;
        if let Some(q) = list.questions.into_iter().next() {
            break q;
        }
        if started.elapsed() >= WAIT {
            return Err("the question was never asked".into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    let live: Session = send_json(&d, Method::GET, &format!("/api/sessions/{sid}"), None).await?;
    assert_ne!(
        live.status,
        SessionStatus::NeedsYou,
        "the asking run still runs"
    );
    let answered: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/questions/answer"),
        Some(json!({
            "answers": [{ "question_id": asked.id, "mode": "choice", "answer": "GraphQL" }]
        })),
    )
    .await?;
    assert_eq!(answered.pending, 0);
    assert_eq!(
        read_recorded_invocations(&rec_dir)?.len(),
        1,
        "still the first run"
    );
    std::fs::remove_file(&hold)?;

    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        matches!(s.status, SessionStatus::Completed | SessionStatus::Failed)
            || s.turns.iter().any(|t| t.status == TurnStatus::Failed)
    })
    .await?;
    assert_eq!(done.status, SessionStatus::Completed, "{:?}", done.turns);
    let said = serde_json::to_string(&done.turns)?;
    assert!(!said.contains("did not succeed"), "{said}");
    let runs = read_recorded_invocations(&rec_dir)?;
    assert_eq!(runs.len(), 2, "asked once, ran again once: {runs:?}");
    let again = runs[1]["stdin"].as_str().unwrap_or_default();
    assert!(
        again.contains("GraphQL"),
        "the answer is in the new prompt: {again}"
    );
    d.shutdown().await;
    Ok(())
}

/// QUESTIONS-09: a step that lists `submit_output` in `app_tools` gets the tool, so its agent
/// hands in its output and decisions through the real tool over HTTP; the output is the step's
/// output (checked and handed on as an answer in text would be) and the decisions route lists
/// the decisions. The next step lists no `app_tools`: its run keeps only `ask_user` (the flow
/// asks when unclear) and its `submit_output` call is refused with 403, recording nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn step_app_tools_grant_submit_output_so_decisions_are_recorded_and_others_are_refused()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;

    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        r"export function decide({ nodeId }) {
  const handIn = (text, summary) => JSON.stringify([{
    name: 'submit_output',
    arguments: {
      output: { kind: 'text', text },
      decisions: [{ summary, rationale: 'The brief left it open.' }],
    },
  }]);
  if (nodeId === 'node_spec') {
    return { env: {
      FAKE_CLI_NO_DELIVERABLE: '1',
      FAKE_CLI_TOOL_CALLS: handIn('Spec handed in through the tool.', 'Chose REST over GraphQL'),
      FAKE_CLI_RESULT_TEXT: 'I handed in my output.',
    } };
  }
  return { env: {
    FAKE_CLI_NO_DELIVERABLE: '1',
    FAKE_CLI_TOOL_CALLS: handIn('Plan through the tool.', 'Must not be recorded'),
    FAKE_CLI_RESULT_TEXT: 'Plan written as text.',
  } };
}
",
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let writer = create_worker_agent(
        &d,
        "Spec Writer",
        json!({ "kind": "text", "expected_files": [] }),
    )
    .await?;
    let step = |id: &str, order: u32, tools: Option<Value>| {
        let mut step = json!({
            "id": id, "order_index": order, "title": id, "description": "",
            "output_kind": "Text", "output_name": id
        });
        if let (Some(tools), Some(obj)) = (tools, step.as_object_mut()) {
            obj.insert("app_tools".to_owned(), tools);
        }
        step
    };
    let agent = |node: &str, turn: &str, x: f64| {
        json!({
            "node_id": node, "label": node, "agent_id": writer, "turn_id": turn,
            "output_kind": "Text", "position": { "x": x, "y": 0.0 }
        })
    };
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_handed_in",
        "name": "Handed In Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 600.0, "y": 0.0 } },
        "turns": [
            step("stp_spec", 1, Some(json!(["submit_output"]))),
            step("stp_plan", 2, None)
        ],
        "inputs": [],
        "agents": [agent("node_spec", "stp_spec", 200.0), agent("node_plan", "stp_plan", 400.0)],
        "loops": [],
        "connections": [
            {
                "id": "e1", "from_node": "start", "from_port": "out", "to_node": "node_spec",
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"
            },
            {
                "id": "e2", "from_node": "node_spec", "from_port": "text", "to_node": "node_plan",
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"
            }
        ]
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        &d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;
    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "HandedInProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_handed_in",
            "title": "Handed In Session",
            "brief": "Design the API.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed
    })
    .await?;

    // The tool's answer, as the fake CLI saw it: accepted for the step that lists it, refused
    // for the step that does not.
    let stderr = std::fs::read_to_string(rec_dir.join("stderr.log"))?;
    assert!(stderr.contains("tool submit_output: HTTP 200"), "{stderr}");
    assert!(stderr.contains("tool submit_output: HTTP 403"), "{stderr}");
    // The handed-in output is the step's output and the next step's input; the CLI's own
    // reply is not. The step without the tool keeps its text answer.
    let spec_turn = done.turns.first().ok_or("spec turn")?;
    let summaries: Vec<&str> = (spec_turn.outputs.iter())
        .map(|o| o.summary.as_str())
        .collect();
    assert_eq!(summaries, ["Spec handed in through the tool."]);
    let plan_turn = done.turns.get(1).ok_or("plan turn")?;
    let summaries: Vec<&str> = (plan_turn.outputs.iter())
        .map(|o| o.summary.as_str())
        .collect();
    assert_eq!(summaries, ["Plan written as text."]);
    let runs = read_recorded_invocations(&rec_dir)?;
    let plan_run = (runs.iter())
        .find(|r| r["nodeId"] == "node_plan")
        .ok_or("node_plan run")?;
    let plan_stdin = plan_run["stdin"].as_str().unwrap_or_default();
    assert!(
        plan_stdin.contains("Spec handed in through the tool.")
            && !plan_stdin.contains("I handed in my output."),
        "{plan_stdin}"
    );

    // Only the decision handed in through the granted tool is listed.
    let listed: SessionDecisionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/decisions"),
        None,
    )
    .await?;
    let decided: Vec<(&str, &str, Option<&str>)> = (listed.decisions.iter())
        .map(|r| {
            let rationale = r.rationale.as_deref();
            (r.node_id.as_str(), r.summary.as_str(), rationale)
        })
        .collect();
    assert_eq!(
        decided,
        [(
            "node_spec",
            "Chose REST over GraphQL",
            Some("The brief left it open.")
        )]
    );
    assert_eq!(listed.decisions[0].turn_id, spec_turn.id);

    d.shutdown().await;
    Ok(())
}

/// `git -C dir args` (no global or system config): its output, trimmed.
fn git_read(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?} failed: {out:?}").into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A whole step (no card) of two agents, as the shipped spec step: the workspace Input feeds
/// the PM, the PM's text and workspace feed the Architect. The PM writes `pre-ask-notes.txt`
/// and asks once; answered, it writes `spec.md` (failing instead while `<root>/pm-ok` is
/// missing), and the Architect writes `architecture.md`. Returns the daemon, the session and
/// the workspace once the session waits for the answer.
async fn ask_resume_session(
    root: &Path,
    pm_ok: bool,
) -> TestResult<(RunningDaemon, Session, PathBuf, PathBuf)> {
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;
    let ok_marker = root.join("pm-ok");
    if pm_ok {
        std::fs::write(&ok_marker, "")?;
    }
    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        format!(
            r"export function decide({{ nodeId, stdin, fs }}) {{
  const answered = stdin.includes('## Answers to your questions');
  if (nodeId === 'node_pm' && !answered) {{
    return {{ env: {{
      FAKE_CLI_PRE_ASK_FILE: 'pre-ask-notes.txt',
      FAKE_CLI_PRE_ASK_CONTENT: 'draft before asking\n',
      FAKE_CLI_ASK_USER_JSON: JSON.stringify({{ questions: [{{
        question: 'Which page should the site open on?',
        why: 'The specification depends on it.',
        choices: ['Landing page', 'Shop'],
        default_answer: 'Landing page',
      }}] }}),
    }} }};
  }}
  if (nodeId === 'node_pm' && !fs.existsSync('{ok}')) {{
    return {{ env: {{ FAKE_CLI_EXIT_CODE: '1', FAKE_CLI_NO_DELIVERABLE: '1',
      FAKE_CLI_RESULT_TEXT: 'The CLI stopped.' }} }};
  }}
  if (nodeId === 'node_pm') {{
    return {{ env: {{ FAKE_CLI_DELIVERABLE: 'spec.md', FAKE_CLI_DELIVERABLE_CONTENT: '# Spec\n',
      FAKE_CLI_RESULT_TEXT: 'Spec written.' }} }};
  }}
  return {{ env: {{ FAKE_CLI_DELIVERABLE: 'architecture.md',
    FAKE_CLI_DELIVERABLE_CONTENT: '# Architecture\n', FAKE_CLI_RESULT_TEXT: 'Designed.' }} }};
}}
",
            ok = ok_marker.display()
        ),
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;
    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let text = json!({ "kind": "text", "expected_files": [] });
    let pm = create_worker_agent(&d, "Product Lead", text.clone()).await?;
    let arch = create_worker_agent(&d, "Systems Architect", text).await?;
    let agent = |node: &str, label: &str, id: &AgentId, x: f64| {
        json!({ "node_id": node, "label": label, "agent_id": id, "turn_id": "stp_spec",
            "output_kind": "Text", "position": { "x": x, "y": 0.0 } })
    };
    let edge = |id: &str, from: (&str, &str), to: (&str, &str)| {
        json!({ "id": id, "from_node": from.0, "from_port": from.1, "to_node": to.0,
            "to_port": to.1, "kind": "Forward", "interaction": "OutputHandoff" })
    };
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_ask_resume",
        "name": "Ask Resume Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 600.0, "y": 0.0 } },
        "turns": [{
            "id": "stp_spec",
            "order_index": 1,
            "title": "Specification",
            "description": "",
            "output_kind": "Text",
            "output_name": "spec"
        }],
        "inputs": [{
            "node_id": "input-workspace",
            "label": "Workspace",
            "media_kind": "Workspace",
            "value": { "Workspace": { "repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD",
                "diff_asset": null } },
            "turn_id": null,
            "position": { "x": 0.0, "y": 120.0 }
        }],
        "agents": [agent("node_pm", "PM", &pm, 200.0), agent("node_arch", "Architect", &arch, 400.0)],
        "loops": [],
        "connections": [
            edge("e1", ("start", "out"), ("node_pm", "prompt")),
            edge("e2", ("input-workspace", "out"), ("node_pm", "workspace")),
            edge("e3", ("node_pm", "text"), ("node_arch", "prompt")),
            edge("e4", ("node_pm", "workspace"), ("node_arch", "workspace"))
        ]
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        &d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;
    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "AskResumeProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_ask_resume",
            "title": "Ask Resume Session",
            "brief": "Make a small web page.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    let (session, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    Ok((d, session, ws_dir, rec_dir))
}

/// Answers the session's one pending question with its first choice.
async fn answer_the_question(d: &RunningDaemon, sid: &str) -> TestResult {
    let asked: SessionQuestionsResponse = send_json(
        d,
        Method::GET,
        &format!("/api/sessions/{sid}/questions"),
        None,
    )
    .await?;
    let question = asked.questions.first().ok_or("no question")?;
    let _: AnswerQuestionsResponse = send_json(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/questions/answer"),
        Some(
            json!({ "answers": [{ "question_id": question.id, "mode": "choice",
            "answer": "Landing page" }] }),
        ),
    )
    .await?;
    Ok(())
}

/// The last recorded run of `node` that was handed the answers: it must have started in a
/// worktree that already held the work its node did before asking.
fn last_answered_run(rec_dir: &Path, node: &str) -> TestResult<Value> {
    let recorded = read_recorded_invocations(rec_dir)?;
    let answered = recorded.into_iter().rev().find(|r| {
        r["nodeId"] == node
            && r["stdin"]
                .as_str()
                .is_some_and(|s| s.contains("## Answers to your questions"))
    });
    answered.ok_or_else(|| format!("no answered run of {node}").into())
}

/// The incident of a whole step whose PM asked: the work it did before asking goes on the
/// session branch, the answer goes to its next run, which starts from that branch's tip (the
/// workspace Input the asking run finished is handed on from there), and the step's work is
/// put on the session branch with the pre-ask work kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_step_resumes_from_the_session_branch_and_delivers_onto_it() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, session, ws_dir, rec_dir) = ask_resume_session(&root, true).await?;
    let sid = session.id.as_str().to_owned();
    let branch = flow_contracts::session_branch_name(&session.id);
    let pre_ask = format!("{branch}:pre-ask-notes.txt");
    assert_eq!(
        git_read(&ws_dir, &["show", &pre_ask])?,
        "draft before asking"
    );

    answer_the_question(&d, &sid).await?;
    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed || s.status == SessionStatus::Failed
    })
    .await?;
    let turn = done.turns.first().ok_or("no turn")?;
    let said: Vec<&str> = turn.activity.iter().map(|a| a.text.as_str()).collect();
    assert_eq!(done.status, SessionStatus::Completed, "{said:?}");
    assert!(
        said.contains(&"PM runs again with the answer to its question"),
        "{said:?}"
    );
    assert!(!said.iter().any(|t| t.contains("not put on")), "{said:?}");
    let rerun = last_answered_run(&rec_dir, "node_pm")?;
    assert_eq!(rerun["preExistingNote"], "draft before asking\n", "{rerun}");
    assert!(
        rerun["stdin"]
            .as_str()
            .is_some_and(|s| s.contains("Landing page")),
        "{rerun}"
    );
    for (file, text) in [
        ("pre-ask-notes.txt", "draft before asking"),
        ("spec.md", "# Spec"),
        ("architecture.md", "# Architecture"),
    ] {
        assert_eq!(
            git_read(&ws_dir, &["show", &format!("{branch}:{file}")])?,
            text
        );
    }
    // ENGINE2 review, minor 4 and 6: what a delivery brings from the session branch is the
    // agents' own work in order, with no merge commit (the question's and the step's snapshots
    // are one chain) and no commit that changes nothing.
    let first = git_read(&ws_dir, &["rev-list", "--max-parents=0", &branch])?;
    let range = format!("{first}..{branch}");
    let log = git_read(
        &ws_dir,
        &["log", "--format=%h <- %p | %s", "--stat", &range],
    )?;
    assert_ne!(log, "", "the step's work is on {branch}");
    let merges = git_read(&ws_dir, &["rev-list", "--merges", &range])?;
    assert_eq!(merges, "", "{log}");
    for commit in git_read(&ws_dir, &["rev-list", &range])?.lines() {
        let changed = ["diff-tree", "--no-commit-id", "--name-only", "-r", commit];
        assert_ne!(git_read(&ws_dir, &changed)?, "", "an empty commit:\n{log}");
    }
    d.shutdown().await;
    Ok(())
}

/// After the answer the PM's run fails: the step fails, the Architect, which never started, is
/// not reported as failed, and a retry runs the step again from the session branch's tip and
/// puts its work on that branch, the pre-ask work kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_step_after_an_answer_retries_onto_the_session_branch() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, session, ws_dir, rec_dir) = ask_resume_session(&root, false).await?;
    let sid = session.id.as_str().to_owned();
    let branch = flow_contracts::session_branch_name(&session.id);

    answer_the_question(&d, &sid).await?;
    let (failed, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::Failed)
    })
    .await?;
    let turn = failed.turns.first().ok_or("no turn")?;
    let status_of = |name: &str| {
        (turn.agents.iter())
            .find(|a| a.agent_name == name)
            .map(|a| (a.status, a.duration_ms))
    };
    assert_eq!(
        status_of("Product Lead").map(|s| s.0),
        Some(TurnStatus::Failed)
    );
    assert_eq!(
        status_of("Systems Architect"),
        Some((TurnStatus::Pending, 0)),
        "an agent that never started is not failed: {:?}",
        turn.agents
    );

    std::fs::write(root.join("pm-ok"), "")?;
    let retry = format!("/api/sessions/{sid}/turns/{}/retry", turn.id);
    let (status, body) = send_raw(&d, Method::POST, &retry, Some(json!({}))).await?;
    assert!(status.is_success(), "{status}: {body}");
    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed
    })
    .await?;
    let turn = done.turns.first().ok_or("no turn")?;
    assert!(
        turn.agents.iter().all(|a| a.status == TurnStatus::Done),
        "{:?}",
        turn.agents
    );
    let rerun = last_answered_run(&rec_dir, "node_pm")?;
    assert_eq!(rerun["preExistingNote"], "draft before asking\n", "{rerun}");
    for (file, text) in [
        ("pre-ask-notes.txt", "draft before asking"),
        ("spec.md", "# Spec"),
        ("architecture.md", "# Architecture"),
    ] {
        assert_eq!(
            git_read(&ws_dir, &["show", &format!("{branch}:{file}")])?,
            text
        );
    }
    d.shutdown().await;
    Ok(())
}

/// One step whose agents (`nodes`, `(node id, label)`) all start side by side from the start
/// and the workspace Input, each one deciding what it does from `dispatch` (the scripted fake
/// CLI's `decide`). Returns the daemon, the session and the workspace once the session waits
/// for an answer.
async fn side_by_side_session(
    root: &Path,
    dispatch: &str,
    nodes: &[(&str, &str)],
) -> TestResult<(RunningDaemon, Session, PathBuf)> {
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;
    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(&dispatch_js, dispatch)?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;
    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let text = json!({ "kind": "text", "expected_files": [] });
    let edge = |id: String, from: (&str, &str), to: (&str, &str)| {
        json!({ "id": id, "from_node": from.0, "from_port": from.1, "to_node": to.0,
            "to_port": to.1, "kind": "Forward", "interaction": "OutputHandoff" })
    };
    let (mut agents, mut connections) = (Vec::new(), Vec::new());
    for (at, (node, label)) in nodes.iter().enumerate() {
        let id = create_worker_agent(&d, label, text.clone()).await?;
        let y = 200.0 * f64::from(u32::try_from(at)?);
        agents.push(json!({ "node_id": node, "label": label, "agent_id": id,
            "turn_id": "stp_spec", "output_kind": "Text", "position": { "x": 200.0, "y": y } }));
        connections.push(edge(
            format!("p_{node}"),
            ("start", "out"),
            (node, "prompt"),
        ));
        connections.push(edge(
            format!("w_{node}"),
            ("input-workspace", "out"),
            (node, "workspace"),
        ));
    }
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_side_by_side",
        "name": "Side By Side Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 600.0, "y": 0.0 } },
        "turns": [{ "id": "stp_spec", "order_index": 1, "title": "Specification",
            "description": "", "output_kind": "Text", "output_name": "spec" }],
        "inputs": [{
            "node_id": "input-workspace",
            "label": "Workspace",
            "media_kind": "Workspace",
            "value": { "Workspace": { "repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD",
                "diff_asset": null } },
            "turn_id": null,
            "position": { "x": 0.0, "y": 120.0 }
        }],
        "agents": agents,
        "loops": [],
        "connections": connections
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let graph = Some(serde_json::to_value(graph)?);
    let _: Value = send_json(&d, Method::POST, "/api/flows", graph).await?;
    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "SideBySideProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_side_by_side",
            "title": "Side By Side Session",
            "brief": "Make a small web page.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    let (session, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    Ok((d, session, ws_dir))
}

/// What a writer node does: asks once (after writing `pre-ask-notes.txt` when `pre_ask`),
/// then, answered, writes `spec.md`. A node named `node_a_reader` only reads, or writes
/// `reader-notes.txt` of its own when `reader_notes`.
fn asking_writer(pre_ask: bool, reader_notes: bool) -> String {
    let pre = if pre_ask {
        "FAKE_CLI_SLEEP_MS: '5000', FAKE_CLI_PRE_ASK_FILE: 'pre-ask-notes.txt',
      FAKE_CLI_PRE_ASK_CONTENT: 'draft before asking\\n',"
    } else {
        ""
    };
    let reader = if reader_notes {
        "FAKE_CLI_DELIVERABLE: 'reader-notes.txt', FAKE_CLI_DELIVERABLE_CONTENT: 'read\\n'"
    } else {
        "FAKE_CLI_NO_DELIVERABLE: '1'"
    };
    format!(
        r"export function decide({{ nodeId, stdin }}) {{
  const answered = stdin.includes('## Answers to your questions');
  if (nodeId === 'node_a_reader') {{
    return {{ env: {{ {reader}, FAKE_CLI_RESULT_TEXT: 'Read it.' }} }};
  }}
  if (!answered) {{
    return {{ env: {{
      {pre}
      FAKE_CLI_NO_DELIVERABLE: '1',
      FAKE_CLI_ASK_USER_JSON: JSON.stringify({{ questions: [{{
        question: 'Which page should the site open on?',
        why: 'The specification depends on it.',
        choices: ['Landing page', 'Shop'],
        default_answer: 'Landing page',
      }}] }}),
    }} }};
  }}
  return {{ env: {{ FAKE_CLI_DELIVERABLE: 'spec.md', FAKE_CLI_DELIVERABLE_CONTENT: '# Spec\n',
    FAKE_CLI_RESULT_TEXT: 'Spec written.' }} }};
}}
"
    )
}

/// An agent that asks before writing anything leaves the session branch where it was; once
/// answered, its work goes on the branch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_that_wrote_nothing_leaves_the_session_branch_as_it_was() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let nodes = [("node_c_writer", "Writer")];
    let (d, session, ws_dir) =
        side_by_side_session(&root, &asking_writer(false, false), &nodes).await?;
    let branch = flow_contracts::session_branch_name(&session.id);
    assert_eq!(
        git_read(&ws_dir, &["rev-parse", &branch])?,
        git_read(&ws_dir, &["rev-parse", "main"])?,
        "nothing was put on the branch before the answer"
    );
    let sid = session.id.as_str().to_owned();
    answer_the_question(&d, &sid).await?;
    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed || s.status == SessionStatus::Failed
    })
    .await?;
    assert_eq!(done.status, SessionStatus::Completed, "{:?}", done.turns);
    let spec = git_read(&ws_dir, &["show", &format!("{branch}:spec.md")])?;
    d.shutdown().await;
    assert_eq!(spec, "# Spec");
    Ok(())
}

/// A reader that writes `reader-notes.txt` runs beside a writer that writes `pre-ask-notes.txt`
/// and asks; after the answer the writer writes `spec.md`. All three files are on the session
/// branch. The answered step runs again whole from the branch the question moved, so no
/// snapshot here is behind its tip: the fold's guard for one is tested by `git_merge`'s
/// `a_sibling_snapshot_behind_the_tip_never_drops_the_tips_work`, which fails without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_beside_an_asking_writer_keeps_the_work_before_the_question() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let nodes = [("node_a_reader", "Reader"), ("node_c_writer", "Writer")];
    let (d, session, ws_dir) =
        side_by_side_session(&root, &asking_writer(true, true), &nodes).await?;
    let branch = flow_contracts::session_branch_name(&session.id);
    let before = git_read(&ws_dir, &["show", &format!("{branch}:pre-ask-notes.txt")])?;
    assert_eq!(before, "draft before asking");
    let sid = session.id.as_str().to_owned();
    answer_the_question(&d, &sid).await?;
    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed || s.status == SessionStatus::Failed
    })
    .await?;
    assert_eq!(done.status, SessionStatus::Completed, "{:?}", done.turns);
    let kept = git_read(&ws_dir, &["ls-tree", "--name-only", &branch])?;
    d.shutdown().await;
    assert!(
        kept.contains("pre-ask-notes.txt"),
        "the work before the question: {kept}"
    );
    assert!(kept.contains("spec.md"), "{kept}");
    assert!(
        kept.contains("reader-notes.txt"),
        "the reader's own work: {kept}"
    );
    Ok(())
}

/// ENGINE2 review, major 2 (probe B): one step, three agents. Upstream writes `draft.md`.
/// After it, side by side on its work: Writer removes `draft.md` and writes `spec.md`; Reader
/// changes nothing. The file the Writer removed is not on the session branch, and no merge
/// commit is made for the Reader, which added nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_removed_by_a_later_agent_stays_removed_on_the_session_branch() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data_dir, bin_dir, rec_dir, ws_dir) = (
        root.join("data"),
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
    );
    for d in [&data_dir, &bin_dir, &rec_dir] {
        std::fs::create_dir_all(d)?;
    }
    init_git_repo(&ws_dir)?;
    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        r"export function decide({ nodeId, cwd, fs, path }) {
  if (nodeId === 'node_u') {
    return { env: { FAKE_CLI_DELIVERABLE: 'draft.md', FAKE_CLI_DELIVERABLE_CONTENT: 'draft\n',
      FAKE_CLI_RESULT_TEXT: 'Drafted.' } };
  }
  if (nodeId === 'node_a_reader') {
    return { env: { FAKE_CLI_NO_DELIVERABLE: '1', FAKE_CLI_RESULT_TEXT: 'Read it.' } };
  }
  const had = fs.existsSync(path.join(cwd, 'draft.md'));
  fs.rmSync(path.join(cwd, 'draft.md'), { force: true });
  return { env: { FAKE_CLI_DELIVERABLE: 'spec.md',
    FAKE_CLI_DELIVERABLE_CONTENT: '# Spec (draft seen: ' + had + ')\n',
    FAKE_CLI_RESULT_TEXT: 'Spec written.' } };
}
",
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;
    let d = boot_daemon(&data_dir, &bin_dir).await?;
    let text = json!({ "kind": "text", "expected_files": [] });
    let edge = |id: &str, from: (&str, &str), to: (&str, &str)| {
        json!({ "id": id, "from_node": from.0, "from_port": from.1, "to_node": to.0,
            "to_port": to.1, "kind": "Forward", "interaction": "OutputHandoff" })
    };
    let mut agents = Vec::new();
    for (at, (node, label)) in [
        ("node_u", "Upstream"),
        ("node_a_reader", "Reader"),
        ("node_c_writer", "Writer"),
    ]
    .iter()
    .enumerate()
    {
        let id = create_worker_agent(&d, label, text.clone()).await?;
        let y = 200.0 * f64::from(u32::try_from(at)?);
        agents.push(json!({ "node_id": node, "label": label, "agent_id": id,
            "turn_id": "stp_spec", "output_kind": "Text", "position": { "x": 200.0, "y": y } }));
    }
    let connections = vec![
        edge("p_u", ("start", "out"), ("node_u", "prompt")),
        edge("w_u", ("input-workspace", "out"), ("node_u", "workspace")),
        edge("p_r", ("node_u", "text"), ("node_a_reader", "prompt")),
        edge(
            "w_r",
            ("node_u", "workspace"),
            ("node_a_reader", "workspace"),
        ),
        edge("p_w", ("node_u", "text"), ("node_c_writer", "prompt")),
        edge(
            "w_w",
            ("node_u", "workspace"),
            ("node_c_writer", "workspace"),
        ),
    ];
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_probe_removed",
        "name": "Probe Removed",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 600.0, "y": 0.0 } },
        "turns": [{ "id": "stp_spec", "order_index": 1, "title": "Specification",
            "description": "", "output_kind": "Text", "output_name": "spec" }],
        "inputs": [{
            "node_id": "input-workspace",
            "label": "Workspace",
            "media_kind": "Workspace",
            "value": { "Workspace": { "repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD",
                "diff_asset": null } },
            "turn_id": null,
            "position": { "x": 0.0, "y": 120.0 }
        }],
        "agents": agents,
        "loops": [],
        "connections": connections
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let graph = Some(serde_json::to_value(graph)?);
    let _: Value = send_json(&d, Method::POST, "/api/flows", graph).await?;
    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "ProbeProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_probe_removed",
            "title": "Probe Session",
            "brief": "Make a small web page.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    let branch = flow_contracts::session_branch_name(&session.id);
    let (done, _) = wait_session(&d, &ws_dir, &sid, |s, _| {
        s.status == SessionStatus::Completed || s.status == SessionStatus::Failed
    })
    .await?;
    assert_eq!(done.status, SessionStatus::Completed, "{:?}", done.turns);
    let kept = git_read(&ws_dir, &["ls-tree", "--name-only", &branch])?;
    let spec = git_read(&ws_dir, &["show", &format!("{branch}:spec.md")])?;
    let log = git_read(&ws_dir, &["log", "--format=%h <- %p | %s", &branch])?;
    d.shutdown().await;
    assert!(
        !kept.contains("draft.md"),
        "draft.md is back on {branch}: files [{}], spec.md says [{spec}], history:\n{log}",
        kept.replace('\n', ", ")
    );
    assert!(
        !log.contains("Combine"),
        "a merge commit for a reader:\n{log}"
    );
    Ok(())
}
