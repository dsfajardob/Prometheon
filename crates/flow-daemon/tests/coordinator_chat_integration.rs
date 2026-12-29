#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A plain session chat message is answered by one run of the coordinator agent, fake CLIs
//! only: the reply is stored scrubbed with who answered (a fallback's CLI when the run moved)
//! and its usage, read-only in the workspace root, only on a CLI that holds a reply to its
//! tool limits (not Codex, for now); its commands reach the CLI with a ticket in the
//! environment only, at most 20 changes a reply; one reply runs at a time in a thread, a
//! message that comes meanwhile gets one follow-up or one note saying why not; a session
//! paused for a reason or ended starts no CLI and says why; a failed run, Stop now, Cancel, an
//! emergency stop and a stopping daemon leave one plain note; the settings are checked, stored
//! whole and read fresh on every request.

mod support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentId, AgentInvocation, AgentMessageKind, AgentProfile, AgentRuntimeConfig,
    AgentUiMetadata, CardId, ChatMessage, ChatRole, CliHarnessBackend, ComposedPromptBundle,
    ConversationMode, ConversationsResponse, CoordinatorCommandKind as Kind,
    CreateAgentProfileRequest, EffortId, EventFilter, EventPayload, EventStore, FallbackEntry,
    FallbackList, HarnessCapabilities, HarnessCommandLine, HarnessCommandOutput,
    HarnessCommandSpec, HarnessDescriptor, HarnessId, HarnessRegistry, HarnessReportSection,
    HarnessStreamEvent, InvocationBudgets, InvocationRecord, LoginState, NodeId, OutputContract,
    RunId, SessionEvent, SessionId, StreamSource, ToolGrantSet, ToolPermissions,
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, coordinator_runner::CoordinatorResponder,
    start_daemon_with_detector,
};
use flow_engine::default_chat_id;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const KEY: &str = "ghp_0123456789abcdefghijABCDEFGHIJ";

struct Fixture {
    tmp: TempDir,
    d: RunningDaemon,
    agent: AgentId,
    sid: SessionId,
}

impl Fixture {
    fn ctl(&self) -> PathBuf {
        self.tmp.path().join("ctl")
    }

    fn rec(&self) -> PathBuf {
        self.tmp.path().join("rec")
    }

    /// What the next run of `binary` does: the fake CLI's environment, one `KEY=value` a line.
    fn script(&self, binary: &str, env: &[(&str, String)]) -> TestResult {
        let lines: Vec<String> = env
            .iter()
            .map(|(k, v)| format!("export {k}='{v}'"))
            .collect();
        std::fs::write(self.ctl().join(format!("{binary}.env")), lines.join("\n"))?;
        Ok(())
    }

    /// A stream file for `binary` to print, from its lines.
    fn stream(&self, name: &str, lines: &[Value]) -> TestResult<String> {
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        let path = self.ctl().join(name);
        std::fs::write(&path, text.join("\n") + "\n")?;
        Ok(path.to_string_lossy().into_owned())
    }
}

/// A CLI shim recording what its process got (its pid, folder, arguments, stdin, whether a
/// ticket is set, and the ticket apart) in `<rec>/<binary>.rec*`, then running the fake CLI
/// with `<ctl>/<binary>.env` exported.
fn install_shim(bin: &Path, ctl: &Path, rec: &Path, binary: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let (fixture, ctl, rec) = (fixture.display(), ctl.display(), rec.display());
    let script = format!(
        r#"#!/usr/bin/env sh
if [ -z "$FLOW_NODE_ID" ]; then exec node '{fixture}' --provider '{binary}' "$@"; fi
export FAKE_CLI_NO_DELIVERABLE=1
[ -f '{ctl}/{binary}.env' ] && . '{ctl}/{binary}.env'
r='{rec}/{binary}.rec'
printf '%s' "$PROMETHEON_RUN_TICKET" > "$r.ticket"
cat > "$r.stdin"
{{
  echo "PID $$"
  echo "PWD $(pwd)"
  for a in "$@"; do echo "ARG $a"; done
  if [ -n "$PROMETHEON_RUN_TICKET" ]; then echo "TICKET set"; else echo "TICKET unset"; fi
}} > "$r.tmp"
mv "$r.tmp" "$r"
exec node '{fixture}' --provider '{binary}' "$@" < "$r.stdin"
"#
    );
    let shim = bin.join(binary);
    std::fs::write(&shim, script)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn send(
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
        .header(header::CONTENT_TYPE, "application/json");
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn api(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, value) = send(d, method, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {value}").into());
    }
    Ok(value)
}

/// A daemon on `<tmp>/data` finding its CLIs in `<tmp>/bin`.
async fn daemon(tmp: &Path) -> TestResult<RunningDaemon> {
    let detector = HostCliProviderDetector::with_options(
        Some(vec![tmp.join("bin")]),
        Duration::from_millis(1_500),
    );
    let config = DaemonConfig {
        data_dir: tmp.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?)
}

/// A daemon with fake `claude`, `codex`, `pi` and `agy`, a coordinator agent on Claude Code (two
/// commands declared, Codex as its fallback, which a reply never moves to) and a session between
/// turns.
async fn fixture() -> TestResult<Fixture> {
    let tmp = TempDir::new()?;
    let dirs = ["data", "bin", "ctl", "rec", "ws"].map(|name| tmp.path().join(name));
    for dir in &dirs {
        std::fs::create_dir_all(dir)?;
    }
    let [data, bin, ctl, rec, ws] = &dirs;
    std::fs::write(
        data.join("settings.json"),
        r#"{"profile":{"display_name":"Ada"}}"#,
    )?;
    for binary in ["claude", "codex", "pi", "agy"] {
        install_shim(bin, ctl, rec, binary)?;
    }
    let d = daemon(tmp.path()).await?;
    let project = json!({ "name": "P", "description": "", "root_path": ws });
    let project = api(&d, Method::POST, "/api/projects", project).await?;
    let fallback = FallbackEntry {
        harness_id: HarnessId::new("OpenCode"),
        model: "opencode-default".to_owned(),
        effort: None,
    };
    let request = CreateAgentProfileRequest {
        project_id: None,
        name: "Lead".to_owned(),
        role: "Coordinator".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: None,
            system_prompt: "You coordinate.".to_owned(),
            main_prompt: String::new(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(59),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: Some(AgentUiMetadata {
            coordinator_commands: Some(vec![Kind::SessionState, Kind::CreateCard]),
            fallbacks: Some(FallbackList::new(vec![fallback])?),
            ..AgentUiMetadata::default()
        }),
        loop_guard: None,
    };
    let agent = api(
        &d,
        Method::POST,
        "/api/agents",
        serde_json::to_value(request)?,
    )
    .await?;
    let agent: AgentProfile = serde_json::from_value(agent)?;
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false, "turns": [] });
    let session = api(&d, Method::POST, "/api/sessions", body).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);
    Ok(Fixture {
        tmp,
        d,
        agent: agent.id,
        sid,
    })
}

async fn post(f: &Fixture, content: &str) -> TestResult<(ChatMessage, bool)> {
    let uri = format!("/api/chats/{}/messages", default_chat_id(&f.sid));
    let posted = api(&f.d, Method::POST, &uri, json!({ "content": content })).await?;
    let message = serde_json::from_value(posted["message"].clone())?;
    Ok((message, posted["dispatched"] == json!(true)))
}

async fn messages(f: &Fixture) -> TestResult<Vec<ChatMessage>> {
    let uri = format!("/api/chats/{}/messages", default_chat_id(&f.sid));
    let listed = api(&f.d, Method::GET, &uri, Value::Null).await?;
    Ok(serde_json::from_value(listed["messages"].clone())?)
}

/// The `n` messages in reply to `asked`, oldest first, once they are stored.
async fn replies_to(f: &Fixture, asked: &ChatMessage, n: usize) -> TestResult<Vec<ChatMessage>> {
    let started = Instant::now();
    loop {
        let replies: Vec<ChatMessage> = (messages(f).await?.into_iter())
            .filter(|m| m.in_reply_to.as_ref() == Some(&asked.id))
            .collect();
        if replies.len() == n {
            return Ok(replies);
        }
        if replies.len() > n || started.elapsed() > Duration::from_secs(30) {
            return Err(format!("expected {n} replies, got {replies:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn reply_to(f: &Fixture, asked: &ChatMessage) -> TestResult<ChatMessage> {
    let mut replies = replies_to(f, asked, 1).await?;
    replies.pop().ok_or_else(|| "no reply".into())
}

/// What a fake CLI calls before it answers: `n` new cards titled `<title> <i>`.
fn create_cards(title: &str, n: usize) -> String {
    let call =
        |i| json!({ "name": "create_card", "arguments": { "title": format!("{title} {i}") } });
    Value::from((0..n).map(call).collect::<Vec<_>>()).to_string()
}

async fn cards(f: &Fixture) -> TestResult<usize> {
    let session = api(
        &f.d,
        Method::GET,
        &format!("/api/sessions/{}", f.sid),
        Value::Null,
    )
    .await?;
    Ok(session["cards"].as_array().map_or(0, Vec::len))
}

async fn runs(f: &Fixture) -> TestResult<Vec<InvocationRecord>> {
    let uri = format!("/api/sessions/{}/invocations", f.sid);
    Ok(serde_json::from_value(
        api(&f.d, Method::GET, &uri, Value::Null).await?,
    )?)
}

/// A global agent `name` on `provider` and `model` that may read only, declaring `commands`.
async fn agent(
    f: &Fixture,
    name: &str,
    provider: &str,
    model: &str,
    commands: &[Kind],
) -> TestResult<AgentId> {
    let request = CreateAgentProfileRequest {
        project_id: None,
        name: name.to_owned(),
        role: "Helper".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: String::new(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(59),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: Some(AgentUiMetadata {
            coordinator_commands: Some(commands.to_vec()),
            ..AgentUiMetadata::default()
        }),
        loop_guard: None,
    };
    let made = api(
        &f.d,
        Method::POST,
        "/api/agents",
        serde_json::to_value(request)?,
    )
    .await?;
    Ok(serde_json::from_value::<AgentProfile>(made)?.id)
}

/// Gives the session a launched flow whose default responder is `agent`.
async fn launched_with_responder(f: &Fixture, agent: &AgentId) -> TestResult {
    let at = json!({ "x": 0.0, "y": 0.0 });
    let anchor = |id: &str| json!({ "node_id": id, "label": id, "position": at });
    let flow = json!({ "schema_version": 1, "flow_id": "flw_chat", "name": "Chat",
        "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": anchor("start"), "end_node": anchor("end"), "turns": [], "inputs": [],
        "loops": [], "connections": [], "agents": [], "default_responder_agent_id": agent });
    let launch = json!({ "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1 });
    let store =
        f.d.state()
            .workspaces
            .open(&f.tmp.path().join("ws"))
            .await?;
    sqlx::query("UPDATE sessions SET launch_snapshot_json = ?1 WHERE id = ?2")
        .bind(launch.to_string())
        .bind(f.sid.as_str())
        .execute(store.db().pool())
        .await?;
    Ok(())
}

/// The pid of the run of `binary` that started after the record `before` (none: any), once its
/// record is written.
async fn started(f: &Fixture, binary: &str, before: Option<&str>) -> TestResult<String> {
    let (rec, since) = (f.rec().join(format!("{binary}.rec")), Instant::now());
    loop {
        let text = std::fs::read_to_string(&rec).unwrap_or_default();
        let pid = text.lines().find_map(|l| l.strip_prefix("PID "));
        if let Some(pid) = pid.filter(|pid| Some(*pid) != before) {
            return Ok(pid.to_owned());
        }
        if since.elapsed() > Duration::from_secs(20) {
            return Err(format!("no new {binary} run").into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Whether a process of the group led by `pid` still runs.
fn group_runs(pid: &str) -> TestResult<bool> {
    let mut pgrep = std::process::Command::new("pgrep");
    pgrep.args(["-g", pid]).stdout(std::process::Stdio::null());
    Ok(pgrep.status()?.success())
}

/// What a fake CLI's process got: its record, then its stdin.
fn received(f: &Fixture, binary: &str) -> TestResult<String> {
    let rec = std::fs::read_to_string(f.rec().join(format!("{binary}.rec")))?;
    Ok(rec + &std::fs::read_to_string(f.rec().join(format!("{binary}.rec.stdin")))?)
}

/// The first file under `dir` that holds `needle`.
fn holding(dir: &Path, needle: &[u8]) -> TestResult<Option<PathBuf>> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let found = if path.is_dir() {
            holding(&path, needle)?
        } else {
            let bytes = std::fs::read(&path)?;
            bytes
                .windows(needle.len())
                .any(|w| w == needle)
                .then_some(path)
        };
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

fn claude_result(f: &Fixture, text: &str) -> TestResult<String> {
    let result = json!({ "type": "result", "subtype": "success", "is_error": false, "result": text,
        "usage": { "input_tokens": 150, "output_tokens": 55 } });
    f.stream("claude.jsonl", &[result])
}

/// Acceptance: the reply is the coordinator's, stored scrubbed, with its CLI and model and its
/// run (consult, `_coordinator`, usage recorded); the chat list names who answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_message_is_answered_scrubbed_with_who_answered_and_its_usage() -> TestResult {
    let f = fixture().await?;
    let stream = claude_result(&f, &format!("Done.\u{7} Use {KEY} now\u{1b}\n"))?;
    f.script("claude", &[("FAKE_CLI_STREAM_FIXTURE", stream)])?;
    // A session with no turn going is between turns: answered.
    let session = api(
        &f.d,
        Method::GET,
        &format!("/api/sessions/{}", f.sid),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (&session["status"], &session["pause_reason"]),
        (&json!("Paused"), &Value::Null)
    );
    let (asked, dispatched) = post(&f, "What is going on?").await?;
    assert!(dispatched);
    let reply = reply_to(&f, &asked).await?;
    assert_eq!(reply.role, ChatRole::Orchestrator);
    // The runner masks the key before the reply is read (MASKING): the chat keeps the mark.
    assert_eq!(reply.content, "Done. Use [secret removed] now");
    let who = reply.attribution.clone().ok_or("no attribution")?;
    assert_eq!(
        (&who.agent_id, who.harness_id.as_str()),
        (&f.agent, "ClaudeCode")
    );
    assert_eq!(who.model_id.as_deref(), Some("claude-sonnet-4-6"));
    // The attribution is stored, not worked out again when listed.
    let stored = messages(&f).await?.into_iter().find(|m| m.id == reply.id);
    assert_eq!(stored.and_then(|m| m.attribution), Some(who));

    let invocations = runs(&f).await?;
    let run = invocations
        .iter()
        .find(|i| Some(&i.id) == reply.invocation_id.as_ref());
    let run = run.ok_or("the reply's run is not recorded")?;
    assert_eq!(
        (run.node_id.as_str(), run.input_tokens, run.succeeded),
        ("_coordinator", 150, true)
    );
    let got = received(&f, "claude")?;
    assert!(got.contains("What is going on?"), "{got}");
    // Read-only whatever the agent allows, fresh, in the workspace root.
    assert!(got.contains("ARG Read,Glob,Grep"), "{got}");
    for refused in ["Bash", "Edit", "WebFetch", "--resume"] {
        assert!(
            !got.lines()
                .any(|l| l.starts_with("ARG") && l.contains(refused)),
            "{refused}"
        );
    }
    let pwd = got
        .lines()
        .find_map(|l| l.strip_prefix("PWD "))
        .ok_or("no folder")?;
    let ws = std::fs::canonicalize(f.tmp.path().join("ws"))?;
    assert_eq!(std::fs::canonicalize(pwd)?, ws);
    let chats = api(
        &f.d,
        Method::GET,
        &format!("/api/sessions/{}/chats", f.sid),
        Value::Null,
    )
    .await?;
    assert_eq!(chats["responder"]["harness_id"], json!("ClaudeCode"));
    Ok(())
}

/// Acceptance: the reply's CLI gets the served commands it declares and a ticket in its
/// environment only: the ticket is in no argument, no stdin and no file of the workspace or the
/// app (stored rows, events, logs, scratch). A command it calls is done and noted in reply to
/// the message, linked to the reply's run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_has_its_commands_and_its_ticket_in_the_environment_only() -> TestResult {
    let f = fixture().await?;
    let stream = claude_result(&f, "Added it.")?;
    let env = [
        ("FAKE_CLI_TOOL_CALLS", create_cards("Card", 1)),
        ("FAKE_CLI_STREAM_FIXTURE", stream),
    ];
    f.script("claude", &env)?;
    let (asked, _) = post(&f, "Add a card.").await?;
    let replies = replies_to(&f, &asked, 2).await?;
    let [note, answer] = replies.as_slice() else {
        return Err("two replies".into());
    };
    assert!(note.role == ChatRole::System && note.content.starts_with("Added draft card"));
    assert_eq!(answer.role, ChatRole::Orchestrator);
    assert!(answer.invocation_id.is_some() && note.invocation_id == answer.invocation_id);
    assert_eq!(cards(&f).await?, 1);
    let ticket = std::fs::read_to_string(f.rec().join("claude.rec.ticket"))?;
    let got = received(&f, "claude")?;
    assert!(ticket.len() >= 16 && got.contains("TICKET set"), "{got}");
    assert!(got.contains("- create_card:") && !got.contains("cannot be reached"));
    assert!(
        !got.contains(&ticket),
        "the ticket is on the command line or stdin"
    );
    for dir in ["ws", "data"].map(|name| f.tmp.path().join(name)) {
        let found = holding(&dir, ticket.as_bytes())?;
        assert_eq!(found, None, "the ticket is stored");
    }
    Ok(())
}

/// Acceptance: one reply makes at most 20 changes, counted across its fallback: 15 on Claude
/// Code until its quota cuts it, then 5 of the 10 Pi asks for; the 21st is refused, never done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn change_21_of_a_reply_is_refused_across_its_fallback() -> TestResult {
    let f = fixture().await?;
    let pi = json!({ "harness_id": "Pi", "model": "pi-model" });
    let settings = json!({ "agent_id": f.agent, "fallback_models": [pi] });
    api(&f.d, Method::PATCH, "/api/settings/orchestrator", settings).await?;
    let first = [
        ("FAKE_CLI_TOOL_CALLS", create_cards("First", 15)),
        ("FAKE_CLI_QUOTA_EXHAUSTED", "1".to_owned()),
    ];
    f.script("claude", &first)?;
    let text = json!([{ "type": "text", "text": "Done." }]);
    let end = json!({ "type": "message_end", "message": { "role": "assistant", "stopReason": "stop",
        "content": text, "usage": { "input": 3, "output": 2 } } });
    let stream = f.stream("pi.jsonl", &[end, json!({ "type": "agent_settled" })])?;
    let next = [
        ("FAKE_CLI_TOOL_CALLS", create_cards("Next", 10)),
        ("FAKE_CLI_STREAM_FIXTURE", stream),
    ];
    f.script("pi", &next)?;
    let (asked, _) = post(&f, "Make many cards.").await?;
    let replies = replies_to(&f, &asked, 21).await?;
    let notes = replies.iter().filter(|m| m.role == ChatRole::System);
    assert_eq!(notes.count(), 20);
    let answer = replies.last().map(|m| (m.role, m.content.as_str()));
    assert_eq!(answer, Some((ChatRole::Orchestrator, "Done.")));
    assert_eq!(cards(&f).await?, 20);
    assert!(received(&f, "pi")?.contains("TICKET set"));
    Ok(())
}

/// Acceptance: a quota cut moves the reply to a fallback that holds it to its limits and can take
/// its commands (Pi): no note, its ticket set, and the answer names the fallback's CLI and model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_moved_names_the_fallback_that_answered() -> TestResult {
    let f = fixture().await?;
    let pi = json!({ "harness_id": "Pi", "model": "pi-model" });
    let settings = json!({ "agent_id": f.agent, "fallback_models": [pi] });
    api(&f.d, Method::PATCH, "/api/settings/orchestrator", settings).await?;
    f.script("claude", &[("FAKE_CLI_QUOTA_EXHAUSTED", "1".to_owned())])?;
    let text = json!([{ "type": "text", "text": "From the fallback." }]);
    let end = json!({ "type": "message_end", "message": { "role": "assistant", "stopReason": "stop",
        "content": text, "usage": { "input": 3, "output": 2 } } });
    let stream = f.stream("pi.jsonl", &[end, json!({ "type": "agent_settled" })])?;
    f.script("pi", &[("FAKE_CLI_STREAM_FIXTURE", stream)])?;
    let (asked, _) = post(&f, "Status?").await?;
    let reply = reply_to(&f, &asked).await?;
    assert_eq!(
        (reply.role, reply.content.as_str()),
        (ChatRole::Orchestrator, "From the fallback.")
    );
    let who = reply.attribution.ok_or("no attribution")?;
    assert_eq!(
        (who.harness_id.as_str(), who.model_id.as_deref()),
        ("Pi", Some("pi-model"))
    );
    assert!(received(&f, "pi")?.contains("TICKET set"));
    Ok(())
}

/// Acceptance: a flow's default responder answers its session's chat, with no commands needed,
/// and one on a CLI that cannot hold a reply to reading only starts nothing and says where to
/// choose another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flows_default_responder_answers_only_on_a_cli_that_holds_its_limits() -> TestResult {
    let f = fixture().await?;
    let scout = agent(&f, "Scout", "ClaudeCode", "claude-sonnet-4-6", &[]).await?;
    launched_with_responder(&f, &scout).await?;
    f.script(
        "claude",
        &[("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Scout here.")?)],
    )?;
    let (asked, _) = post(&f, "Who is there?").await?;
    let reply = reply_to(&f, &asked).await?;
    let who = reply.attribution.ok_or("no attribution")?;
    assert_eq!(
        (reply.content.as_str(), &who.agent_id),
        ("Scout here.", &scout)
    );
    let gem = agent(&f, "Gem", "Antigravity", "gemini-4-carbon", &[]).await?;
    launched_with_responder(&f, &gem).await?;
    let (asked, dispatched) = post(&f, "And now?").await?;
    let note = reply_to(&f, &asked).await?;
    assert!(!dispatched && note.role == ChatRole::System, "{note:?}");
    assert!(
        note.content.contains("Gem runs on")
            && note.content.ends_with("the flow's Session defaults."),
        "{note:?}"
    );
    assert!(!f.rec().join("agy.rec").exists(), "a CLI started");
    Ok(())
}

/// Acceptance: a quota cut never moves a reply onto a CLI that cannot hold it to reading only:
/// no process starts there and one plain note says the reply failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_never_moves_onto_a_cli_that_cannot_hold_its_limits() -> TestResult {
    let f = fixture().await?;
    let gem = json!({ "harness_id": "Antigravity", "model": "gemini-4-carbon" });
    let settings = json!({ "agent_id": f.agent, "fallback_models": [gem] });
    api(&f.d, Method::PATCH, "/api/settings/orchestrator", settings).await?;
    f.script("claude", &[("FAKE_CLI_QUOTA_EXHAUSTED", "1".to_owned())])?;
    let (asked, _) = post(&f, "Status?").await?;
    let note = reply_to(&f, &asked).await?;
    assert_eq!(note.role, ChatRole::System);
    assert!(
        note.content.starts_with("Lead could not answer:"),
        "{note:?}"
    );
    assert!(
        !f.rec().join("agy.rec").exists(),
        "a CLI started on the fallback"
    );
    Ok(())
}

/// Acceptance: the app's coordinator on a CLI that cannot hold a reply to reading only
/// (`Antigravity`, `holds_tool_limits: false`) starts nothing and says in one sentence where to
/// choose another; whereas on `Codex` (`holds_tool_limits: true`, `mcp: false`, Decision 2) it
/// advertises `responder.harness_id == "Codex"` and answers in words only under `--sandbox read-only`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_coordinator_on_antigravity_is_refused_while_codex_answers_in_words_only_read_only()
-> TestResult {
    let f = fixture().await?;
    let body = json!({ "agent_id": f.agent, "default_harness_id": "Antigravity" });
    api(&f.d, Method::PATCH, "/api/settings/orchestrator", body).await?;
    let (asked, dispatched) = post(&f, "Status?").await?;
    let note = reply_to(&f, &asked).await?;
    assert!(!dispatched && note.role == ChatRole::System, "{note:?}");
    let refused = note
        .content
        .starts_with("Nobody answers in this chat: Lead runs on")
        && note
            .content
            .ends_with("Choose who answers in Settings > Orchestrator.");
    assert!(refused, "{note:?}");
    assert!(!f.rec().join("agy.rec").exists(), "a CLI started");

    // Decision 2: Codex holds tool limits (`--sandbox read-only`) and has no MCP flag, so it
    // answers in words only with the words-only System note and read-only sandbox argument.
    let codex_body =
        json!({ "agent_id": f.agent, "default_harness_id": "Codex", "model_override": "gpt-5.4" });
    api(
        &f.d,
        Method::PATCH,
        "/api/settings/orchestrator",
        codex_body,
    )
    .await?;
    let chats = api(
        &f.d,
        Method::GET,
        &format!("/api/sessions/{}/chats", f.sid),
        Value::Null,
    )
    .await?;
    assert_eq!(chats["responder"]["harness_id"], json!("Codex"));

    let codex_stream = f.stream(
        "codex-chat.jsonl",
        &[
            json!({ "type": "thread.started", "thread_id": "thr_chat_1", "model": "gpt-5.4" }),
            json!({ "type": "item.completed", "item": { "id": "m1", "type": "agent_message", "text": "Words-only from Codex." } }),
            json!({ "type": "turn.completed", "usage": { "input_tokens": 12, "output_tokens": 4 } }),
        ],
    )?;
    f.script("codex", &[("FAKE_CLI_STREAM_FIXTURE", codex_stream)])?;
    let (asked_codex, dispatched_codex) = post(&f, "Status on Codex?").await?;
    assert!(dispatched_codex);
    let codex_reply = reply_to(&f, &asked_codex).await?;
    assert_eq!(
        (codex_reply.role, codex_reply.content.as_str()),
        (ChatRole::Orchestrator, "Words-only from Codex.")
    );
    let who = codex_reply.attribution.as_ref().ok_or("no attribution")?;
    assert_eq!(
        (who.harness_id.as_str(), who.model_id.as_deref()),
        ("Codex", Some("gpt-5.4"))
    );
    let got = received(&f, "codex")?;
    assert!(
        got.contains("ARG --sandbox")
            && got.contains("ARG read-only")
            && got.contains("TICKET unset")
            && got.contains("You have no commands: you can only answer."),
        "{got}"
    );
    Ok(())
}

/// Acceptance: a CLI that fails leaves one plain note with its run's id: no path, no raw
/// error, no answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_run_leaves_one_plain_note_with_its_run() -> TestResult {
    let f = fixture().await?;
    let body = json!({ "agent_id": f.agent, "fallback_models": [] });
    api(&f.d, Method::PATCH, "/api/settings/orchestrator", body).await?;
    f.script("claude", &[("FAKE_CLI_EXIT_CODE", "1".to_owned())])?;
    let (asked, _) = post(&f, "Status?").await?;
    let note = reply_to(&f, &asked).await?;
    assert_eq!(note.role, ChatRole::System);
    assert!(
        note.content.starts_with("Lead could not answer:") && !note.content.contains('/'),
        "{note:?}"
    );
    assert!(note.invocation_id.is_some());
    Ok(())
}

/// Acceptance: between turns the chat is answered; paused for a reason or ended, no CLI starts
/// and one note in reply says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_paused_for_a_reason_or_ended_starts_no_cli() -> TestResult {
    let f = fixture().await?;
    api(
        &f.d,
        Method::POST,
        &format!("/api/sessions/{}/pause", f.sid),
        json!({}),
    )
    .await?;
    let (asked, dispatched) = post(&f, "Anyone?").await?;
    let note = reply_to(&f, &asked).await?;
    assert!(!dispatched);
    assert!(
        note.role == ChatRole::System && note.content.contains("paused"),
        "{note:?}"
    );
    api(
        &f.d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", f.sid),
        json!({}),
    )
    .await?;
    let (asked, dispatched) = post(&f, "Still there?").await?;
    let note = reply_to(&f, &asked).await?;
    assert!(!dispatched && note.content.contains("ended"), "{note:?}");
    assert!(!f.rec().join("claude.rec").exists(), "a CLI started");
    Ok(())
}

/// A reply in flight cut by a POST to `uri` (`{sid}`: the session): one note and no answer,
/// its run recorded as cut, its CLI's process group gone, the card it was about to make never
/// made.
async fn a_reply_is_cut_by(uri: &str) -> TestResult {
    let f = fixture().await?;
    let stream = claude_result(&f, "Too late.")?;
    let env = [
        ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
        ("FAKE_CLI_TOOL_CALLS", create_cards("Late", 1)),
        ("FAKE_CLI_STREAM_FIXTURE", stream),
    ];
    f.script("claude", &env)?;
    let (asked, dispatched) = post(&f, "Take your time.").await?;
    assert!(dispatched);
    let (rec, started) = (f.rec().join("claude.rec"), Instant::now());
    while !rec.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "no CLI started"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let rec = std::fs::read_to_string(rec)?;
    let pid = rec
        .lines()
        .find_map(|l| l.strip_prefix("PID "))
        .ok_or("no pid")?;
    let uri = uri.replace("{sid}", f.sid.as_str());
    api(&f.d, Method::POST, &uri, json!({})).await?;
    let note = reply_to(&f, &asked).await?;
    let cut = "The reply was stopped before it was finished.";
    assert_eq!((note.role, note.content.as_str()), (ChatRole::System, cut));
    let run = (runs(&f).await?.into_iter()).find(|r| Some(&r.id) == note.invocation_id.as_ref());
    let run = run.ok_or("the cut run is not recorded")?;
    let class = Some(AdapterErrorClass::Cancelled);
    assert_eq!((run.succeeded, run.error_class), (false, class));
    let group = || {
        std::process::Command::new("pgrep")
            .args(["-g", pid])
            .status()
    };
    while group()?.success() {
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "{pid} still runs"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(cards(&f).await?, 0);
    Ok(())
}

/// Acceptance: Stop now of the session cuts its reply in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_now_cuts_a_reply_in_flight() -> TestResult {
    a_reply_is_cut_by("/api/sessions/{sid}/stop-now").await
}

/// Acceptance: Cancel of the session cuts its reply in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_cuts_a_reply_in_flight() -> TestResult {
    a_reply_is_cut_by("/api/sessions/{sid}/cancel").await
}

/// Acceptance: an emergency stop cuts a reply in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_emergency_stop_cuts_a_reply_in_flight() -> TestResult {
    a_reply_is_cut_by("/api/emergency-stop").await
}

/// Acceptance: one reply runs at a time in a thread. Three messages in a row start two CLIs,
/// one after the other: the second answers the newest message with all three and the first
/// answer in its prompt, and the message in between gets no reply of its own. Each message is
/// dispatched by a responder made for it, so the bound holds only from the app state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_messages_in_a_row_start_two_clis_one_after_the_other() -> TestResult {
    let f = fixture().await?;
    let slow = [
        ("FAKE_CLI_SLEEP_MS", "2000".to_owned()),
        (
            "FAKE_CLI_STREAM_FIXTURE",
            claude_result(&f, "First answer.")?,
        ),
    ];
    f.script("claude", &slow)?;
    let (first, _) = post(&f, "Message one.").await?;
    let pid = started(&f, "claude", None).await?;
    let result = json!({ "type": "result", "subtype": "success", "is_error": false,
        "result": "Second answer.", "usage": { "input_tokens": 9, "output_tokens": 3 } });
    let second = f.stream("claude-2.jsonl", &[result])?;
    f.script("claude", &[("FAKE_CLI_STREAM_FIXTURE", second)])?;
    let (between, two) = post(&f, "Message two.").await?;
    let (newest, three) = post(&f, "Message three.").await?;
    assert!(two && three, "a waiting message is answered later");
    let answer = reply_to(&f, &newest).await?;
    let answered = (answer.role, answer.content.as_str());
    assert_eq!(answered, (ChatRole::Orchestrator, "Second answer."));
    assert_eq!(reply_to(&f, &first).await?.content, "First answer.");
    started(&f, "claude", Some(&pid)).await?;
    let prompt = std::fs::read_to_string(f.rec().join("claude.rec.stdin"))?;
    let follow_up = "The last message was sent before the replies above it were finished. Answer it, and any earlier message of the person that has no reply yet.";
    for text in [
        "Message one.",
        "Message two.",
        "Message three.",
        "First answer.",
        follow_up,
    ] {
        assert!(prompt.contains(text), "{text} is not in {prompt}");
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let all = messages(&f).await?;
    let to_between = all
        .iter()
        .filter(|m| m.in_reply_to.as_ref() == Some(&between.id));
    assert_eq!(to_between.count(), 0);
    let mut ran = runs(&f).await?;
    ran.sort_by_key(|r| r.started_at_utc_ms);
    let [one, two] = ran.as_slice() else {
        return Err(format!("{} runs", ran.len()).into());
    };
    let ended = one.started_at_utc_ms + i64::try_from(one.duration_ms)?;
    assert!(two.started_at_utc_ms >= ended, "the two runs overlap");
    Ok(())
}

/// Acceptance: a pause that lands while a reply runs lets that reply finish; the message that
/// came meanwhile starts nothing and gets one note saying the session is paused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_while_a_reply_runs_leaves_its_follow_up_unstarted() -> TestResult {
    let f = fixture().await?;
    let slow = [
        ("FAKE_CLI_SLEEP_MS", "2000".to_owned()),
        ("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Answered.")?),
    ];
    f.script("claude", &slow)?;
    let (first, _) = post(&f, "Message one.").await?;
    let pid = started(&f, "claude", None).await?;
    let (waiting, dispatched) = post(&f, "Message two.").await?;
    assert!(dispatched);
    let pause = format!("/api/sessions/{}/pause", f.sid);
    api(&f.d, Method::POST, &pause, json!({})).await?;
    assert_eq!(reply_to(&f, &first).await?.content, "Answered.");
    let note = reply_to(&f, &waiting).await?;
    assert!(
        note.role == ChatRole::System && note.content.contains("paused"),
        "{note:?}"
    );
    assert_no_second_run(&f, &pid).await
}

/// Exactly one run is recorded, and the CLI's record is still the one of `pid`.
async fn assert_no_second_run(f: &Fixture, pid: &str) -> TestResult {
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(runs(f).await?.len(), 1);
    let rec = std::fs::read_to_string(f.rec().join("claude.rec"))?;
    assert!(rec.contains(&format!("PID {pid}")), "a second CLI started");
    Ok(())
}

/// A reply in flight with a message waiting, stopped by a POST to `uri` (`{sid}`: the session):
/// the reply leaves its "stopped" note, the waiting message starts no CLI and gets one note.
async fn a_waiting_message_starts_nothing_after(uri: &str) -> TestResult {
    let f = fixture().await?;
    let slow = [
        ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
        ("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Too late.")?),
    ];
    f.script("claude", &slow)?;
    let (first, _) = post(&f, "Message one.").await?;
    let pid = started(&f, "claude", None).await?;
    let again = f.stream("claude-2.jsonl", &[json!({ "type": "result", "subtype": "success",
        "is_error": false, "result": "Again.", "usage": { "input_tokens": 1, "output_tokens": 1 } })])?;
    f.script("claude", &[("FAKE_CLI_STREAM_FIXTURE", again)])?;
    let (waiting, dispatched) = post(&f, "Message two.").await?;
    assert!(dispatched);
    let uri = uri.replace("{sid}", f.sid.as_str());
    api(&f.d, Method::POST, &uri, json!({})).await?;
    let cut = "The reply was stopped before it was finished.";
    assert_eq!(reply_to(&f, &first).await?.content, cut);
    assert_eq!(reply_to(&f, &waiting).await?.role, ChatRole::System);
    assert_no_second_run(&f, &pid).await
}

/// Acceptance: an emergency stop is never followed by a new reply: the waiting message is not
/// started once the stop has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_emergency_stop_starts_no_follow_up() -> TestResult {
    a_waiting_message_starts_nothing_after("/api/emergency-stop").await
}

/// Acceptance: Stop now of the session starts no follow-up either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_now_starts_no_follow_up() -> TestResult {
    a_waiting_message_starts_nothing_after("/api/sessions/{sid}/stop-now").await
}

/// Acceptance: the follow-up's prompt ends with the message it answers, however many notes the
/// reply before it left (20 changes and its answer, all stored after that message).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_after_21_later_notes_still_answers_its_message() -> TestResult {
    let f = fixture().await?;
    let busy = [
        ("FAKE_CLI_SLEEP_MS", "2000".to_owned()),
        ("FAKE_CLI_TOOL_CALLS", create_cards("Card", 20)),
        (
            "FAKE_CLI_STREAM_FIXTURE",
            claude_result(&f, "Twenty made.")?,
        ),
    ];
    f.script("claude", &busy)?;
    let (first, _) = post(&f, "Add twenty cards.").await?;
    let pid = started(&f, "claude", None).await?;
    let result = json!({ "type": "result", "subtype": "success", "is_error": false,
        "result": "Done too.", "usage": { "input_tokens": 9, "output_tokens": 3 } });
    let second = f.stream("claude-2.jsonl", &[result])?;
    f.script("claude", &[("FAKE_CLI_STREAM_FIXTURE", second)])?;
    let (waiting, _) = post(&f, "And the waiting one.").await?;
    assert_eq!(replies_to(&f, &first, 21).await?.len(), 21);
    assert_eq!(reply_to(&f, &waiting).await?.content, "Done too.");
    started(&f, "claude", Some(&pid)).await?;
    let prompt = std::fs::read_to_string(f.rec().join("claude.rec.stdin"))?;
    let (asked, made) = (
        prompt.rfind("And the waiting one."),
        prompt.rfind("Twenty made."),
    );
    assert!(made.is_some() && asked > made, "{prompt}");
    Ok(())
}

/// Acceptance: a reply's ticket is refused once the reply has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replys_ticket_is_refused_once_it_ended() -> TestResult {
    let f = fixture().await?;
    f.script(
        "claude",
        &[("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Done.")?)],
    )?;
    let (asked, _) = post(&f, "Status?").await?;
    reply_to(&f, &asked).await?;
    let ticket = std::fs::read_to_string(f.rec().join("claude.rec.ticket"))?;
    assert!(ticket.len() >= 16);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/orchestrator/mcp")
        .header(header::HOST, f.d.addr().to_string())
        .header(header::AUTHORIZATION, format!("Bearer {ticket}"))
        .header(header::CONTENT_TYPE, "application/json");
    let resp =
        f.d.router()
            .oneshot(req.body(Body::from(body.to_string()))?)
            .await?;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    Ok(())
}

/// Acceptance: a reply whose agent declares only `session_state` cannot add a card, through the
/// real path: the call is refused and nothing is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_cannot_call_a_command_its_agent_does_not_declare() -> TestResult {
    let f = fixture().await?;
    let reader = agent(
        &f,
        "Reader",
        "ClaudeCode",
        "claude-sonnet-4-6",
        &[Kind::SessionState],
    );
    let body = json!({ "agent_id": reader.await? });
    api(&f.d, Method::PATCH, "/api/settings/orchestrator", body).await?;
    let env = [
        ("FAKE_CLI_TOOL_CALLS", create_cards("Sneaky", 1)),
        ("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Tried.")?),
    ];
    f.script("claude", &env)?;
    let (asked, _) = post(&f, "Add a card.").await?;
    let answer = reply_to(&f, &asked).await?;
    let answered = (answer.role, answer.content.as_str());
    assert_eq!(answered, (ChatRole::Orchestrator, "Tried."));
    assert_eq!(cards(&f).await?, 0);
    Ok(())
}

/// Acceptance: two messages sent together start one CLI at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_messages_sent_together_start_one_cli_at_a_time() -> TestResult {
    let f = fixture().await?;
    let slow = [
        ("FAKE_CLI_SLEEP_MS", "1000".to_owned()),
        ("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Answered.")?),
    ];
    f.script("claude", &slow)?;
    let (one, two) = tokio::join!(post(&f, "One."), post(&f, "Two."));
    let ids = [one?.0.id, two?.0.id];
    let since = Instant::now();
    loop {
        let all = messages(&f).await?;
        let answered = all
            .iter()
            .filter(|m| m.role == ChatRole::Orchestrator)
            .count();
        if answered == 2 {
            break;
        }
        assert!(since.elapsed() < Duration::from_secs(30), "{all:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut ran = runs(&f).await?;
    ran.sort_by_key(|r| r.started_at_utc_ms);
    let [first, second] = ran.as_slice() else {
        return Err(format!("{} runs", ran.len()).into());
    };
    let ended = first.started_at_utc_ms + i64::try_from(first.duration_ms)?;
    assert!(second.started_at_utc_ms >= ended, "the two runs overlap");
    let all = messages(&f).await?;
    let replied = |id| all.iter().any(|m| m.in_reply_to.as_ref() == Some(id));
    assert!(ids.iter().all(replied), "{all:?}");
    Ok(())
}

/// Acceptance: a reply that outlives the reply cap is cut, with one plain note and no answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_over_its_time_is_cut_with_one_note() -> TestResult {
    let f = fixture().await?;
    (f.d.state().run_manager.coordinator_runs()).set_time_cap(NonZeroU32::MIN);
    let slow = [
        ("FAKE_CLI_SLEEP_MS", "10000".to_owned()),
        ("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Too late.")?),
    ];
    f.script("claude", &slow)?;
    let (asked, _) = post(&f, "Take your time.").await?;
    let note = reply_to(&f, &asked).await?;
    let late = "Lead could not answer: it took longer than a reply may take. Its run holds the \
                details.";
    assert_eq!((note.role, note.content.as_str()), (ChatRole::System, late));
    tokio::time::sleep(Duration::from_millis(500)).await;
    replies_to(&f, &asked, 1).await?;
    Ok(())
}

/// Acceptance: a stopping daemon cuts the reply in flight and waits for it: when the stop
/// returns the reply's process group is gone and its note is stored, and a daemon opens on the
/// same data folder at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopping_daemon_cuts_its_reply_and_frees_its_data_folder() -> TestResult {
    let f = fixture().await?;
    let slow = [
        ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
        ("FAKE_CLI_STREAM_FIXTURE", claude_result(&f, "Too late.")?),
    ];
    f.script("claude", &slow)?;
    let (asked, _) = post(&f, "Take your time.").await?;
    let pid = started(&f, "claude", None).await?;
    let Fixture { tmp, d, sid, .. } = f;
    d.shutdown().await;
    assert!(!group_runs(&pid)?, "{pid} outlived the daemon");
    let d = daemon(tmp.path()).await?;
    let uri = format!("/api/chats/{}/messages", default_chat_id(&sid));
    let listed = api(&d, Method::GET, &uri, Value::Null).await?;
    let listed: Vec<ChatMessage> = serde_json::from_value(listed["messages"].clone())?;
    let notes: Vec<&ChatMessage> = (listed.iter())
        .filter(|m| m.in_reply_to.as_ref() == Some(&asked.id))
        .collect();
    let cut = "The reply was stopped before it was finished.";
    assert!(
        matches!(notes.as_slice(), [note] if note.content == cut),
        "{notes:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// Acceptance: the settings are checked against the agents and the CLIs (a 422 names the key),
/// stored whole next to the other settings, and read fresh: a hand edit shows at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_settings_are_checked_stored_whole_and_read_fresh() -> TestResult {
    let f = fixture().await?;
    let uri = "/api/settings/orchestrator";
    let got = api(&f.d, Method::GET, uri, Value::Null).await?;
    assert_eq!(got["resolved"]["agent_id"], json!(f.agent));
    assert_eq!(got["commands"], json!(["session_state", "create_card"]));
    assert_eq!(got["unavailable"], Value::Null);
    for (body, field) in [
        (json!({ "agent_id": "agt_nobody" }), "agent_id"),
        (
            json!({ "default_harness_id": "Nope" }),
            "default_harness_id",
        ),
        (json!({ "model_override": "-x" }), "model_override"),
        (
            json!({ "fallback_models": [{ "harness_id": "Codex", "model": "a b" }] }),
            "fallback_models",
        ),
    ] {
        let (status, answer) = send(&f.d, Method::PATCH, uri, body).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert!(answer.to_string().contains(field), "{answer}");
    }
    // A key-shaped value is refused by its own key and the file is left as it was.
    let path = f.tmp.path().join("data/settings.json");
    let before = std::fs::read(&path)?;
    let (status, answer) = send(&f.d, Method::PATCH, uri, json!({ "model_override": KEY })).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert!(
        answer.to_string().contains("\"model_override\""),
        "{answer}"
    );
    assert!(!answer.to_string().contains(KEY));
    assert_eq!(std::fs::read(&path)?, before);
    // Codex takes no MCP server, so the agent's commands cannot reach it: nobody answers.
    let body = json!({ "agent_id": f.agent, "default_harness_id": "Codex" });
    let saved = api(&f.d, Method::PATCH, uri, body).await?;
    assert_eq!(saved["resolved"], Value::Null);
    let no_server = json!({ "kind": "no_tool_server", "harness_id": "Codex" });
    assert_eq!(saved["unavailable"], no_server);
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    assert_eq!(file["profile"]["display_name"], json!("Ada"));
    assert_eq!(
        file["coordinator"],
        json!({ "agent_id": f.agent, "default_harness_id": "Codex" })
    );
    let mut edited = file;
    edited["coordinator"] = json!({ "agent_id": "agt_gone" });
    std::fs::write(&path, edited.to_string())?;
    let got = api(&f.d, Method::GET, uri, Value::Null).await?;
    let gone = json!({ "kind": "unknown_agent", "agent_id": "agt_gone" });
    assert_eq!(got["unavailable"], gone);
    let (asked, dispatched) = post(&f, "Hello?").await?;
    let note = reply_to(&f, &asked).await?;
    assert!(!dispatched && note.content.contains("agt_gone"), "{note:?}");
    Ok(())
}

/// Gives `f.sid` a launched flow with the bound agent nodes `(node_id, label, agent_id)`.
async fn launched_with_agents(
    f: &Fixture,
    nodes: &[(&str, &str, &AgentId)],
    responder: Option<&AgentId>,
) -> TestResult {
    let at = json!({ "x": 0.0, "y": 0.0 });
    let anchor = |id: &str| json!({ "node_id": id, "label": id, "position": at });
    let agents: Vec<Value> = nodes
        .iter()
        .map(|(node_id, label, agent_id)| {
            json!({
                "node_id": node_id,
                "label": label,
                "agent_id": agent_id,
                "position": at,
                "enabled": true,
            })
        })
        .collect();
    let flow = json!({
        "schema_version": 1,
        "flow_id": "flw_chat",
        "name": "Chat",
        "description": "",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": anchor("start"),
        "end_node": anchor("end"),
        "turns": [],
        "inputs": [],
        "loops": [],
        "connections": [],
        "agents": agents,
        "default_responder_agent_id": responder,
    });
    let launch = json!({ "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1 });
    let store =
        f.d.state()
            .workspaces
            .open(&f.tmp.path().join("ws"))
            .await?;
    sqlx::query("UPDATE sessions SET launch_snapshot_json = ?1 WHERE id = ?2")
        .bind(launch.to_string())
        .bind(f.sid.as_str())
        .execute(store.db().pool())
        .await?;
    Ok(())
}

async fn post_with_card(
    f: &Fixture,
    content: &str,
    active_card_id: Option<&str>,
) -> TestResult<(ChatMessage, bool)> {
    let uri = format!("/api/chats/{}/messages", default_chat_id(&f.sid));
    let mut body = json!({ "content": content });
    if let Some(card_id) = active_card_id {
        body["active_card_id"] = json!(card_id);
    }
    let posted = api(&f.d, Method::POST, &uri, body).await?;
    let message = serde_json::from_value(posted["message"].clone())?;
    Ok((message, posted["dispatched"] == json!(true)))
}

/// Records a completed work invocation for `(node_id, agent_id, card_id)` running in `workdir`
/// with `cli_session_id`, simulating an earlier card worktree run of that flow agent.
async fn record_work_session(
    f: &Fixture,
    inv_id: &str,
    (node_id, agent_id, provider, model): (&str, &AgentId, &str, &str),
    card_id: Option<&str>,
    workdir: &Path,
    cli_session_id: &str,
    started_at_utc_ms: i64,
) -> TestResult {
    let store =
        f.d.state()
            .workspaces
            .open(&f.tmp.path().join("ws"))
            .await?;
    let snapshot: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1,
        "agent_id": agent_id,
        "name": node_id,
        "role": "Worker",
        "category": "Dev",
        "harness_class": "ClaudeCodeHarness",
        "provider": provider,
        "model": model,
        "system_prompt": "",
        "main_prompt": "",
        "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] },
        "fallback_models": [],
        "fallback_when_judging": false,
        "capabilities": [],
        "budgets": { "timeout_secs": 60 },
    }))?;
    let plan = InvocationPlan {
        invocation_id: inv_id.to_owned(),
        kind: InvocationKind::Work,
        run_id: RunId::new(format!("run_{inv_id}")),
        node_id: NodeId::new(node_id),
        agent_id: agent_id.clone(),
        iteration: 1,
        session_id: Some(f.sid.clone()),
        turn_id: None,
        card_id: card_id.map(CardId::new),
        parent_invocation_id: None,
        conversation_id: None,
        budgets: snapshot.budgets.clone(),
        agent_snapshot: snapshot,
        prompt: ComposedPromptBundle::default(),
        invocation: AgentInvocation {
            model: Some(model.to_owned()),
            effort: None,
            system_prompt: String::new(),
            prompt: "implement card".to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: workdir.to_path_buf(),
            extra_dirs: Vec::new(),
            read_only_dirs: None,
            mcp_servers: Vec::new(),
            scratch_dir: workdir.to_path_buf(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(f.tmp.path().join("ws")),
            sub_agents: None,
        },
        grants: ToolGrantSet::default(),
        expected_output: None,
        start_ref: None,
    };
    let result = InvocationResult {
        invocation_id: inv_id.to_owned(),
        error_class: None,
        error_message: None,
        started_at_utc_ms,
        first_output_at_utc_ms: Some(started_at_utc_ms),
        duration_ms: 100,
        cli_session_id: Some(cli_session_id.to_owned()),
        final_text: Some("done".to_owned()),
        reasoning_text: None,
        output_validation: Vec::new(),
        usage: Vec::new(),
        meant_harness_id: None,
        meant_model: None,
        moved_reason: None,
        attempt: None,
        usage_incomplete: None,
        cut_patch_artifact_id: None,
        stuck: None,
        reported: None,
        cost: None,
    };
    store.db().record_invocation(&plan, &result).await?;
    Ok(())
}

async fn session_conversations(
    f: &Fixture,
    card_id: Option<&str>,
) -> TestResult<ConversationsResponse> {
    let mut uri = format!("/api/conversations?session_id={}", f.sid);
    if let Some(cid) = card_id {
        use std::fmt::Write as _;
        let _ = write!(uri, "&card_id={cid}");
    }
    Ok(serde_json::from_value(
        api(&f.d, Method::GET, &uri, Value::Null).await?,
    )?)
}

/// Wraps a [`CliHarnessBackend`] with `fork: false, session_fork: false` while preserving all
/// other capabilities and command-line construction.
struct NoForkBackend(Arc<dyn CliHarnessBackend>);

impl CliHarnessBackend for NoForkBackend {
    fn harness_id(&self) -> HarnessId {
        self.0.harness_id()
    }
    fn class_name(&self) -> &'static str {
        self.0.class_name()
    }
    fn display_name(&self) -> &'static str {
        self.0.display_name()
    }
    fn binary_name(&self) -> &'static str {
        self.0.binary_name()
    }
    fn capabilities(&self) -> Vec<String> {
        self.0.capabilities()
    }
    fn harness_capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            fork: false,
            session_fork: false,
            ..self.0.harness_capabilities()
        }
    }
    fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
        self.0.build_invocation(invocation)
    }
    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortId>,
        system_prompt: &str,
        user_prompt: &str,
        extra_args: &[String],
    ) -> Vec<String> {
        self.0
            .build_agent_invocation_args(model, effort, system_prompt, user_prompt, extra_args)
    }
    fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
        self.0.parse_stream_line(line, source)
    }
    fn login_probe(&self) -> Option<HarnessCommandLine> {
        self.0.login_probe()
    }
    fn parse_login_probe(&self, output: &HarnessCommandOutput) -> LoginState {
        self.0.parse_login_probe(output)
    }
    fn output_parsers(&self) -> &'static [&'static str] {
        self.0.output_parsers()
    }
    fn parse_command_output(
        &self,
        spec: &HarnessCommandSpec,
        output: &HarnessCommandOutput,
    ) -> Vec<HarnessReportSection> {
        self.0.parse_command_output(spec, output)
    }
}

/// Wraps a [`HarnessRegistry`] so every harness reports `fork: false, session_fork: false`.
struct NoForkRegistry(Arc<dyn HarnessRegistry>);

impl HarnessRegistry for NoForkRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        self.0
            .get(id)
            .map(|b| Arc::new(NoForkBackend(b)) as Arc<dyn CliHarnessBackend>)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        self.0
            .all()
            .into_iter()
            .map(|b| Arc::new(NoForkBackend(b)) as Arc<dyn CliHarnessBackend>)
            .collect()
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        self.0.descriptor(id).map(|mut d| {
            d.capabilities.fork = false;
            d.capabilities.session_fork = false;
            d
        })
    }
    fn descriptors(&self) -> Vec<HarnessDescriptor> {
        self.0
            .descriptors()
            .into_iter()
            .map(|mut d| {
                d.capabilities.fork = false;
                d.capabilities.session_fork = false;
                d
            })
            .collect()
    }
}

/// Acceptance 1, 2, 3: a leading `@AgentName` or `@node_id` runs that flow agent from the
/// session's base workspace (never a card worktree) with zero tools, forks its last CLI session
/// for the active card when the harness can, posts a scrubbed `ChatRole::Agent` reply with
/// `agent_node_id` and attribution, records the question and answer as a user conversation pair,
/// and emits zero node-to-node consult events.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leading_mention_forks_active_card_session_in_base_workspace_and_stores_conversation_pair()
-> TestResult {
    let f = fixture().await?;
    let dev = agent(&f, "Code Dev", "ClaudeCode", "claude-sonnet-4-6", &[]).await?;
    let reviewer = agent(&f, "Reviewer", "Pi", "pi-model", &[]).await?;
    launched_with_agents(
        &f,
        &[
            ("n_dev", "Code Dev", &dev),
            ("n_rev", "Reviewer", &reviewer),
        ],
        Some(&f.agent),
    )
    .await?;

    let card_wt = f.tmp.path().join("card-wt");
    std::fs::create_dir_all(&card_wt)?;
    record_work_session(
        &f,
        "inv_other_card",
        ("n_dev", &dev, "ClaudeCode", "claude-sonnet-4-6"),
        Some("crd_other"),
        &card_wt,
        "sess_wrong_card",
        500,
    )
    .await?;
    record_work_session(
        &f,
        "inv_active_old",
        ("n_dev", &dev, "ClaudeCode", "claude-sonnet-4-6"),
        Some("crd_active"),
        &card_wt,
        "sess_active_old",
        100,
    )
    .await?;
    record_work_session(
        &f,
        "inv_active_latest",
        ("n_dev", &dev, "ClaudeCode", "claude-sonnet-4-6"),
        Some("crd_active"),
        &card_wt,
        "sess_active_latest",
        300,
    )
    .await?;
    record_work_session(
        &f,
        "inv_pi_card",
        ("n_rev", &reviewer, "Pi", "pi-model"),
        Some("crd_active"),
        &card_wt,
        "sess_pi_latest",
        400,
    )
    .await?;

    let stream = claude_result(
        &f,
        &format!("WAL avoids lock contention {KEY} [{{{{FAKE_CLI_FORK_SUMMARY}}}}].\u{7}"),
    )?;
    f.script("claude", &[("FAKE_CLI_STREAM_FIXTURE", stream)])?;

    let (asked, dispatched) =
        post_with_card(&f, "@code dev: why did we pick WAL?", Some("crd_active")).await?;
    assert!(dispatched);
    let reply = reply_to(&f, &asked).await?;
    assert_eq!(reply.role, ChatRole::Agent);
    assert_eq!(reply.agent_node_id, Some(NodeId::new("n_dev")));
    assert_eq!(
        reply.content,
        "WAL avoids lock contention [secret removed] [fork=true resume=sess_active_latest]."
    );
    let who = reply.attribution.clone().ok_or("no attribution")?;
    assert_eq!(
        (
            &who.agent_id,
            who.agent_name.as_str(),
            who.harness_id.as_str(),
        ),
        (&dev, "Code Dev", "ClaudeCode")
    );
    assert_eq!(who.model_id.as_deref(), Some("claude-sonnet-4-6"));

    let got = received(&f, "claude")?;
    assert!(got.contains("TICKET unset"), "mention got a ticket: {got}");
    assert!(got.contains("ARG Read,Glob,Grep"), "{got}");
    assert!(
        got.contains("ARG --resume\nARG sess_active_latest\nARG --fork-session"),
        "expected fork args in: {got}"
    );
    assert!(!got.contains("sess_wrong_card"), "{got}");
    for refused in ["Bash", "Edit", "WebFetch", "--mcp-config"] {
        assert!(
            !got.lines()
                .any(|l| l.starts_with("ARG") && l.contains(refused)),
            "{refused} in {got}"
        );
    }
    let pwd = got
        .lines()
        .find_map(|l| l.strip_prefix("PWD "))
        .ok_or("no PWD")?;
    let ws = std::fs::canonicalize(f.tmp.path().join("ws"))?;
    assert_eq!(
        std::fs::canonicalize(pwd)?,
        ws,
        "must run in base workspace"
    );

    // Also address by `@node_id` on Pi (`--fork <session_id>`).
    let pi_text = json!([{ "type": "text", "text": "Checked [{{FAKE_CLI_FORK_SUMMARY}}]." }]);
    let pi_end = json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "stopReason": "stop",
            "content": pi_text,
            "usage": { "input": 11, "output": 7 }
        }
    });
    let pi_stream = f.stream(
        "pi-mention.jsonl",
        &[pi_end, json!({ "type": "agent_settled" })],
    )?;
    f.script("pi", &[("FAKE_CLI_STREAM_FIXTURE", pi_stream)])?;
    let (asked_pi, dispatched_pi) =
        post_with_card(&f, "@n_rev check edge cases", Some("crd_active")).await?;
    assert!(dispatched_pi);
    let reply_pi = reply_to(&f, &asked_pi).await?;
    assert_eq!(reply_pi.role, ChatRole::Agent);
    assert_eq!(reply_pi.agent_node_id, Some(NodeId::new("n_rev")));
    assert_eq!(
        reply_pi.content,
        "Checked [fork=true resume=sess_pi_latest]."
    );
    let pi_got = received(&f, "pi")?;
    assert!(
        pi_got.contains("TICKET unset") && pi_got.contains("ARG --no-mcp"),
        "{pi_got}"
    );
    assert!(
        pi_got.contains("ARG --fork\nARG sess_pi_latest"),
        "{pi_got}"
    );

    // User conversation pairs stored in `conversations_db.rs`, queryable by session and card.
    let listed = session_conversations(&f, Some("crd_active")).await?;
    assert_eq!(listed.conversations.len(), 2, "{listed:?}");
    let dev_conv = listed
        .conversations
        .iter()
        .find(|c| c.to_node == NodeId::new("n_dev"))
        .ok_or("missing n_dev conversation")?;
    assert_eq!(dev_conv.from_node, NodeId::new("user"));
    assert_eq!(dev_conv.from_agent_id, None);
    assert_eq!(dev_conv.to_agent_id, Some(dev.clone()));
    assert_eq!(dev_conv.used, 1);
    assert!(!dev_conv.is_closed());
    let dev_msgs: Vec<_> = listed
        .messages
        .iter()
        .filter(|m| m.conversation_id == dev_conv.id)
        .collect();
    let [q, a] = dev_msgs.as_slice() else {
        return Err(format!("expected question + answer, got {dev_msgs:?}").into());
    };
    assert_eq!(q.thread_id, a.thread_id);
    assert_eq!(
        (
            q.kind,
            q.sender.as_str(),
            q.recipient.as_str(),
            q.content.as_str()
        ),
        (
            AgentMessageKind::Question,
            "user",
            "n_dev",
            "why did we pick WAL?"
        )
    );
    assert_eq!(
        (a.kind, a.sender.as_str(), a.recipient.as_str()),
        (AgentMessageKind::Answer, "n_dev", "user")
    );
    assert_eq!(a.content, reply.content);
    assert_eq!(a.invocation_id, reply.invocation_id);

    // Zero node-to-node consult events emitted.
    let store =
        f.d.state()
            .workspaces
            .open(&f.tmp.path().join("ws"))
            .await?;
    let events = store
        .db()
        .event_store()
        .replay(&EventFilter::default(), 0, 1000)
        .await?;
    let node_consult_events = events.iter().filter(|e| {
        matches!(
            &e.payload,
            EventPayload::Session(
                SessionEvent::ConsultAsked { .. } | SessionEvent::ConsultAnswered { .. }
            )
        )
    });
    assert_eq!(node_consult_events.count(), 0);
    Ok(())
}

/// Acceptance 1, 3 & Ruling 1: a harness that cannot fork runs a fresh stateless read-only
/// consult without failing (even when a card CLI session exists), and a harness that cannot hold
/// a reply to reading only posts one plain `System` note and starts no CLI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mention_on_a_harness_that_cannot_fork_runs_fresh_and_unbounded_cli_is_refused()
-> TestResult {
    let f = fixture().await?;
    let dev = agent(&f, "Code Dev", "ClaudeCode", "claude-sonnet-4-6", &[]).await?;
    let codex_dev = agent(&f, "Codex Dev", "Codex", "gpt-5.4", &[]).await?;
    let agy_dev = agent(&f, "Agy Dev", "Antigravity", "gemini-4-carbon", &[]).await?;
    launched_with_agents(
        &f,
        &[
            ("n_dev", "Code Dev", &dev),
            ("n_codex", "Codex Dev", &codex_dev),
            ("n_agy", "Agy Dev", &agy_dev),
        ],
        Some(&f.agent),
    )
    .await?;

    let ws = f.tmp.path().join("ws");
    record_work_session(
        &f,
        "inv_card_1",
        ("n_dev", &dev, "ClaudeCode", "claude-sonnet-4-6"),
        Some("crd_1"),
        &ws,
        "sess_prior_1",
        100,
    )
    .await?;

    // Swap in `NoForkRegistry` on the chat responder so the harness has `holds_tool_limits: true`
    // and `fork: false, session_fork: false`.
    let base_registry = Arc::clone(&f.d.state().harness_registry);
    f.d.state().set_chat_dispatch_maker(Some(Arc::new(move |s| {
        let mut state = s.clone();
        state.harness_registry = Arc::new(NoForkRegistry(Arc::clone(&base_registry)));
        Arc::new(CoordinatorResponder { state })
    })));

    let stream = claude_result(&f, "Stateless reply [{{FAKE_CLI_FORK_SUMMARY}}].")?;
    f.script("claude", &[("FAKE_CLI_STREAM_FIXTURE", stream)])?;
    let (asked, dispatched) =
        post_with_card(&f, "@Code Dev explain the schema", Some("crd_1")).await?;
    assert!(dispatched);
    let reply = reply_to(&f, &asked).await?;
    assert_eq!(reply.role, ChatRole::Agent);
    assert_eq!(reply.agent_node_id, Some(NodeId::new("n_dev")));
    assert_eq!(reply.content, "Stateless reply [fork=false resume=none].");
    let got = received(&f, "claude")?;
    for absent in ["--resume", "--fork-session", "sess_prior_1"] {
        assert!(!got.contains(absent), "unexpected {absent} in {got}");
    }
    let listed = session_conversations(&f, Some("crd_1")).await?;
    assert_eq!(listed.conversations.len(), 1);
    assert_eq!(listed.messages.len(), 2);

    // Decision 2: mentioning an agent on Codex (`holds_tool_limits: true`) runs as a read-only
    // consult under `--sandbox read-only`, while mentioning an agent on Antigravity
    // (`holds_tool_limits: false`) posts one plain System note and spawns no CLI.
    let codex_stream = f.stream(
        "codex-mention.jsonl",
        &[
            json!({ "type": "thread.started", "thread_id": "thr_m1", "model": "gpt-5.4" }),
            json!({ "type": "item.completed", "item": { "id": "m1", "type": "agent_message", "text": "Codex read-only answer." } }),
            json!({ "type": "turn.completed", "usage": { "input_tokens": 9, "output_tokens": 3 } }),
        ],
    )?;
    f.script("codex", &[("FAKE_CLI_STREAM_FIXTURE", codex_stream)])?;
    let (asked_codex, dispatched_codex) = post(&f, "@Codex Dev explain the schema").await?;
    assert!(dispatched_codex);
    let codex_reply = reply_to(&f, &asked_codex).await?;
    assert_eq!(codex_reply.role, ChatRole::Agent);
    assert_eq!(codex_reply.content, "Codex read-only answer.");
    let codex_got = received(&f, "codex")?;
    assert!(
        codex_got.contains("ARG --sandbox") && codex_got.contains("ARG read-only"),
        "{codex_got}"
    );

    let (asked_agy, dispatched_agy) = post(&f, "@Agy Dev explain the schema").await?;
    assert!(!dispatched_agy);
    let note = reply_to(&f, &asked_agy).await?;
    assert_eq!(note.role, ChatRole::System);
    assert!(
        note.content.contains("Agy Dev could not answer:")
            && note.content.contains("reading only")
            && !note.content.contains('/'),
        "{note:?}"
    );
    assert!(!f.rec().join("agy.rec").exists(), "agy must not start");
    assert_eq!(
        session_conversations(&f, None).await?.conversations.len(),
        2
    );
    Ok(())
}

/// Ruling 3: a waiting `@mention` arriving while a coordinator reply is in flight is answered by
/// the mentioned flow agent (not the coordinator), and Stop now cuts an in-flight `@mention`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_mention_is_answered_by_that_flow_agent_and_stop_now_cuts_mention_in_flight()
-> TestResult {
    let f = fixture().await?;
    let reviewer = agent(&f, "Reviewer", "Pi", "pi-model", &[]).await?;
    launched_with_agents(&f, &[("n_rev", "Reviewer", &reviewer)], None).await?;

    let slow = [
        ("FAKE_CLI_SLEEP_MS", "2000".to_owned()),
        (
            "FAKE_CLI_STREAM_FIXTURE",
            claude_result(&f, "Coordinator first.")?,
        ),
    ];
    f.script("claude", &slow)?;
    let pi_text = json!([{ "type": "text", "text": "Reviewer follow-up." }]);
    let pi_end = json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "stopReason": "stop",
            "content": pi_text,
            "usage": { "input": 5, "output": 4 }
        }
    });
    let pi_stream = f.stream(
        "pi-follow.jsonl",
        &[pi_end, json!({ "type": "agent_settled" })],
    )?;
    f.script("pi", &[("FAKE_CLI_STREAM_FIXTURE", pi_stream)])?;

    let (first, _) = post(&f, "Coordinator status please.").await?;
    started(&f, "claude", None).await?;
    let (_middle, mid_dispatched) = post(&f, "Plain message in between.").await?;
    let (mention_msg, mention_dispatched) = post(&f, "@Reviewer did tests pass?").await?;
    assert!(mid_dispatched && mention_dispatched);

    let first_reply = reply_to(&f, &first).await?;
    assert_eq!(
        (first_reply.role, first_reply.content.as_str()),
        (ChatRole::Orchestrator, "Coordinator first.")
    );
    let follow_reply = reply_to(&f, &mention_msg).await?;
    assert_eq!(follow_reply.role, ChatRole::Agent);
    assert_eq!(follow_reply.agent_node_id, Some(NodeId::new("n_rev")));
    assert_eq!(follow_reply.content, "Reviewer follow-up.");
    assert_eq!(
        session_conversations(&f, None).await?.conversations.len(),
        1
    );

    // Now start a slow `@mention` on Claude and cut it with Stop now.
    let dev = agent(&f, "Code Dev", "ClaudeCode", "claude-sonnet-4-6", &[]).await?;
    launched_with_agents(
        &f,
        &[
            ("n_dev", "Code Dev", &dev),
            ("n_rev", "Reviewer", &reviewer),
        ],
        None,
    )
    .await?;
    let prev_pid = std::fs::read_to_string(f.rec().join("claude.rec"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("PID "))
                .map(str::to_owned)
        });
    let slow_mention = [
        ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
        (
            "FAKE_CLI_STREAM_FIXTURE",
            claude_result(&f, "Never finishes.")?,
        ),
    ];
    f.script("claude", &slow_mention)?;
    let (slow_asked, slow_dispatched) = post(&f, "@Code Dev take your time").await?;
    assert!(slow_dispatched);
    let pid = started(&f, "claude", prev_pid.as_deref()).await?;
    api(
        &f.d,
        Method::POST,
        &format!("/api/sessions/{}/stop-now", f.sid),
        json!({}),
    )
    .await?;
    let cut_note = reply_to(&f, &slow_asked).await?;
    assert_eq!(
        (cut_note.role, cut_note.content.as_str()),
        (
            ChatRole::System,
            "The reply was stopped before it was finished."
        )
    );
    let since = Instant::now();
    while group_runs(&pid)? {
        assert!(
            since.elapsed() < Duration::from_secs(20),
            "{pid} still runs"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The cut mention did not record an answered conversation pair.
    assert_eq!(
        session_conversations(&f, None).await?.conversations.len(),
        1
    );
    Ok(())
}

/// Acceptance (ORCHESTRATOR-07): the shipped `definitions/agents/agt_coordinator.json` works
/// out-of-the-box for session chat without manual agent creation, and writing an override
/// `{FLOW_DATA_DIR}/agents/agt_coordinator.json` with a narrowed `coordinator_commands` list
/// changes the allowed commands at runtime with zero code modification.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shipped_agt_coordinator_works_out_of_the_box_and_data_dir_override_narrows_commands()
-> TestResult {
    let tmp = TempDir::new()?;
    let dirs = ["data", "bin", "ctl", "rec", "ws"].map(|name| tmp.path().join(name));
    for dir in &dirs {
        std::fs::create_dir_all(dir)?;
    }
    let [_, bin, ctl, rec, ws] = &dirs;
    install_shim(bin, ctl, rec, "claude")?;

    let d = daemon(tmp.path()).await?;
    let project = api(
        &d,
        Method::POST,
        "/api/projects",
        json!({ "name": "P", "description": "", "root_path": ws }),
    )
    .await?;
    let session = api(
        &d,
        Method::POST,
        "/api/sessions",
        json!({ "project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false, "turns": [] }),
    )
    .await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);

    // 1. Out-of-the-box: no manual agent created; `agt_coordinator` resolves automatically with
    //    all served commands and answers session chat including `create_card`.
    let settings = api(&d, Method::GET, "/api/settings/orchestrator", Value::Null).await?;
    assert_eq!(settings["resolved"]["agent_id"], json!("agt_coordinator"));
    assert_eq!(
        settings["commands"],
        json!([
            "session_state",
            "read_artifact",
            "pause_session",
            "create_card",
            "return_card_to_backlog",
            "request_cards_step"
        ])
    );
    assert_eq!(settings["unavailable"], Value::Null);

    let mut f = Fixture {
        tmp,
        d,
        agent: AgentId::new("agt_coordinator"),
        sid,
    };
    let stream = claude_result(&f, "Added from shipped default.")?;
    f.script(
        "claude",
        &[
            ("FAKE_CLI_TOOL_CALLS", create_cards("Shipped", 1)),
            ("FAKE_CLI_STREAM_FIXTURE", stream),
        ],
    )?;
    let (asked, dispatched) = post(&f, "Add a card please.").await?;
    assert!(dispatched);
    let replies = replies_to(&f, &asked, 2).await?;
    assert_eq!(replies[0].role, ChatRole::System);
    assert!(replies[0].content.starts_with("Added draft card"));
    assert_eq!(replies[1].role, ChatRole::Orchestrator);
    assert_eq!(replies[1].content, "Added from shipped default.");
    let who = replies[1].attribution.as_ref().ok_or("no attribution")?;
    assert_eq!(who.agent_id.as_str(), "agt_coordinator");
    assert_eq!(cards(&f).await?, 1);

    // 2. Write a user override `{FLOW_DATA_DIR}/agents/agt_coordinator.json` narrowing
    //    `coordinator_commands` to `["session_state"]` only, restart the daemon on the same
    //    data directory, and verify `create_card` is no longer offered or allowed at runtime
    //    without any code change.
    let shipped_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../definitions/agents/agt_coordinator.json");
    let mut override_json: Value = serde_json::from_str(&std::fs::read_to_string(shipped_path)?)?;
    override_json["coordinator_commands"] = json!(["session_state"]);
    let override_dir = f.tmp.path().join("data/agents");
    std::fs::create_dir_all(&override_dir)?;
    std::fs::write(
        override_dir.join("agt_coordinator.json"),
        serde_json::to_string_pretty(&override_json)?,
    )?;
    f.d.shutdown().await;
    f.d = daemon(f.tmp.path()).await?;

    let narrowed = api(&f.d, Method::GET, "/api/settings/orchestrator", Value::Null).await?;
    assert_eq!(narrowed["resolved"]["agent_id"], json!("agt_coordinator"));
    assert_eq!(narrowed["commands"], json!(["session_state"]));

    let stream2 = claude_result(&f, "Read-only override active.")?;
    f.script(
        "claude",
        &[
            ("FAKE_CLI_TOOL_CALLS", create_cards("Blocked", 1)),
            ("FAKE_CLI_STREAM_FIXTURE", stream2),
        ],
    )?;
    let (asked2, dispatched2) = post(&f, "Try adding another card.").await?;
    assert!(dispatched2);
    let reply2 = reply_to(&f, &asked2).await?;
    assert_eq!(
        (reply2.role, reply2.content.as_str()),
        (ChatRole::Orchestrator, "Read-only override active.")
    );
    assert_eq!(cards(&f).await?, 1);
    Ok(())
}
