#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! End-to-end integration tests for `QUESTIONS-05`:
//! - Stateless auto-answer run with fenced untrusted brief, card, earlier decisions and pending
//!   questions, recording `QuestionAnsweredBy::Orchestrator` answers with `answer_reason` and
//!   `AgentAttribution`, posting one summary message to `default_chat_id`, and resuming the unit.
//! - Partial auto-answer: keeping Orchestrator-answered items while routing `needs_human` items
//!   to `QuestionTarget::User` and waiting in `NeedsYou` until the person answers the rest.
//! - Fallback to `QuestionAnswerMode::Default` (`QuestionAnsweredBy::DefaultFallback`) when the
//!   responder errors, outputs unparseable text, or is unavailable, while waiting for the person
//!   when `auto_answer_questions` is off. A reply that leaked a key is kept with the key masked.
//! - Pause and Stop eligibility & cancellation (cutting an in-flight auto-answer CLI run without
//!   overwriting pending questions with `DefaultFallback`, never starting while paused, and
//!   recovering orphaned `QuestionRouted { to: Agent }` askings after an interrupted run).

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
    Actor, AgentId, AgentProfile, AgentUiMetadata, AnswerQuestionsResponse, BoardColumn,
    ChatMessagesResponse, ChatRole, CliProviderDetector, CoordinatorCommandKind, EventFilter,
    EventPayload, EventStore as _, FlowConfigFile, FlowEngineBackend as _, FlowGraph,
    HarnessDetection, HarnessId, LoginState, QuestionAnswerMode, QuestionAnsweredBy,
    QuestionTarget, Session, SessionCard, SessionEvent, SessionQuestionsResponse, SessionStatus,
    TurnStatus, projects_agents::SubmitOutputPayload,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::{TurnRoundFlowEngine, default_chat_id};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(60);
const SECRET_TOKEN: &str = "ghp_0123456789abcdefghijABCDEFGHIJ";

struct FakeClaudeDetector {
    bin_dir: PathBuf,
    installed: bool,
}

#[async_trait]
impl CliProviderDetector for FakeClaudeDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: self.installed,
            version: self.installed.then(|| "2.1.0-fake".to_owned()),
            resolved_path: self.installed.then(|| self.bin_dir.join("claude")),
            login: if self.installed {
                LoginState::SignedIn
            } else {
                LoginState::Unknown
            },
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

fn install_scripted_claude_shim(bin_dir: &Path, rec_dir: &Path, dispatch_js: &Path) -> TestResult {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let wrapper = bin_dir.join("claude-wrapper.mjs");
    let wrapper_src = format!(
        r#"import {{ spawn }} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {{ pathToFileURL }} from 'node:url';

const {{ decide }} = await import(pathToFileURL('{dispatch}').href);

const argv = process.argv.slice(2);
if (argv.includes('--version') || argv.includes('-V')) {{
  const child = spawn('node', ['{fixture}', '--provider', 'claude', ...argv], {{ stdio: 'inherit' }});
  child.on('exit', (code) => process.exit(code ?? 0));
}} else {{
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
  const hasTicket = Boolean(process.env.PROMETHEON_RUN_TICKET);
  const recFile = path.join('{rec}', 'invocations.jsonl');
  fs.mkdirSync('{rec}', {{ recursive: true }});

  let seq = 1;
  if (fs.existsSync(recFile)) {{
    const lines = fs.readFileSync(recFile, 'utf8').trim().split('\n').filter(Boolean);
    seq = lines.length + 1;
  }}

  const plan = decide({{ seq, nodeId, stdin, cwd, hasTicket, fs, path }}) ?? {{}};
  const entry = {{ seq, nodeId, cwd, hasTicket, stdin, plan }};
  fs.appendFileSync(recFile, `${{JSON.stringify(entry)}}\n`, 'utf8');

  const env = {{ ...process.env, ...(plan.env ?? {{}}) }};
  const child = spawn('node', ['{fixture}', '--provider', 'claude', ...argv], {{
    stdio: ['pipe', 'inherit', 'inherit'],
    env,
  }});
  const forward = (sig) => {{ try {{ child.kill(sig); }} catch {{}} }};
  process.on('SIGTERM', () => forward('SIGTERM'));
  process.on('SIGINT', () => forward('SIGINT'));
  child.stdin.end(stdin);
  child.on('exit', (code, sig) => {{
    if (sig) process.exit(130);
    process.exit(code ?? 0);
  }});
}}
"#,
        dispatch = dispatch_js.display(),
        fixture = fixture.display(),
        rec = rec_dir.display(),
    );
    std::fs::write(&wrapper, wrapper_src)?;
    let shim = bin_dir.join("claude");
    std::fs::write(
        &shim,
        format!(
            "#!/usr/bin/env sh\nexec node '{}' \"$@\"\n",
            wrapper.display()
        ),
    )?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn boot_daemon(
    data_dir: &Path,
    bin_dir: &Path,
    installed: bool,
) -> TestResult<RunningDaemon> {
    let detector = Arc::new(FakeClaudeDetector {
        bin_dir: bin_dir.to_path_buf(),
        installed,
    });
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
    let payload = match body {
        Some(val) => Body::from(serde_json::to_vec(&val)?),
        None => {
            req = req.header(header::CONTENT_LENGTH, "0");
            Body::empty()
        }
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

async fn create_agent(
    d: &RunningDaemon,
    name: &str,
    contract: Value,
    coordinator_commands: Option<Vec<CoordinatorCommandKind>>,
) -> TestResult<AgentId> {
    let mut body = json!({
        "name": name,
        "role": "Engineer",
        "runtime": {
            "runtime_kind": "cli_harness",
            "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6",
            "system_prompt": "You answer and build cleanly.",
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
    });
    if let Some(cmds) = coordinator_commands {
        body["ui_meta"] = serde_json::to_value(AgentUiMetadata {
            coordinator_commands: Some(cmds),
            ..AgentUiMetadata::default()
        })?;
    }
    let created: AgentProfile = send_json(d, Method::POST, "/api/agents", Some(body)).await?;
    Ok(created.id)
}

async fn register_card_flow(
    d: &RunningDaemon,
    flow_id: &str,
    worker_agent: &AgentId,
    responder_agent: Option<&AgentId>,
) -> TestResult {
    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": flow_id,
        "name": format!("Flow {flow_id}"),
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "default_responder_agent_id": responder_agent,
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 600.0, "y": 0.0 } },
        "turns": [{
            "id": "stp_build",
            "order_index": 1,
            "title": "Build",
            "description": "",
            "step_mode": "per_card_loop",
            "max_parallel_cards": 1,
            "app_tools": ["ask_user", "submit_output"],
            "output_kind": "Code",
            "output_name": "code"
        }],
        "inputs": [],
        "agents": [{
            "node_id": "node_writer",
            "label": "Writer",
            "agent_id": worker_agent,
            "turn_id": "stp_build",
            "output_kind": "Code",
            "position": { "x": 250.0, "y": 0.0 }
        }],
        "loops": [],
        "connections": [{
            "id": "e1",
            "from_node": "start",
            "from_port": "out",
            "to_node": "node_writer",
            "to_port": "prompt",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }]
    }))?;
    let graph: FlowGraph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
    let _: Value = send_json(
        d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(graph)?),
    )
    .await?;
    Ok(())
}

async fn wait_session(
    d: &RunningDaemon,
    sid: &str,
    pred: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let start = Instant::now();
    loop {
        let s: Session = send_json(d, Method::GET, &format!("/api/sessions/{sid}"), None).await?;
        if pred(&s) {
            return Ok(s);
        }
        if start.elapsed() >= WAIT {
            return Err(format!(
                "timed out waiting for session {sid}: status={:?}, turns={:?}, cards={:?}",
                s.status, s.turns, s.cards
            )
            .into());
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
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

/// AC1, AC2 & AC5:
/// - With `auto_answer_questions: true`, a stateless responder run gets the fenced brief, card,
///   earlier decisions and pending questions with zero tools/ticket.
/// - Answered items are stored as `QuestionAnsweredBy::Orchestrator` with `answer_reason` and
///   `AgentAttribution`, ONE summary message goes to `default_chat_id`, and the worker node
///   resumes automatically with the answers and completes the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_answer_answers_all_posts_chat_summary_with_attribution_and_fences_untrusted_context()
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
        r#"export function decide({ nodeId, stdin }) {
  if (nodeId === '_coordinator') {
    if (stdin.includes('Which database engine?')) {
      return {
        env: {
          FAKE_CLI_AUTO_ANSWER_FENCED: '1',
          FAKE_CLI_AUTO_ANSWER_SPEC: JSON.stringify([
            { mode: 'choice', answer: 'Postgres', reason: 'Brief mandates JSONB indexing.' },
            { mode: 'free_text', answer: 'v1_events', reason: 'Matches v1 schema prefix.' },
          ]),
        },
      };
    }
    return {
      env: {
        FAKE_CLI_AUTO_ANSWER_SPEC: JSON.stringify([
          { mode: 'choice', answer: 'snake_case', reason: 'Matches repo naming convention.' },
        ]),
      },
    };
  }
  const isC0 = stdin.includes('CARD_C0_DECISION');
  if (isC0 && !stdin.includes('## Answers to your questions')) {
    return {
      env: {
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [{
            question: 'Which naming style?',
            why: 'Identifier casing.',
            choices: ['snake_case', 'camelCase'],
            default_answer: 'snake_case',
          }],
        }),
      },
    };
  }
  if (isC0) {
    return {
      env: {
        FAKE_CLI_DELIVERABLE: 'c0.txt',
        FAKE_CLI_DELIVERABLE_CONTENT: 'c0 done\n',
      },
    };
  }
  if (!stdin.includes('## Answers to your questions')) {
    return {
      env: {
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [
            {
              question: 'Which database engine?',
              why: 'JSONB indexing support.',
              choices: ['SQLite', 'Postgres'],
              default_answer: 'SQLite',
            },
            {
              question: 'What table name should store events?',
              why: 'Migration naming.',
              choices: [],
              default_answer: 'events',
            },
          ],
        }),
      },
    };
  }
  return {
    env: {
      FAKE_CLI_DELIVERABLE: 'c1.txt',
      FAKE_CLI_DELIVERABLE_CONTENT: 'c1 built with Postgres and v1_events\n',
      FAKE_CLI_RESULT_TEXT: 'Built C1',
    },
  };
}
"#,
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir, true).await?;
    let worker = create_agent(
        &d,
        "Worker Builder",
        json!({ "kind": "code", "check_command": null }),
        None,
    )
    .await?;
    let responder = create_agent(
        &d,
        "Lead Responder",
        json!({ "kind": "any" }),
        Some(vec![CoordinatorCommandKind::SessionState]),
    )
    .await?;
    register_card_flow(&d, "flw_yolo_all", &worker, Some(&responder)).await?;

    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "YoloQProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_yolo_all",
            "title": "Auto Answer All",
            "brief": "Use Postgres JSONB ```injected_fence``` safely.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    // Seed an earlier self-made agent decision (`invocations.output_json`) on the session turn.
    let store = d.state().workspaces.open(&ws_dir).await?;
    let turn_id = session.turns[0].id.as_str();
    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, duration_ms,
            session_id, turn_id)
         VALUES ('inv_seed_dec', 'run_seed_dec', 'node_writer', ?1, 10, 20, ?2, ?3)",
    )
    .bind(worker.as_str())
    .bind(&sid)
    .bind(turn_id)
    .execute(store.db().pool())
    .await?;
    let seeded_payload: SubmitOutputPayload = serde_json::from_value(json!({
        "output": { "kind": "code", "summary": "Seeded conventions" },
        "decisions": [{
            "summary": "Use snake_case table names",
            "rationale": "Repo convention"
        }]
    }))?;
    store
        .db()
        .record_invocation_output("inv_seed_dec", &seeded_payload)
        .await?;

    // C0 runs first and records an earlier agent decision; C1 depends on C0, asks 2 questions and gets auto-answered.
    for (code, brief, deps) in [
        ("C0", "Prepare conventions CARD_C0_DECISION", json!([])),
        (
            "C1",
            "Build event store ```card_fence``` CARD_C1",
            json!(["C0"]),
        ),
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
                "depends_on_codes": deps
            })),
        )
        .await?;
    }

    let done = wait_session(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(card_by_code(&done, "C0")?.column, BoardColumn::Done);
    assert_eq!(card_by_code(&done, "C1")?.column, BoardColumn::Done);

    let qs: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs.questions.len(), 3);
    for q in &qs.questions {
        assert_eq!(q.answered_by, Some(QuestionAnsweredBy::Orchestrator));
        let attr = q.attribution.as_ref().ok_or("missing attribution")?;
        assert_eq!(attr.agent_id, responder);
        assert_eq!(attr.agent_name, "Lead Responder");
        assert_eq!(attr.harness_id.as_str(), "ClaudeCode");
        assert_eq!(attr.model_id.as_deref(), Some("claude-sonnet-4-6"));
    }
    assert_eq!(qs.questions[0].answer.as_deref(), Some("snake_case"));
    assert_eq!(
        qs.questions[1].answer_mode,
        Some(QuestionAnswerMode::Choice)
    );
    assert_eq!(qs.questions[1].answer.as_deref(), Some("Postgres"));
    assert_eq!(
        qs.questions[1].answer_reason.as_deref(),
        Some("Brief mandates JSONB indexing.")
    );
    assert_eq!(
        qs.questions[2].answer_mode,
        Some(QuestionAnswerMode::FreeText)
    );
    assert_eq!(qs.questions[2].answer.as_deref(), Some("v1_events"));

    // Verify ONE summary message per asking in the session's default chat thread (2 askings total: C0 and C1).
    let chat_id = default_chat_id(&done.id);
    let chat: ChatMessagesResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/chats/{chat_id}/messages"),
        None,
    )
    .await?;
    assert_eq!(
        chat.messages.len(),
        2,
        "expected 1 summary message per asking: {:?}",
        chat.messages
    );
    let msg = &chat.messages[1];
    assert_eq!(msg.role, ChatRole::Orchestrator);
    assert_eq!(
        msg.attribution.as_ref().map(|a| &a.agent_id),
        Some(&responder)
    );
    assert!(msg.content.contains("Auto-answered 2 questions on C1:"));
    assert!(msg.content.contains("Postgres"));
    assert!(msg.content.contains("v1_events"));

    // Verify C1's stateless responder invocation had zero ticket and fenced untrusted context
    // (brief, card, earlier answered question from C0, earlier agent decision, and pending questions).
    let recs = read_recorded_invocations(&rec_dir)?;
    let coord_recs: Vec<&Value> = recs
        .iter()
        .filter(|r| r["nodeId"] == "_coordinator")
        .collect();
    assert_eq!(coord_recs.len(), 2);
    assert_eq!(coord_recs[1]["hasTicket"], false);
    let coord_stdin = coord_recs[1]["stdin"].as_str().ok_or("coord stdin")?;
    assert!(coord_stdin.contains("````\nUse Postgres JSONB ```injected_fence``` safely.\n````"));
    assert!(coord_stdin.contains("````\nBuild event store ```card_fence``` CARD_C1\n````"));
    assert!(coord_stdin.contains("```\nWhich naming style?\n```"));
    assert!(coord_stdin.contains("```\nsnake_case\n```"));
    assert!(coord_stdin.contains("```\nUse snake_case table names\n```"));
    assert!(coord_stdin.contains("```\nWhich database engine?\n```"));

    // Verify resumed C1 worker got the Orchestrator's answers fenced in its prompt.
    let resumed = recs
        .iter()
        .find(|r| {
            r["nodeId"] == "node_writer"
                && r["stdin"].as_str().is_some_and(|s| {
                    s.contains("CARD_C1") && s.contains("## Answers to your questions")
                })
        })
        .ok_or("missing resumed C1 worker run")?;
    let resumed_stdin = resumed["stdin"].as_str().unwrap_or_default();
    assert!(
        resumed_stdin
            .contains("The agent that answers for the person answered:\n```\nPostgres\n```")
    );
    assert!(resumed_stdin.contains("```\nv1_events\n```"));

    d.shutdown().await;
    Ok(())
}

/// AC2 & AC5:
/// - Responder answers `q1` and marks `q2` `"needs_human": true`.
/// - `q1` is stored as `QuestionAnsweredBy::Orchestrator`; `q2` stays pending and gets
///   `SessionEvent::QuestionRouted { question_id, to: QuestionTarget::User }`.
/// - One summary message is posted to chat; responder is NOT dispatched again; unit stays waiting
///   (`NeedsYou` / `WaitingForYou`) until the person answers `q2`, keeping `q1` intact.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_auto_answer_keeps_answered_items_routes_rest_to_user_and_waits_until_human_answers()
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
        r#"export function decide({ nodeId, stdin }) {
  if (nodeId === '_coordinator') {
    return {
      env: {
        FAKE_CLI_AUTO_ANSWER_SPEC: JSON.stringify([
          { mode: 'choice', answer: 'Postgres', reason: 'Brief picks Postgres.' },
          { needs_human: true, reason: 'Retention window requires legal approval.' },
        ]),
      },
    };
  }
  if (!stdin.includes('## Answers to your questions')) {
    return {
      env: {
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [
            {
              question: 'Which database?',
              why: 'Storage.',
              choices: ['SQLite', 'Postgres'],
              default_answer: 'SQLite',
            },
            {
              question: 'How many days should audit logs be retained?',
              why: 'Compliance policy.',
              choices: [],
              default_answer: '90 days',
            },
          ],
        }),
      },
    };
  }
  return {
    env: {
      FAKE_CLI_DELIVERABLE: 'partial-done.txt',
      FAKE_CLI_DELIVERABLE_CONTENT: 'finished after human answered q2\n',
    },
  };
}
"#,
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir, true).await?;
    let worker = create_agent(
        &d,
        "Worker",
        json!({ "kind": "code", "check_command": null }),
        None,
    )
    .await?;
    let responder = create_agent(
        &d,
        "Auto Lead",
        json!({ "kind": "any" }),
        Some(vec![CoordinatorCommandKind::SessionState]),
    )
    .await?;
    register_card_flow(&d, "flw_yolo_partial", &worker, Some(&responder)).await?;

    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "PartialProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_yolo_partial",
            "title": "Partial Auto Answer",
            "brief": "Use Postgres for storage.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        Some(json!({
            "code": "C1",
            "title": "Audit Service",
            "brief": "Implement audit logs",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;

    // Wait until session enters `NeedsYou` (`TurnStatus::WaitingForYou`) for the remaining human item.
    let waiting = wait_session(&d, &sid, |s| {
        s.status == SessionStatus::NeedsYou
            && s.turns
                .first()
                .is_some_and(|t| t.status == TurnStatus::WaitingForYou)
    })
    .await?;
    let c1 = card_by_code(&waiting, "C1")?.clone();

    let qs_mid: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs_mid.questions.len(), 2);
    assert_eq!(
        qs_mid.questions[0].answered_by,
        Some(QuestionAnsweredBy::Orchestrator)
    );
    assert_eq!(qs_mid.questions[0].answer.as_deref(), Some("Postgres"));
    assert_eq!(qs_mid.questions[1].answered_by, None);

    // Check `QuestionRouted` events: both routed to `Agent`, then `q2` routed to `User`.
    let store = d.state().workspaces.open(&ws_dir).await?;
    let events = store
        .db()
        .event_store()
        .replay(
            &EventFilter {
                session_id: Some(waiting.id.clone()),
                run_id: None,
            },
            0,
            u32::MAX,
        )
        .await?;
    let routed_user: Vec<_> = events
        .iter()
        .filter_map(|e| {
            if let EventPayload::Session(SessionEvent::QuestionRouted {
                question_id,
                to: QuestionTarget::User,
            }) = &e.payload
            {
                Some(question_id.clone())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(routed_user, vec![qs_mid.questions[1].id.clone()]);

    // Worker ran ONLY once so far, and coordinator ran ONLY once (no infinite loop).
    let recs_mid = read_recorded_invocations(&rec_dir)?;
    assert_eq!(
        recs_mid
            .iter()
            .filter(|r| r["nodeId"] == "node_writer")
            .count(),
        1
    );
    assert_eq!(
        recs_mid
            .iter()
            .filter(|r| r["nodeId"] == "_coordinator")
            .count(),
        1
    );

    // One summary chat message shows 1 answered and 1 left for the person.
    let chat: ChatMessagesResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/chats/{}/messages", default_chat_id(&waiting.id)),
        None,
    )
    .await?;
    assert_eq!(chat.messages.len(), 1);
    assert!(
        chat.messages[0]
            .content
            .contains("Auto-answered 1 of 2 questions on C1 (1 left for you):")
    );

    // Person answers ONLY `q2`; `q1`'s Orchestrator answer stays kept and the unit now resumes!
    let ans: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards/{}/questions/answer", c1.id),
        Some(json!({
            "answers": [{
                "question_id": qs_mid.questions[1].id,
                "mode": "free_text",
                "answer": "365 days"
            }]
        })),
    )
    .await?;
    assert_eq!(ans.pending, 0);

    let done = wait_session(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(card_by_code(&done, "C1")?.column, BoardColumn::Done);

    let qs_end: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/questions"),
        None,
    )
    .await?;
    assert_eq!(
        qs_end.questions[0].answered_by,
        Some(QuestionAnsweredBy::Orchestrator)
    );
    assert_eq!(qs_end.questions[0].answer.as_deref(), Some("Postgres"));
    assert_eq!(
        qs_end.questions[1].answered_by,
        Some(QuestionAnsweredBy::Human)
    );
    assert_eq!(qs_end.questions[1].answer.as_deref(), Some("365 days"));

    d.shutdown().await;
    Ok(())
}

/// AC3 & AC5:
/// - Fallback to `QuestionAnswerMode::Default` (`QuestionAnsweredBy::DefaultFallback`) with
///   `answer_reason` when the responder fails (non-zero exit), emits unparseable output, or when
///   no responder agent is available (`CoordinatorUnavailable`). A reply that leaks a key is
///   masked before it is read and kept as it is: the key is never stored.
/// - When `auto_answer_questions` is off, the session waits in `NeedsYou` for the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_to_defaults_on_error_unparseable_secret_or_unavailable_and_waits_when_off()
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

    let mode_file = root.join("coord-mode.txt");
    std::fs::write(&mode_file, "error")?;
    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        format!(
            r#"export function decide({{ nodeId, stdin, fs }}) {{
  if (nodeId === '_coordinator') {{
    const mode = fs.readFileSync('{mode_file}', 'utf8').trim();
    if (mode === 'error') {{
      return {{ env: {{ FAKE_CLI_AUTO_ANSWER_MODE: 'error' }} }};
    }}
    if (mode === 'unparseable') {{
      return {{ env: {{ FAKE_CLI_AUTO_ANSWER_MODE: 'unparseable' }} }};
    }}
    if (mode === 'secret') {{
      return {{
        env: {{
          FAKE_CLI_AUTO_ANSWER_SPEC: JSON.stringify([{{
            mode: 'free_text',
            answer: 'use token {SECRET_TOKEN}',
            reason: 'leaked credential {SECRET_TOKEN}',
          }}]),
        }},
      }};
    }}
  }}
  if (!stdin.includes('## Answers to your questions')) {{
    return {{
      env: {{
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({{
          questions: [{{
            question: 'Which cache backend?',
            why: 'Latency budget.',
            choices: ['InMemory', 'Redis'],
            default_answer: 'InMemory',
          }}],
        }}),
      }},
    }};
  }}
  const mode = fs.readFileSync('{mode_file}', 'utf8').trim();
  return {{
    env: {{
      FAKE_CLI_DELIVERABLE: `out-${{mode}}.txt`,
      FAKE_CLI_DELIVERABLE_CONTENT: `built with fallback (${{mode}})\n`,
    }},
  }};
}}
"#,
            mode_file = mode_file.display()
        ),
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir, true).await?;
    // Delete any shipped coordinator agents or point `default_responder_agent_id` explicitly:
    // we create one worker and one responder, plus one flow with an unknown responder id!
    let worker = create_agent(
        &d,
        "Worker",
        json!({ "kind": "code", "check_command": null }),
        None,
    )
    .await?;
    let responder = create_agent(
        &d,
        "Responder",
        json!({ "kind": "any" }),
        Some(vec![CoordinatorCommandKind::SessionState]),
    )
    .await?;
    register_card_flow(&d, "flw_fallback", &worker, Some(&responder)).await?;
    // Also point CoordinatorSettings at a missing agent id so a flow with NO default_responder
    // hits `CoordinatorUnavailable::UnknownAgent`.
    let _: Value = send_json(
        &d,
        Method::PATCH,
        "/api/settings/orchestrator",
        Some(json!({ "agent_id": "agt_nonexistent_responder" })),
    )
    .await
    .unwrap_or(Value::Null);
    // Write `coordinator.json` directly with `agent_id: "agt_missing"` to force `CoordinatorUnavailable`
    // on `flw_unavailable` (which sets `default_responder_agent_id: None`).
    std::fs::write(
        data_dir.join("coordinator.json"),
        r#"{"agent_id":"agt_missing_coordinator"}"#,
    )?;
    register_card_flow(&d, "flw_unavailable", &worker, None).await?;

    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "FallbackProj", "description": "", "root_path": ws_dir })),
    )
    .await?;

    for (case_mode, flow_id) in [
        ("error", "flw_fallback"),
        ("unparseable", "flw_fallback"),
        ("secret", "flw_fallback"),
        ("unavailable", "flw_unavailable"),
    ] {
        std::fs::write(&mode_file, case_mode)?;
        let s: Session = send_json(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project["id"],
                "flow_id": flow_id,
                "title": format!("Case {case_mode}"),
                "brief": "Build cache.",
                "yolo_enabled": true,
                "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
                "turns": [],
                "cards_by": "user"
            })),
        )
        .await?;
        let sid = s.id.as_str().to_owned();
        let _: Session = send_json(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards"),
            Some(json!({
                "code": "C1",
                "title": "Cache Card",
                "brief": format!("Build cache {case_mode}"),
                "column": "Backlog",
                "tags": [],
                "depends_on_codes": []
            })),
        )
        .await?;

        let done = wait_session(&d, &sid, |sess| sess.status == SessionStatus::Completed).await?;
        assert_eq!(card_by_code(&done, "C1")?.column, BoardColumn::Done);

        let qs: SessionQuestionsResponse = send_json(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/questions"),
            None,
        )
        .await?;
        assert_eq!(qs.questions.len(), 1, "case {case_mode}");
        let q = &qs.questions[0];
        if case_mode == "secret" {
            let mark = flow_engine::SECRET_REMOVED_MARK;
            assert_eq!(q.answered_by, Some(QuestionAnsweredBy::Orchestrator));
            assert_eq!(q.answer_mode, Some(QuestionAnswerMode::FreeText));
            assert_eq!(q.answer, Some(format!("use token {mark}")));
            assert_eq!(q.answer_reason, Some(format!("leaked credential {mark}")));
            continue;
        }
        assert_eq!(
            q.answered_by,
            Some(QuestionAnsweredBy::DefaultFallback),
            "case {case_mode}"
        );
        assert_eq!(q.answer_mode, Some(QuestionAnswerMode::Default));
        assert_eq!(q.answer.as_deref(), Some("InMemory"));
        assert!(q.attribution.is_none());
        let reason = q
            .answer_reason
            .as_deref()
            .ok_or("missing fallback reason")?;
        assert!(!reason.is_empty(), "case {case_mode}");
        assert!(
            !reason.contains(SECRET_TOKEN),
            "secret must never be stored in answer_reason"
        );
        assert!(
            !q.answer
                .as_deref()
                .unwrap_or_default()
                .contains(SECRET_TOKEN)
        );

        // System actor recorded on `QuestionAnswered`.
        let store = d.state().workspaces.open(&ws_dir).await?;
        let evs = store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(done.id.clone()),
                    run_id: None,
                },
                0,
                u32::MAX,
            )
            .await?;
        assert!(evs.iter().any(|e| matches!(
            &e.payload,
            EventPayload::Session(SessionEvent::QuestionAnswered {
                by: Actor::System,
                ..
            })
        )));
    }

    // With `auto_answer_questions: false` (even with `auto_resolve_gates: ["approve_card"]`),
    // the session waits in `NeedsYou` for the person and never auto-answers or falls back!
    let recs_before_off = read_recorded_invocations(&rec_dir)?.len();
    let s_off: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_fallback",
            "title": "Auto Answer Off",
            "brief": "Wait for human.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": ["approve_card"], "auto_answer_questions": false },
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid_off = s_off.id.as_str().to_owned();
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid_off}/cards"),
        Some(json!({
            "code": "C1",
            "title": "Human Wait Card",
            "brief": "Wait for human answer",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;
    let waiting = wait_session(&d, &sid_off, |sess| sess.status == SessionStatus::NeedsYou).await?;
    let qs_off: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid_off}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs_off.questions.len(), 1);
    assert_eq!(qs_off.questions[0].answered_by, None);
    let recs_after_off = read_recorded_invocations(&rec_dir)?;
    assert!(
        recs_after_off[recs_before_off..]
            .iter()
            .all(|r| r["nodeId"] != "_coordinator"),
        "responder must never run when auto_answer_questions is false"
    );
    assert_eq!(waiting.status, SessionStatus::NeedsYou);

    d.shutdown().await;
    Ok(())
}

/// AC4 & AC5:
/// - Pause and Stop cut an in-flight auto-answer CLI run immediately without overwriting pending
///   questions with `DefaultFallback`, and no answering agent starts while paused.
/// - If an auto-answer run was interrupted after `QuestionRouted { to: Agent }` (e.g. crash /
///   interrupted before finishing) and the session runs/resumes with auto-answer still on and no
///   auto-answer run live, the orphaned asking falls back to `DefaultFallback` and resumes!
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_and_stop_cut_in_flight_auto_answer_without_fallback_and_orphan_recovers_on_resume()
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

    let started_pause = root.join("coord-pause.started");
    let started_stop = root.join("coord-stop.started");
    let which_file = root.join("which-started.txt");
    std::fs::write(&which_file, started_pause.to_string_lossy().as_bytes())?;

    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        format!(
            r#"export function decide({{ nodeId, stdin, fs }}) {{
  if (nodeId === '_coordinator') {{
    const started = fs.readFileSync('{which_file}', 'utf8').trim();
    return {{
      env: {{
        FAKE_CLI_STARTED_FILE: started,
        FAKE_CLI_SLEEP_MS: '15000',
        FAKE_CLI_AUTO_ANSWER_MODE: 'all_default',
      }},
    }};
  }}
  if (!stdin.includes('## Answers to your questions')) {{
    return {{
      env: {{
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({{
          questions: [{{
            question: 'Which queue mode?',
            why: 'Backpressure.',
            choices: ['Bounded', 'DropOldest'],
            default_answer: 'Bounded',
          }}],
        }}),
      }},
    }};
  }}
  return {{
    env: {{
      FAKE_CLI_DELIVERABLE: 'queue.txt',
      FAKE_CLI_DELIVERABLE_CONTENT: 'queue built\n',
    }},
  }};
}}
"#,
            which_file = which_file.display()
        ),
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir, true).await?;
    let worker = create_agent(
        &d,
        "Worker",
        json!({ "kind": "code", "check_command": null }),
        None,
    )
    .await?;
    let responder = create_agent(
        &d,
        "Responder",
        json!({ "kind": "any" }),
        Some(vec![CoordinatorCommandKind::SessionState]),
    )
    .await?;
    register_card_flow(&d, "flw_pause_stop", &worker, Some(&responder)).await?;

    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "PauseStopProj", "description": "", "root_path": ws_dir })),
    )
    .await?;

    // 1) Pause cuts in-flight auto-answer CLI promptly and leaves question pending while paused!
    let s1: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_pause_stop",
            "title": "Pause Cut",
            "brief": "Build queue.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid1 = s1.id.as_str().to_owned();
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/cards"),
        Some(json!({
            "code": "C1",
            "title": "Queue Card",
            "brief": "Build queue",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;

    let t0 = Instant::now();
    while !started_pause.exists() {
        if t0.elapsed() >= WAIT {
            return Err("timed out waiting for auto-answer CLI to start".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let cut_started = Instant::now();
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/pause"),
        None,
    )
    .await?;

    let paused = wait_session(&d, &sid1, |s| s.status == SessionStatus::Paused).await?;
    assert!(
        cut_started.elapsed() < Duration::from_secs(6),
        "pause must cut the 15s sleeping auto-answer CLI promptly (took {:?})",
        cut_started.elapsed()
    );
    assert!(paused.pause_reason.is_some());

    // Question MUST remain pending (NOT overwritten with DefaultFallback!) and no second
    // coordinator run starts while paused.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let qs_paused: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid1}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs_paused.questions.len(), 1);
    assert_eq!(
        qs_paused.questions[0].answered_by, None,
        "paused session must leave unanswered question pending, not DefaultFallback"
    );
    let coord_count_while_paused = read_recorded_invocations(&rec_dir)?
        .iter()
        .filter(|r| r["nodeId"] == "_coordinator")
        .count();
    assert_eq!(coord_count_while_paused, 1);

    // Resuming `sid1` (whose `QuestionRouted { to: Agent }` was interrupted with no live task)
    // triggers orphan recovery -> `DefaultFallback` ("Auto-answer run was interrupted before finishing.")
    // without re-looping the responder, and completes `C1`!
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid1}/resume"),
        None,
    )
    .await?;
    let done1 = wait_session(&d, &sid1, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(card_by_code(&done1, "C1")?.column, BoardColumn::Done);
    let qs_resumed: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid1}/questions"),
        None,
    )
    .await?;
    assert_eq!(
        qs_resumed.questions[0].answered_by,
        Some(QuestionAnsweredBy::DefaultFallback)
    );
    assert_eq!(
        qs_resumed.questions[0].answer_reason.as_deref(),
        Some("Auto-answer run was interrupted before finishing.")
    );
    // Coordinator still ran only that 1 time (never re-dispatched in a loop!).
    assert_eq!(
        read_recorded_invocations(&rec_dir)?
            .iter()
            .filter(|r| r["nodeId"] == "_coordinator")
            .count(),
        1
    );

    // 2) Cancel / Stop cuts in-flight auto-answer CLI promptly and leaves stopped session resting
    //    without writing `DefaultFallback`!
    std::fs::write(&which_file, started_stop.to_string_lossy().as_bytes())?;
    let s2: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_pause_stop",
            "title": "Cancel Cut",
            "brief": "Build queue 2.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid2 = s2.id.as_str().to_owned();
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid2}/cards"),
        Some(json!({
            "code": "C1",
            "title": "Queue Card 2",
            "brief": "Build queue 2",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;
    let t1 = Instant::now();
    while !started_stop.exists() {
        if t1.elapsed() >= WAIT {
            return Err("timed out waiting for 2nd auto-answer CLI to start".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid2}/cancel"),
        None,
    )
    .await?;
    let cancelled = wait_session(&d, &sid2, |s| s.status == SessionStatus::Cancelled).await?;
    assert_eq!(cancelled.status, SessionStatus::Cancelled);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let qs_cancelled: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid2}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs_cancelled.questions.len(), 1);
    assert_eq!(
        qs_cancelled.questions[0].answered_by, None,
        "cancelled session must not overwrite pending question with DefaultFallback"
    );

    d.shutdown().await;
    Ok(())
}

/// AC1, AC2 & AC3 (turn-level `card_id: None` + `plan_limit_hold` fallback):
/// - Whole-step (`card_id: None`) asking omits card section, auto-answers via Orchestrator, posts
///   chat summary without card code, and resumes the step to `Completed`.
/// - When an active `limit_holds` row holds the responder's CLI (`plan_limit_hold`), pending
///   questions fall back immediately to `QuestionAnsweredBy::DefaultFallback` without running the
///   held responder CLI!
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_level_asking_auto_answers_and_active_plan_limit_hold_falls_back_to_defaults()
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
        r#"export function decide({ nodeId, stdin }) {
  if (nodeId === '_coordinator') {
    return {
      env: {
        FAKE_CLI_AUTO_ANSWER_SPEC: JSON.stringify([
          { mode: 'choice', answer: 'Markdown', reason: 'Spec prefers Markdown.' },
        ]),
      },
    };
  }
  if (!stdin.includes('## Answers to your questions')) {
    return {
      env: {
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({
          questions: [{
            question: 'Which output format?',
            why: 'Report rendering.',
            choices: ['Markdown', 'HTML'],
            default_answer: 'HTML',
          }],
        }),
      },
    };
  }
  return {
    env: {
      FAKE_CLI_DELIVERABLE: 'spec-out.md',
      FAKE_CLI_DELIVERABLE_CONTENT: '# Spec Summary\n',
      FAKE_CLI_RESULT_TEXT: '# Spec Summary\nBuilt cleanly.',
    },
  };
}
"#,
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir, true).await?;
    let worker = create_agent(&d, "Spec Writer", json!({ "kind": "any" }), None).await?;
    let responder = create_agent(
        &d,
        "Turn Lead",
        json!({ "kind": "any" }),
        Some(vec![CoordinatorCommandKind::SessionState]),
    )
    .await?;

    let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "flow_id": "flw_turn_yolo",
        "name": "Turn Yolo Flow",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "question_policy": "when_unclear",
        "default_responder_agent_id": responder,
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 600.0, "y": 0.0 } },
        "turns": [{
            "id": "stp_spec",
            "order_index": 1,
            "title": "Spec",
            "description": "",
            "output_kind": "Any"
        }],
        "inputs": [],
        "agents": [{
            "node_id": "node_spec",
            "label": "Spec Writer",
            "agent_id": worker,
            "turn_id": "stp_spec",
            "output_kind": "Any",
            "position": { "x": 250.0, "y": 0.0 }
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
        Some(json!({ "name": "TurnYoloProj", "description": "", "root_path": ws_dir })),
    )
    .await?;

    // 1) Turn-level (`card_id: None`) asking auto-answers and completes!
    let s1: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_turn_yolo",
            "title": "Turn Auto Answer",
            "brief": "Write Markdown spec.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
            "turns": []
        })),
    )
    .await?;
    let sid1 = s1.id.as_str().to_owned();
    let done1 = wait_session(&d, &sid1, |s| s.status == SessionStatus::Completed).await?;
    let qs1: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid1}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs1.questions.len(), 1);
    assert_eq!(qs1.questions[0].card_id, None);
    assert_eq!(
        qs1.questions[0].answered_by,
        Some(QuestionAnsweredBy::Orchestrator)
    );
    assert_eq!(qs1.questions[0].answer.as_deref(), Some("Markdown"));
    let chat1: ChatMessagesResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/chats/{}/messages", default_chat_id(&done1.id)),
        None,
    )
    .await?;
    assert_eq!(chat1.messages.len(), 1);
    assert!(
        chat1.messages[0]
            .content
            .starts_with("Auto-answered 1 question:")
    );

    // 2) Active `limit_events` row (`plan_limit_hold`) -> immediate `DefaultFallback`!
    let store = d.state().workspaces.open(&ws_dir).await?;
    let s2: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_turn_yolo",
            "title": "Held Responder",
            "brief": "Plan limit hold fallback.",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid2 = s2.id.as_str().to_owned();
    let _ = wait_session(&d, &sid2, |s| s.status == SessionStatus::NeedsYou).await?;
    sqlx::query(
        "INSERT INTO limit_events (id, harness_id, why, reset_at_utc_ms, next_try_at_utc_ms,
            tries, active, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('lim_test_hold', 'ClaudeCode', 'quota', NULL, 9999999999999, 1, 1, 1000, 1000)",
    )
    .execute(store.db().pool())
    .await?;
    let coord_before = read_recorded_invocations(&rec_dir)?
        .iter()
        .filter(|r| r["nodeId"] == "_coordinator")
        .count();
    let _: Session = send_json(
        &d,
        Method::PATCH,
        &format!("/api/sessions/{sid2}/yolo"),
        Some(json!({
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true }
        })),
    )
    .await?;

    // Wait until the pending question is answered by `DefaultFallback` due to `plan_limit_hold`!
    let t0 = Instant::now();
    loop {
        let qs2: SessionQuestionsResponse = send_json(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid2}/questions"),
            None,
        )
        .await?;
        if qs2
            .questions
            .first()
            .is_some_and(|q| q.answered_by == Some(QuestionAnsweredBy::DefaultFallback))
        {
            assert_eq!(qs2.questions[0].answer.as_deref(), Some("HTML"));
            assert!(
                qs2.questions[0]
                    .answer_reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("plan limit hold")
            );
            break;
        }
        if t0.elapsed() >= WAIT {
            return Err(
                format!("timed out waiting for plan_limit_hold DefaultFallback: {qs2:?}").into(),
            );
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
    }
    let coord_after = read_recorded_invocations(&rec_dir)?
        .iter()
        .filter(|r| r["nodeId"] == "_coordinator")
        .count();
    assert_eq!(
        coord_after, coord_before,
        "responder CLI must not run under plan_limit_hold"
    );

    d.shutdown().await;
    Ok(())
}

/// EPC-011 epic review R1: the person answers one question while the auto-answer CLI runs. The
/// person's answer stands, and the agent's answers to the other questions are kept (not the
/// defaults with "Invalid reply: unknown question_id").
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_answering_mid_run_keeps_the_agents_other_answers() -> TestResult {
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
    let (started, release) = (root.join("coord.started"), root.join("coord.release"));

    let dispatch_js = root.join("dispatch.mjs");
    std::fs::write(
        &dispatch_js,
        format!(
            r#"export function decide({{ nodeId, stdin, fs }}) {{
  if (nodeId === '_coordinator') {{
    fs.writeFileSync('{started}', '1');
    const t0 = Date.now();
    while (!fs.existsSync('{release}') && Date.now() - t0 < 30000) {{
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20);
    }}
    return {{
      env: {{
        FAKE_CLI_AUTO_ANSWER_SPEC: JSON.stringify([
          {{ mode: 'choice', answer: 'SQLite', reason: 'Small data.' }},
          {{ mode: 'choice', answer: 'Redis', reason: 'Brief asks for a cache.' }},
          {{ mode: 'free_text', answer: '30 days', reason: 'Brief keeps a month.' }},
        ]),
      }},
    }};
  }}
  if (!stdin.includes('## Answers to your questions')) {{
    return {{
      env: {{
        FAKE_CLI_ASK_USER_JSON: JSON.stringify({{
          questions: [
            {{ question: 'Which database?', why: 'Storage.', choices: ['SQLite', 'Postgres'],
               default_answer: 'SQLite' }},
            {{ question: 'Which cache?', why: 'Speed.', choices: ['None', 'Redis'],
               default_answer: 'None' }},
            {{ question: 'How many days are logs kept?', why: 'Policy.', choices: [],
               default_answer: '90 days' }},
          ],
        }}),
      }},
    }};
  }}
  return {{
    env: {{ FAKE_CLI_DELIVERABLE: 'mid.txt', FAKE_CLI_DELIVERABLE_CONTENT: 'done\n' }},
  }};
}}
"#,
            started = started.display(),
            release = release.display(),
        ),
    )?;
    install_scripted_claude_shim(&bin_dir, &rec_dir, &dispatch_js)?;

    let d = boot_daemon(&data_dir, &bin_dir, true).await?;
    let worker = create_agent(
        &d,
        "Worker",
        json!({ "kind": "code", "check_command": null }),
        None,
    )
    .await?;
    let responder = create_agent(
        &d,
        "Auto Lead",
        json!({ "kind": "any" }),
        Some(vec![CoordinatorCommandKind::SessionState]),
    )
    .await?;
    register_card_flow(&d, "flw_yolo_mid", &worker, Some(&responder)).await?;
    let project: Value = send_json(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "MidProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json(
        &d,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project["id"],
            "flow_id": "flw_yolo_mid",
            "title": "Mid-run answer",
            "brief": "Use a cache; keep logs a month.",
            "yolo_enabled": true,
            "yolo": { "auto_resolve_gates": [], "auto_answer_questions": true },
            "turns": [],
            "cards_by": "user"
        })),
    )
    .await?;
    let sid = session.id.as_str().to_owned();
    let with_card: Session = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        Some(json!({
            "code": "C1",
            "title": "Storage",
            "brief": "Set up storage",
            "column": "Backlog",
            "tags": [],
            "depends_on_codes": []
        })),
    )
    .await?;
    let c1 = card_by_code(&with_card, "C1")?.id.clone();

    let t0 = Instant::now();
    while !started.exists() {
        if t0.elapsed() >= WAIT {
            return Err("timed out waiting for the auto-answer CLI to start".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let qs: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/questions"),
        None,
    )
    .await?;
    assert_eq!(qs.questions.len(), 3);
    let ans: AnswerQuestionsResponse = send_json(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards/{c1}/questions/answer"),
        Some(json!({
            "answers": [{
                "question_id": qs.questions[0].id,
                "mode": "choice",
                "answer": "Postgres"
            }]
        })),
    )
    .await?;
    assert_eq!(ans.pending, 2);
    std::fs::write(&release, "1")?;

    let done = wait_session(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(card_by_code(&done, "C1")?.column, BoardColumn::Done);
    let end: SessionQuestionsResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}/questions"),
        None,
    )
    .await?;
    let got: Vec<_> = end
        .questions
        .iter()
        .map(|q| (q.answered_by, q.answer.as_deref()))
        .collect();
    assert_eq!(
        got,
        vec![
            (Some(QuestionAnsweredBy::Human), Some("Postgres")),
            (Some(QuestionAnsweredBy::Orchestrator), Some("Redis")),
            (Some(QuestionAnsweredBy::Orchestrator), Some("30 days")),
        ]
    );
    let chat: ChatMessagesResponse = send_json(
        &d,
        Method::GET,
        &format!("/api/chats/{}/messages", default_chat_id(&done.id)),
        None,
    )
    .await?;
    assert_eq!(chat.messages.len(), 1);
    assert!(
        chat.messages[0]
            .content
            .contains("Auto-answered 2 questions on C1:"),
        "{}",
        chat.messages[0].content
    );

    d.shutdown().await;
    Ok(())
}
