#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A plain session chat message is answered by one run of the coordinator agent, fake CLIs
//! only: the reply is stored scrubbed with who answered (a fallback's CLI when the run moved)
//! and its usage, read-only in the workspace root; only a CLI that holds a reply to its tool
//! limits answers or is moved to (not Codex, for now); a session paused for a reason or ended
//! starts no CLI and says why; a failed run and an emergency stop leave one plain note; the
//! settings are checked, stored whole and read fresh.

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
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, ChatMessage, ChatRole,
    CoordinatorCommandKind as Kind, CreateAgentProfileRequest, FallbackEntry, FallbackList,
    HarnessId, InvocationBudgets, InvocationRecord, OutputContract, SessionId, ToolPermissions,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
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

/// A CLI shim recording what its process got (folder, arguments, stdin, whether a ticket is set) in
/// `<rec>/<binary>.rec`, then running the fake CLI with `<ctl>/<binary>.env` exported.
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
{{
  echo "PWD $(pwd)"
  for a in "$@"; do echo "ARG $a"; done
  if [ -n "$PROMETHEON_RUN_TICKET" ]; then echo "TICKET set"; else echo "TICKET unset"; fi
}} > "$r"
cat > "$r.stdin"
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

/// A daemon with fake `claude`, `codex`, `pi` and `agy`, a coordinator agent on Claude Code (one
/// command declared, Codex as its fallback, which a reply never moves to) and a session between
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
    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin.clone()]),
        Duration::from_millis(1_500),
    );
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    let project = json!({ "name": "P", "description": "", "root_path": ws });
    let project = api(&d, Method::POST, "/api/projects", project).await?;
    let fallback = FallbackEntry {
        harness_id: HarnessId::new("Codex"),
        model: "gpt-5.4".to_owned(),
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
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(59),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: Some(AgentUiMetadata {
            coordinator_commands: Some(vec![Kind::SessionState]),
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

/// The one message in reply to `asked`, once it is stored.
async fn reply_to(f: &Fixture, asked: &ChatMessage) -> TestResult<ChatMessage> {
    let started = Instant::now();
    loop {
        let replies: Vec<ChatMessage> = (messages(f).await?.into_iter())
            .filter(|m| m.in_reply_to.as_ref() == Some(&asked.id))
            .collect();
        if let [reply] = replies.as_slice() {
            return Ok(reply.clone());
        }
        if replies.len() > 1 || started.elapsed() > Duration::from_secs(30) {
            return Err(format!("expected one reply, got {replies:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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

/// What a fake CLI's process got: its record, then its stdin.
fn received(f: &Fixture, binary: &str) -> TestResult<String> {
    let rec = std::fs::read_to_string(f.rec().join(format!("{binary}.rec")))?;
    Ok(rec + &std::fs::read_to_string(f.rec().join(format!("{binary}.rec.stdin")))?)
}

fn claude_result(f: &Fixture, text: &str) -> TestResult<String> {
    let result = json!({ "type": "result", "subtype": "success", "is_error": false, "result": text,
        "usage": { "input_tokens": 150, "output_tokens": 55 } });
    f.stream("claude.jsonl", &[result])
}

/// Acceptance: the reply is the coordinator's, stored scrubbed, with its CLI and model, its
/// run (consult, `_coordinator`, usage recorded) and no ticket; the chat list names who answers.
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
    assert_eq!(
        reply.content,
        "Done. Use [withheld: it looked like a secret] now"
    );
    let who = reply.attribution.clone().ok_or("no attribution")?;
    assert_eq!(
        (&who.agent_id, who.harness_id.as_str()),
        (&f.agent, "ClaudeCode")
    );
    assert_eq!(who.model_id.as_deref(), Some("claude-sonnet-4-6"));
    // The attribution is stored, not worked out again when listed.
    let stored = messages(&f).await?.into_iter().find(|m| m.id == reply.id);
    assert_eq!(stored.and_then(|m| m.attribution), Some(who));

    let invocations = api(
        &f.d,
        Method::GET,
        &format!("/api/sessions/{}/invocations", f.sid),
        Value::Null,
    )
    .await?;
    let invocations: Vec<InvocationRecord> = serde_json::from_value(invocations)?;
    let run = invocations
        .iter()
        .find(|i| Some(&i.id) == reply.invocation_id.as_ref());
    let run = run.ok_or("the reply's run is not recorded")?;
    assert_eq!(
        (run.node_id.as_str(), run.input_tokens, run.succeeded),
        ("_coordinator", 150, true)
    );
    let got = received(&f, "claude")?;
    assert!(
        got.contains("TICKET unset") && got.contains("What is going on?"),
        "{got}"
    );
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

/// Acceptance: a quota cut moves the reply to the fallback, whose CLI and model it names.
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

/// Acceptance: the app's coordinator on a CLI that cannot hold a reply to reading only (Codex,
/// for now) starts nothing and says in one sentence where to choose another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_coordinator_on_codex_is_refused_in_one_sentence() -> TestResult {
    let f = fixture().await?;
    let body = json!({ "agent_id": f.agent, "default_harness_id": "Codex" });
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
    assert!(!f.rec().join("codex.rec").exists(), "a CLI started");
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

/// Acceptance: an emergency stop cuts a reply in flight, which leaves one note and no answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_emergency_stop_cuts_a_reply_to_one_note() -> TestResult {
    let f = fixture().await?;
    let stream = claude_result(&f, "Too late.")?;
    let env = [
        ("FAKE_CLI_SLEEP_MS", "20000".to_owned()),
        ("FAKE_CLI_STREAM_FIXTURE", stream),
    ];
    f.script("claude", &env)?;
    let (asked, dispatched) = post(&f, "Take your time.").await?;
    assert!(dispatched);
    let started = Instant::now();
    while !f.rec().join("claude.rec").exists() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the CLI never started"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    api(&f.d, Method::POST, "/api/emergency-stop", json!({})).await?;
    let note = reply_to(&f, &asked).await?;
    assert_eq!(
        (note.role, note.content.as_str()),
        (
            ChatRole::System,
            "The reply was stopped before it was finished."
        )
    );
    assert!(note.invocation_id.is_some());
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
    assert_eq!(got["commands"], json!(["session_state"]));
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
