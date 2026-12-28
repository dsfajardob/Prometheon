#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The coach's review run over a fake `claude`, never a real CLI: a review is one run, started
//! only by the request that confirms the current preflight hash; it runs read-only on the digest
//! of the reviewed workspace's own records, its proposals are kept as pending and no definition
//! changes; a write in the project or a definition during the run is said beside the kept
//! proposals; a reply that does not parse, a run cancel and the plugin turned off keep nothing;
//! the GET the panel polls starts nothing. A Coach on a CLI that cannot be held to reading, a
//! project whose state cannot be read and a held CLI start nothing. Where the CLI's class turns
//! reading off the review runs with no file tools, so it cannot quote a file of the project;
//! where it cannot (Codex's read-only sandbox, OpenCode), the preflight says so.

mod support;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, HarnessDetection, HarnessId, LoginState, RunId, RunStatus,
    Session, now_utc_ms,
    session_runtime::{EventFilter, EventPayload, SessionEvent},
    traits::EventStore,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::fallback::LimitWhy;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fake(PathBuf);

#[async_trait]
impl CliProviderDetector for Fake {
    /// `claude`, `agy`, `opencode` and `codex` on the same script, so a start of any is logged.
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
        vec![
            found("ClaudeCode"),
            found("Antigravity"),
            found("OpenCode"),
            found("Codex"),
        ]
    }
}

async fn call(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let resp = d
        .router()
        .oneshot(req.body(Body::from(body.to_string()))?)
        .await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let sandbox = support::test_git_config().ok_or("git config")?;
    let mut cmd = std::process::Command::new("git");
    cmd.env("GIT_CONFIG_GLOBAL", sandbox)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.arg("-C").arg(dir).args(args).output()?;
    Ok(())
}

/// Every file under `dir` with its bytes (none when it does not exist).
fn files(dir: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries {
            let p = e?.path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                out.insert(p.clone(), std::fs::read(&p)?);
            }
        }
    }
    Ok(out)
}

fn session(id: &str, status: &str) -> TestResult<Session> {
    Ok(serde_json::from_value(json!({
        "id": id, "project_id": null, "project_name": "p", "title": "t", "brief": "b", "status": status,
        "yolo_enabled": false, "delivered_round": 0, "current_round": 0, "delivery_policy": "Manual",
        "commit_author_mode": "KeepAgentName", "active_turn_id": null, "linked_run_id": null,
        "turns": [], "cards": [], "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 2
    }))?)
}

/// A failed work run of `agent` in session `ses` of the workspace at `ws`, with `message`.
async fn seed(
    d: &RunningDaemon,
    ws: &Path,
    (ses, status): (&str, &str),
    rows: &[(&str, &str, &str, &str)],
) -> TestResult {
    let store = d.state().workspaces.open(ws).await?;
    store.db().create_session(&session(ses, status)?).await?;
    for (id, node, agent, message) in rows {
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, session_id, \
             error_message) VALUES (?1, 'run_1', ?2, ?3, 10, ?4, ?5)",
        )
        .bind(id)
        .bind(node)
        .bind(agent)
        .bind(ses)
        .bind(message)
        .execute(store.db().pool())
        .await?;
    }
    Ok(())
}

struct Booted {
    d: RunningDaemon,
    ws: PathBuf,
    pid: String,
    fixer: String,
    coach: String,
}

impl Booted {
    fn at(&self, path: &str) -> String {
        format!("/api/modules/prompt_lab{path}?project_id={}", self.pid)
    }

    async fn review(&self, body: Value) -> TestResult<(u16, Value)> {
        call(&self.d, Method::POST, &self.at("/reviews"), body).await
    }

    async fn reviews_of(&self, ses: &str) -> TestResult<Value> {
        let uri = format!("{}&session_id={ses}", self.at("/proposals"));
        let (s, b) = call(&self.d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(s, 200, "{b}");
        Ok(b)
    }

    /// The session's latest review once it is no longer running.
    async fn settled(&self, ses: &str) -> TestResult<Value> {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let b = self.reviews_of(ses).await?;
            if b["reviews"][0]["status"] != "running" {
                return Ok(b);
            }
            assert!(Instant::now() < until, "the review did not end: {b}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Asks for the preflight, then confirms it: the started review.
    async fn start(&self, ses: &str) -> TestResult<Value> {
        let source = json!({"kind": "session", "session_id": ses});
        let (s, pre) = self.review(json!({"source": source})).await?;
        assert_eq!(s, 200, "{pre}");
        let (s, started) = self
            .review(json!({"source": source, "confirmed_preflight_hash": pre["preflight_hash"]}))
            .await?;
        assert_eq!(s, 202, "{started}");
        Ok(started)
    }
}

/// Waits for the fake CLI to have read its prompt.
async fn prompt_read(tmp: &Path) -> TestResult<String> {
    let until = Instant::now() + Duration::from_secs(30);
    while !tmp.join("prompt.txt").exists() {
        assert!(Instant::now() < until, "the review's CLI did not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(std::fs::read_to_string(tmp.join("prompt.txt"))?)
}

/// What the fake CLI replies: one `result` event holding `text`.
fn answer(tmp: &Path, text: &str) -> TestResult {
    let line = json!({"type": "result", "subtype": "success", "result": text});
    Ok(std::fs::write(tmp.join("answer"), format!("{line}\n"))?)
}

/// A daemon whose fake `claude` logs its command line (each argument bracketed in `args.log`),
/// keeps its prompt in `prompt.txt`, waits for a `go` file when the prompt holds `WAIT` and
/// replies with the `answer` file, where `@FILE@` becomes the project's `notes.txt` when it got
/// its `Read` tool (else `no file tool`); the
/// prompt-lab plugin on in a Git project; a target agent and a coach that may edit, run a shell
/// and reach the web; and a finished session of that project with one failed run.
async fn boot(tmp: &Path) -> TestResult<Booted> {
    let bin = tmp.join("claude");
    let t = tmp.display();
    let script = format!(
        "#!/bin/sh\necho \"start $*\" >> '{t}/cli.log'\nprintf '[%s]' \"$@\" >> '{t}/args.log'\n\
         echo >> '{t}/args.log'\nin=$(cat)\nprintf '%s' \"$in\" > '{t}/prompt.txt'\n\
         case \"$in\" in *WAIT*) until [ -e '{t}/go' ]; do sleep 0.1; done;; esac\n\
         case \"$*\" in *'--tools Read'*) f=$(cat '{t}/ws/notes.txt');; *) f='no file tool';; esac\n\
         sed \"s|@FILE@|$f|g\" '{t}/answer'\n"
    );
    std::fs::write(&bin, script)?;
    #[cfg(unix)]
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: tmp.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(Fake(bin))).await?;
    let pkg = tmp.join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let setting = json!({"key": "coach_agent_id", "label": "Coach", "field_type": "string", "default_value": "",
        "scopes": ["app", "project"], "description": "d"});
    let manifest = json!({"schema_version": 2, "plugin_id": "prompt-lab", "name": "Lab", "version": "1.0.0",
        "description": "Lab", "capabilities": [], "env_names": [], "settings_schema": [setting], "host_module": "prompt_lab"});
    std::fs::write(pkg.join("prometheon-plugin.json"), manifest.to_string())?;
    let source = json!({"kind": "local_folder", "path": pkg});
    let (_, shown) = call(&d, Method::POST, "/api/plugins/preview", source.clone()).await?;
    let install = json!({"source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"]});
    let (s, b) = call(&d, Method::POST, "/api/plugins/install", install).await?;
    assert_eq!(s, 201, "{b}");
    let ws = tmp.join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(ws.join("README.md"), "# mine\n")?;
    git(&ws, &["init", "-q"])?;
    git(&ws, &["add", "."])?;
    git(
        &ws,
        &[
            "-c",
            "user.name=u",
            "-c",
            "user.email=u@x",
            "commit",
            "-qm",
            "i",
        ],
    )?;
    let ws = std::fs::canonicalize(ws)?;
    let project = json!({"name": "p", "description": "", "root_path": ws});
    let (_, p) = call(&d, Method::POST, "/api/projects", project).await?;
    let on = json!({"scope": {"kind": "project", "workspace": ws}, "enabled": true});
    let (s, b) = call(&d, Method::PUT, "/api/plugins/prompt-lab/enablement", on).await?;
    assert_eq!(s, 204, "{b}");
    let agent = |name: &str, tools: Value| {
        json!({"name": name, "role": "Engineer", "output_contract": {"kind": "any"},
            "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
                "system_prompt": "Be careful.", "main_prompt": "Fix it.", "tools": tools},
            "budgets": {"timeout_secs": 60}})
    };
    let all =
        json!({"read": true, "edit": true, "shell": true, "web": true, "library_item_ids": []});
    let fixer = call(&d, Method::POST, "/api/agents", agent("Fixer", all.clone()))
        .await?
        .1["id"]
        .clone();
    let coach = call(&d, Method::POST, "/api/agents", agent("Coach", all))
        .await?
        .1["id"]
        .clone();
    let (fixer, coach) = (
        fixer.as_str().unwrap_or_default().to_owned(),
        coach.as_str().unwrap_or_default().to_owned(),
    );
    let rows = [("inv_1", "build", fixer.as_str(), "REVIEWED-MARK WAIT")];
    seed(&d, &ws, ("ses_done", "Completed"), &rows).await?;
    let pid = p["id"].as_str().unwrap_or_default().to_owned();
    Ok(Booted {
        d,
        ws,
        pid,
        fixer,
        coach,
    })
}

async fn set_coach(b: &Booted, coach: &str) -> TestResult {
    let body = json!({"scope": {"kind": "project", "workspace": b.ws}, "settings": {"coach_agent_id": coach}});
    let (s, r) = call(&b.d, Method::PUT, "/api/plugins/prompt-lab/settings", body).await?;
    assert_eq!(s, 204, "{r}");
    Ok(())
}

fn code(b: &Value) -> &str {
    b["fields"][0]["code"].as_str().unwrap_or_default()
}

/// Ready for the next run: no `go` file, no prompt read.
fn next(tmp: &Path) {
    for f in ["go", "prompt.txt"] {
        drop(std::fs::remove_file(tmp.join(f)));
    }
}

/// The `--tools` value of each start of the fake CLI that got one, as it got it.
fn tools_given(tmp: &Path) -> Vec<String> {
    let log = std::fs::read_to_string(tmp.join("args.log")).unwrap_or_default();
    let value = |l: &str| Some(l.split_once("[--tools][")?.1.split_once(']')?.0.to_owned());
    log.lines().filter_map(value).collect()
}

/// How many times the fake CLI started.
fn starts(tmp: &Path) -> usize {
    let log = std::fs::read_to_string(tmp.join("cli.log")).unwrap_or_default();
    log.lines().count()
}

#[tokio::test]
async fn a_confirmed_review_runs_once_read_only_and_keeps_pending_proposals() -> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let ses = json!({"kind": "session", "session_id": "ses_done"});
    // Another session of the project, and a session of the same id in another project.
    let other = [("inv_2", "build", b.fixer.as_str(), "OTHER-SESSION-MARK")];
    seed(&b.d, &b.ws, ("ses_other", "Completed"), &other).await?;
    let ws2 = tmp.path().join("ws2");
    std::fs::create_dir_all(&ws2)?;
    let ws2 = std::fs::canonicalize(ws2)?;
    b.d.state().db.ensure_workspace_registered(&ws2).await?;
    let elsewhere = [("inv_3", "build", b.fixer.as_str(), "OTHER-PROJECT-MARK")];
    seed(&b.d, &ws2, ("ses_done", "Completed"), &elsewhere).await?;
    seed(&b.d, &b.ws, ("ses_live", "Paused"), &[]).await?;
    let key = format!("ghp_{}", "a".repeat(30));
    seed(
        &b.d,
        &b.ws,
        ("ses_key", "Completed"),
        &[("inv_4", key.as_str(), b.fixer.as_str(), "x")],
    )
    .await?;

    // No coach set yet; the agent is named only by the settings for a session, by the request
    // for an experiment.
    assert_eq!(
        code(&b.review(json!({"source": ses})).await?.1),
        "coach_not_set"
    );
    set_coach(&b, &b.coach).await?;
    let named = b
        .review(json!({"source": ses, "agent_id": b.coach}))
        .await?;
    assert_eq!((named.0, code(&named.1)), (422, "not_allowed"));
    let exp = json!({"source": {"kind": "experiment", "experiment_id": "exp_1"}});
    assert_eq!((b.review(exp).await?.0), 422);
    let live = b
        .review(json!({"source": {"kind": "session", "session_id": "ses_live"}}))
        .await?;
    assert_eq!((live.0, code(&live.1)), (409, "session_not_ended"));
    let keyed = b
        .review(json!({"source": {"kind": "session", "session_id": "ses_key"}}))
        .await?;
    assert_eq!(
        (keyed.0, code(&keyed.1)),
        (422, "forbidden_secret"),
        "{}",
        keyed.1
    );

    // The preflight states one run and starts nothing; the polled GET writes nothing either.
    let lab_dir = b.ws.join(".prometheon/plugins");
    let (s, pre) = b.review(json!({"source": ses})).await?;
    assert_eq!(
        (s, pre["runs"].as_u64(), pre.get("review_id")),
        (200, Some(1), None),
        "{pre}"
    );
    assert!(
        b.reviews_of("ses_done").await?["reviews"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    assert!(files(&lab_dir)?.is_empty(), "a read created the lab file");
    let stale = b
        .review(json!({"source": ses, "confirmed_preflight_hash": "0".repeat(64)}))
        .await?;
    assert_eq!((stale.0, code(&stale.1)), (409, "preflight_changed"));
    assert!(
        !tmp.path().join("cli.log").exists(),
        "nothing runs without the confirmed hash"
    );

    let defs = files(&tmp.path().join("data/agents"))?;
    let reply = json!({"proposals": [{"target": {"kind": "agent_main_prompt", "agent_id": b.fixer},
        "proposed": "Fix it, then run the tests.", "reason": "The run failed.", "run_ids": ["run_1", "run_x"]}]});
    answer(tmp.path(), &reply.to_string())?;
    // Two clicks at once start one run; the other answers 409.
    let confirm = json!({"source": ses, "confirmed_preflight_hash": pre["preflight_hash"]});
    let (one, two) = tokio::join!(b.review(confirm.clone()), b.review(confirm));
    let (one, two) = (one?, two?);
    let (started, again) = if one.0 == 202 { (one, two) } else { (two, one) };
    assert_eq!(
        (started.0, again.0, code(&again.1)),
        (202, 409, "review_running"),
        "{}",
        again.1
    );
    let started = started.1;
    let prompt = prompt_read(tmp.path()).await?;
    assert_eq!(
        b.reviews_of("ses_done").await?["reviews"][0]["status"],
        "running"
    );
    std::fs::write(tmp.path().join("go"), "")?;
    let done = b.settled("ses_done").await?;
    let review = &done["reviews"][0];
    assert_eq!(
        (review["status"].as_str(), review["proposals"].as_u64()),
        (Some("succeeded"), Some(1)),
        "{done}"
    );
    let p = &done["proposals"][0]["proposal"];
    assert_eq!(
        (p["status"].as_str(), p["before"].as_str()),
        (Some("pending"), Some("Fix it."))
    );
    assert_eq!(p["evidence"]["run_ids"], json!(["run_1"]));
    assert_eq!(
        files(&tmp.path().join("data/agents"))?,
        defs,
        "a definition changed"
    );

    // One run, read-only, on that session's digest only, in a scratch folder that is gone.
    let log = std::fs::read_to_string(tmp.path().join("cli.log"))?;
    assert_eq!(log.lines().count(), 1, "{log}");
    assert_eq!(tools_given(tmp.path()), [""], "{log}");
    assert!(prompt.contains("REVIEWED-MARK"));
    assert!(!prompt.contains("OTHER-SESSION-MARK") && !prompt.contains("OTHER-PROJECT-MARK"));
    let run_id = started["run_id"].as_str().ok_or("run id")?;
    assert!(!b.ws.join(".prometheon/trials").join(run_id).exists());

    // Logged in the session after it was kept, and listed in usage as a review trial.
    let store = b.d.state().workspaces.open(&b.ws).await?;
    let filter = EventFilter {
        session_id: Some(flow_contracts::SessionId::new("ses_done")),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 100).await?;
    let made = events.iter().any(|e| matches!(&e.payload,
        EventPayload::Session(SessionEvent::ProposalMade { proposal_id, .. }) if proposal_id.as_str() == p["proposal_id"]));
    assert!(made, "no ProposalMade");
    let trials = format!(
        "/api/agents/{}/trials?workspace_root={}",
        b.coach,
        b.ws.display()
    );
    let (_, listed) = call(&b.d, Method::GET, &trials, Value::Null).await?;
    assert_eq!(listed[0]["review"], started["review_id"], "{listed}");

    // With the plugin off no route answers.
    let off = json!({"scope": {"kind": "project", "workspace": b.ws}, "enabled": false});
    call(&b.d, Method::PUT, "/api/plugins/prompt-lab/enablement", off).await?;
    assert_eq!(b.review(json!({"source": ses})).await?.0, 404);
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("cli.log"))?
            .lines()
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_write_during_the_run_is_said_and_a_reply_that_does_not_parse_or_a_cancel_keep_nothing()
-> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    set_coach(&b, &b.coach).await?;
    let reply = json!({"proposals": [{"target": {"kind": "agent_main_prompt", "agent_id": b.fixer},
        "proposed": "Fix it, then run the tests.", "reason": "The run failed.", "run_ids": []}]});
    answer(tmp.path(), &reply.to_string())?;

    // A file written in the project while the review runs is said; the paid reply is kept.
    b.start("ses_done").await?;
    prompt_read(tmp.path()).await?;
    std::fs::write(b.ws.join("new.txt"), "changed meanwhile")?;
    std::fs::write(tmp.path().join("go"), "")?;
    let done = b.settled("ses_done").await?;
    let review = &done["reviews"][0];
    assert_eq!(review["status"], "succeeded", "{done}");
    let said = review["detail"].as_str().unwrap_or_default();
    assert!(said.starts_with("Files in this project changed"), "{said}");
    assert_eq!(done["proposals"].as_array().map(Vec::len), Some(1));

    // A reply that is not the one JSON object fails the review with a sentence and keeps nothing.
    next(tmp.path());
    answer(tmp.path(), "Here is what I think: no JSON at all.")?;
    b.start("ses_done").await?;
    std::fs::write(tmp.path().join("go"), "")?;
    let done = b.settled("ses_done").await?;
    let review = &done["reviews"][0];
    assert_eq!(review["status"], "failed", "{done}");
    let said = review["detail"].as_str().unwrap_or_default();
    assert!(said.contains("not the one JSON object"), "{said}");
    assert!(
        !said.contains("no JSON at all"),
        "the reply's text is never shown"
    );
    // Only the first review's proposal is listed.
    assert_eq!(done["proposals"].as_array().map(Vec::len), Some(1));

    // A run cancel stops it.
    next(tmp.path());
    let started = b.start("ses_done").await?;
    prompt_read(tmp.path()).await?;
    let cancel = format!(
        "/api/runs/{}/cancel",
        started["run_id"].as_str().ok_or("run id")?
    );
    let (s, r) = call(&b.d, Method::POST, &cancel, Value::Null).await?;
    assert!(s < 300, "{r}");
    let done = b.settled("ses_done").await?;
    assert_eq!(done["reviews"][0]["status"], "cancelled", "{done}");
    // Only the first review's proposal is listed.
    assert_eq!(done["proposals"].as_array().map(Vec::len), Some(1));
    Ok(())
}

#[tokio::test]
async fn only_a_run_that_is_held_to_reading_and_can_be_checked_starts() -> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let ses = json!({"kind": "session", "session_id": "ses_done"});
    answer(tmp.path(), r#"{"proposals": []}"#)?;

    // A Coach on a CLI that cannot be held to reading is refused at the preflight and at the
    // confirm, and nothing starts.
    let all =
        json!({"read": true, "edit": true, "shell": true, "web": true, "library_item_ids": []});
    let wide = json!({"name": "Wide", "role": "Engineer", "output_contract": {"kind": "any"},
        "runtime": {"runtime_kind": "cli_harness", "provider": "Antigravity", "model": "gemini-4-carbon",
            "system_prompt": "s", "main_prompt": "m", "tools": all}, "budgets": {"timeout_secs": 60}});
    let (s, wide) = call(&b.d, Method::POST, "/api/agents", wide).await?;
    assert_eq!(s, 201, "{wide}");
    set_coach(&b, wide["id"].as_str().ok_or("agent id")?).await?;
    let pre = b.review(json!({"source": ses})).await?;
    let hash = json!({"source": ses, "confirmed_preflight_hash": "0".repeat(64)});
    for (s, r) in [&pre, &b.review(hash).await?] {
        assert_eq!((*s, code(r)), (422, "cli_not_read_only"), "{r}");
    }
    let said = pre.1["fields"][0]["message"].as_str().unwrap_or_default();
    assert!(
        said.contains("Antigravity") && said.contains("Claude Code"),
        "{said}"
    );
    assert_eq!(starts(tmp.path()), 0);
    set_coach(&b, &b.coach).await?;

    // A definition the review read, changed while it runs, is said.
    b.start("ses_done").await?;
    prompt_read(tmp.path()).await?;
    let uri = format!("/api/agents/{}", b.fixer);
    let (_, mut fixer) = call(&b.d, Method::GET, &uri, Value::Null).await?;
    fixer["runtime"]["main_prompt"] = json!("Fix it now.");
    let (s, r) = call(&b.d, Method::PUT, &uri, fixer).await?;
    assert_eq!(s, 200, "{r}");
    std::fs::write(tmp.path().join("go"), "")?;
    let done = b.settled("ses_done").await?;
    let said = done["reviews"][0]["detail"].as_str().unwrap_or_default();
    assert_eq!(done["reviews"][0]["status"], "succeeded", "{done}");
    assert!(
        said.starts_with("An agent or a flow it reviews changed"),
        "{said}"
    );

    // A repository with no commit yet reviews normally; so does a folder without Git, where the
    // walk sees a write during the run and says it.
    std::fs::remove_dir_all(b.ws.join(".git"))?;
    git(&b.ws, &["init", "-q"])?;
    let cases = [(true, false), (false, false), (false, true)];
    for (with_git, change) in cases {
        if !with_git {
            drop(std::fs::remove_dir_all(b.ws.join(".git")));
        }
        next(tmp.path());
        b.start("ses_done").await?;
        prompt_read(tmp.path()).await?;
        if change {
            std::fs::write(b.ws.join("new.txt"), "changed meanwhile")?;
        }
        std::fs::write(tmp.path().join("go"), "")?;
        let done = b.settled("ses_done").await?;
        assert_eq!(done["reviews"][0]["status"], "succeeded", "{done}");
        assert_eq!(done["reviews"][0]["detail"].is_string(), change, "{done}");
    }

    // A project whose state cannot be read starts nothing.
    let before = starts(tmp.path());
    std::fs::write(b.ws.join(".git"), "not a repository")?;
    let (s, pre) = b.review(json!({"source": ses})).await?;
    assert_eq!(s, 200, "{pre}");
    let confirm = json!({"source": ses, "confirmed_preflight_hash": pre["preflight_hash"]});
    let refused = b.review(confirm).await?;
    assert_eq!(
        (refused.0, code(&refused.1)),
        (409, "project_unreadable"),
        "{}",
        refused.1
    );
    assert_eq!(starts(tmp.path()), before);
    std::fs::remove_file(b.ws.join(".git"))?;

    // Emergency Stop ends the run as cancelled.
    next(tmp.path());
    b.start("ses_done").await?;
    prompt_read(tmp.path()).await?;
    call(&b.d, Method::POST, "/api/emergency-stop", Value::Null).await?;
    assert_eq!(
        b.settled("ses_done").await?["reviews"][0]["status"],
        "cancelled"
    );

    // A CLI held at its limit is refused at the confirm, and nothing starts.
    let before = starts(tmp.path());
    let store = b.d.state().workspaces.open(&b.ws).await?;
    let (coach, claude) = (AgentId::new(b.coach.as_str()), HarnessId::new("ClaudeCode"));
    (b.d.state().limit_holds)
        .record_hit(&store, &coach, &claude, LimitWhy::Quota, now_utc_ms(), None)
        .await;
    let (s, pre) = b.review(json!({"source": ses})).await?;
    assert_eq!(s, 200, "{pre}");
    let confirm = json!({"source": ses, "confirmed_preflight_hash": pre["preflight_hash"]});
    let held = b.review(confirm).await?;
    assert_eq!((held.0, code(&held.1)), (409, "cli_held"), "{}", held.1);
    assert_eq!(starts(tmp.path()), before);
    Ok(())
}

#[tokio::test]
async fn a_review_is_stopped_when_its_plugin_is_turned_off_and_nothing_is_kept_after() -> TestResult
{
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    set_coach(&b, &b.coach).await?;
    let reply = json!({"proposals": [{"target": {"kind": "agent_main_prompt", "agent_id": b.fixer},
        "proposed": "Fix it, then run the tests.", "reason": "The run failed.", "run_ids": []}]});
    answer(tmp.path(), &reply.to_string())?;
    let started = b.start("ses_done").await?;
    prompt_read(tmp.path()).await?;
    let lab = files(&b.ws.join(".prometheon/plugins"))?;

    let off = json!({"scope": {"kind": "project", "workspace": b.ws}, "enabled": false});
    let (s, r) = call(&b.d, Method::PUT, "/api/plugins/prompt-lab/enablement", off).await?;
    assert_eq!(s, 204, "{r}");
    // Its run is stopped, never waited for, and its scratch folder goes.
    let run = RunId::new(started["run_id"].as_str().ok_or("run id")?);
    let scratch = b.ws.join(".prometheon/trials").join(run.as_str());
    let manager = &b.d.state().run_manager;
    let until = Instant::now() + Duration::from_secs(30);
    while manager.runs_outside_sessions().await.contains(&run) || scratch.exists() {
        assert!(Instant::now() < until, "the review's run was not stopped");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let view = manager.get_trial_run_view(&run).await?.ok_or("run")?;
    assert_eq!(view.run.summary.status, RunStatus::Cancelled);
    std::fs::write(tmp.path().join("go"), "")?;
    tokio::time::sleep(Duration::from_millis(600)).await;

    // Nothing written to the lab's file, no proposal logged in the session.
    assert_eq!(files(&b.ws.join(".prometheon/plugins"))?, lab);
    let store = b.d.state().workspaces.open(&b.ws).await?;
    let filter = EventFilter {
        session_id: Some(flow_contracts::SessionId::new("ses_done")),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 100).await?;
    let made = (events.iter()).any(|e| {
        matches!(
            &e.payload,
            EventPayload::Session(SessionEvent::ProposalMade { .. })
        )
    });
    assert!(
        !made,
        "a proposal was logged after the plugin was turned off"
    );
    Ok(())
}

#[tokio::test]
async fn a_review_runs_with_no_file_tools_where_its_cli_can_turn_reading_off() -> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let ses = json!({"kind": "session", "session_id": "ses_done"});
    // A file of the project the fake CLI is asked to quote: it can only with its `Read` tool.
    let quoted = "LINE-OF-A-PROJECT-FILE";
    std::fs::write(b.ws.join("notes.txt"), quoted)?;
    let reply = json!({"proposals": [{"target": {"kind": "agent_main_prompt", "agent_id": b.fixer},
        "proposed": "Fix it, then run the tests.", "reason": "notes.txt says @FILE@", "run_ids": []}]});
    answer(tmp.path(), &reply.to_string())?;

    // Claude Code turns reading off: no sentence, and the run gets no tool at all.
    set_coach(&b, &b.coach).await?;
    let (s, pre) = b.review(json!({"source": ses})).await?;
    assert_eq!((s, pre.get("file_access")), (200, None), "{pre}");
    b.start("ses_done").await?;
    prompt_read(tmp.path()).await?;
    std::fs::write(tmp.path().join("go"), "")?;
    let done = b.settled("ses_done").await?;
    assert_eq!(tools_given(tmp.path()), [""]);
    let reason = &done["proposals"][0]["proposal"]["reason"];
    assert_eq!(reason, "notes.txt says no file tool", "{done}");
    assert!(!done.to_string().contains(quoted), "{done}");

    // Codex holds its limits, yet its read-only sandbox still reads (its command line is the same
    // with reading off), and OpenCode does not keep to them: each preflight says it in one
    // sentence, and the review still runs.
    let all =
        json!({"read": true, "edit": true, "shell": true, "web": true, "library_item_ids": []});
    let mut pres = Vec::new();
    for (cli, model) in [("Codex", "gpt-5.4"), ("OpenCode", "opencode-default")] {
        let agent = json!({"name": format!("{cli} coach"), "role": "Engineer", "output_contract": {"kind": "any"},
            "runtime": {"runtime_kind": "cli_harness", "provider": cli, "model": model,
                "system_prompt": "s", "main_prompt": "m", "tools": all}, "budgets": {"timeout_secs": 60}});
        let (s, agent) = call(&b.d, Method::POST, "/api/agents", agent).await?;
        assert_eq!(s, 201, "{agent}");
        set_coach(&b, agent["id"].as_str().ok_or("agent id")?).await?;
        let (s, pre) = b.review(json!({"source": ses})).await?;
        let said = format!(
            "{cli} can still read this project's files during the review: its reading cannot be \
             turned off."
        );
        assert_eq!(
            (s, pre["file_access"].as_str()),
            (200, Some(said.as_str())),
            "{pre}"
        );
        pres.push(pre);
    }
    let pre = pres.pop().ok_or("OpenCode preflight")?;
    let before = starts(tmp.path());
    next(tmp.path());
    let confirm = json!({"source": ses, "confirmed_preflight_hash": pre["preflight_hash"]});
    let (s, started) = b.review(confirm).await?;
    assert_eq!(s, 202, "{started}");
    std::fs::write(tmp.path().join("go"), "")?;
    b.settled("ses_done").await?;
    assert!(
        starts(tmp.path()) > before,
        "the review's CLI did not start"
    );
    Ok(())
}

#[test]
fn the_shipped_coach_and_improver_declare_no_file_tool() -> TestResult {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/prompt-lab");
    let json = |file: &str| -> TestResult<Value> {
        Ok(serde_json::from_str(&std::fs::read_to_string(
            dir.join(file),
        )?)?)
    };
    let manifest = json("prometheon-plugin.json")?;
    let files = manifest["contributes"]["agents"]
        .as_array()
        .ok_or("agents")?;
    // The two that reply with proposals, found by their contract (no agent id named in source).
    let mut reviewers = 0;
    for file in files.iter().filter_map(Value::as_str) {
        let a = json(file)?;
        let fields = a["output_contract"]["fields"].as_array().cloned();
        if !fields
            .unwrap_or_default()
            .iter()
            .any(|f| f["name"] == "proposals")
        {
            continue;
        }
        let tools = &a["tools"];
        let off = ["read", "edit", "shell", "web"]
            .iter()
            .all(|k| tools[*k] == false);
        assert!(off, "{file}: {tools}");
        reviewers += 1;
    }
    assert_eq!(reviewers, 2);
    Ok(())
}
