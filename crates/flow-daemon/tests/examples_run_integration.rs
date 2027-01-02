#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The examples of `examples/` as a person runs them: each one's `project/` copied, its
//! `history/` replayed as commits, the folder opened as a project and a session of its template
//! started with its brief. Every CLI is `tests/fixtures/fake-example-team.mjs` (Claude Code and
//! Antigravity, never a real one, never the network); the person's decisions go through the
//! routes the app uses. Skipped without `python3`, which the examples' programs need.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    BoardColumn, CliProviderDetector, EventFilter, EventPayload, EventStore as _, FlowConfigFile,
    FlowEngineBackend, HarnessDetection, HarnessId, LoginState, OpenGate, RetestOutcome, RunEvent,
    Session, SessionEvent, SessionId, SessionStatus, TurnStatus, ports,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// How long one example session may take before the test fails.
const WAIT: Duration = Duration::from_secs(180);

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

fn has_python3() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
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

/// Copies every file under `from` into `to`, folders included.
fn copy_tree(from: &Path, to: &Path) -> TestResult {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The example's folder as "Try an example" makes it: `project/` committed as "Start", then each
/// `history/NN-*` in name order, its `files/` written and committed with its `message.txt`.
fn make_example(example: &str, ws: &Path) -> TestResult {
    copy_tree(&repo(&format!("examples/{example}/project")), ws)?;
    git(ws, &["init", "-q", "-b", "main"])?;
    git(ws, &["add", "-A"])?;
    git(ws, &["commit", "-q", "-m", "Start"])?;
    let history = repo(&format!("examples/{example}/history"));
    let mut steps: Vec<PathBuf> = match std::fs::read_dir(&history) {
        Ok(dir) => dir.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?,
        Err(_) => Vec::new(),
    };
    steps.sort();
    for step in steps {
        copy_tree(&step.join("files"), ws)?;
        let message = step.join("message.txt");
        git(ws, &["add", "-A"])?;
        git(ws, &["commit", "-q", "-F", &message.to_string_lossy()])?;
    }
    Ok(())
}

/// Claude Code and, when asked, Antigravity, both at the fake script's shims in `bin`.
struct Fakes {
    bin: PathBuf,
    antigravity: bool,
}

#[async_trait]
impl CliProviderDetector for Fakes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [("ClaudeCode", "claude"), ("Antigravity", "agy")]
            .into_iter()
            .filter(|(id, _)| self.antigravity || *id != "Antigravity")
            .map(|(id, binary)| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("9.9.9-fake".to_owned()),
                resolved_path: Some(self.bin.join(binary)),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

/// One example's folder, its fakes and a daemon over them.
struct Bench {
    _tmp: tempfile::TempDir,
    ws: PathBuf,
    rec: PathBuf,
    d: RunningDaemon,
    project: Value,
}

impl Bench {
    /// `example` made as a Git folder and opened as a project; `plan` is the fake's
    /// `plan.json` (its `roles` by node id); `antigravity` adds the second CLI.
    async fn new(example: &str, plan: Value, antigravity: bool) -> TestResult<Self> {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let (ws, rec, bin) = (root.join("ws"), root.join("rec"), root.join("bin"));
        for dir in [&ws, &rec, &bin] {
            std::fs::create_dir_all(dir)?;
        }
        make_example(example, &ws)?;
        std::fs::write(rec.join("plan.json"), plan.to_string())?;
        let fake = std::fs::canonicalize(repo("tests/fixtures/fake-example-team.mjs"))?;
        for binary in ["claude", "agy"] {
            let shim = format!(
                "#!/bin/sh\nFAKE_CLI={binary} FAKE_REC='{}' exec node '{}' \"$@\"\n",
                rec.display(),
                fake.display()
            );
            std::fs::write(bin.join(binary), shim)?;
            std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
        }
        let config = DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let detector = Arc::new(Fakes { bin, antigravity });
        let d = start_daemon_with_detector(support::accepted(config), detector).await?;
        let req = json!({"name": example, "description": "", "root_path": ws});
        let (status, project) = send(&d, Method::POST, "/api/projects", req).await?;
        if status != StatusCode::CREATED && status != StatusCode::OK {
            return Err(format!("project: {status} {project}").into());
        }
        Ok(Self {
            _tmp: tmp,
            ws,
            rec,
            d,
            project,
        })
    }

    /// Starts a session of `flow` with `brief`, no decision made for the person; `extra` keys
    /// are added to the request. Its id.
    async fn start(&self, flow: &str, brief: &str, extra: Value) -> TestResult<String> {
        let mut req = json!({"project_id": self.project["id"], "flow_id": flow, "title": "Example",
            "brief": brief, "yolo_enabled": false, "turns": []});
        if let (Some(req), Some(extra)) = (req.as_object_mut(), extra.as_object()) {
            req.extend(extra.clone());
        }
        let (status, body) = send(&self.d, Method::POST, "/api/sessions", req).await?;
        if status != StatusCode::CREATED {
            return Err(format!("session: {status} {body}").into());
        }
        Ok(body["id"].as_str().ok_or("no session id")?.to_owned())
    }

    /// The session and its open gates once `done` holds, or an error after [`WAIT`].
    async fn wait(
        &self,
        sid: &str,
        mut done: impl FnMut(&Session, &[OpenGate]) -> bool,
    ) -> TestResult<(Session, Vec<OpenGate>)> {
        self.wait_driving(sid, |s, gates, _| done(s, gates)).await
    }

    /// [`Bench::wait`], `done` also told whether the session's driver still holds it.
    async fn wait_driving(
        &self,
        sid: &str,
        mut done: impl FnMut(&Session, &[OpenGate], bool) -> bool,
    ) -> TestResult<(Session, Vec<OpenGate>)> {
        let start = Instant::now();
        loop {
            let uri = format!("/api/sessions/{sid}");
            let s: Session =
                serde_json::from_value(send(&self.d, Method::GET, &uri, Value::Null).await?.1)?;
            let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await?
            else {
                return Err("the workspace's store is not open".into());
            };
            let open: Vec<OpenGate> = (store.db().list_gates(Some(&s.id)).await?.into_iter())
                .filter_map(|(g, open)| open.then_some(g))
                .collect();
            let driving = self.d.state().session_drivers.driving(&s.id);
            if done(&s, &open, driving) {
                return Ok((s, open));
            }
            if start.elapsed() > WAIT {
                return Err(format!("never reached: {:?} {:?}", s.status, s.turns).into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The session once it ended and its driver let go of it.
    async fn ended(&self, sid: &str) -> TestResult<Session> {
        let (s, _) = self
            .wait_driving(sid, |s, _, driving| !driving && ended(s))
            .await?;
        Ok(s)
    }

    async fn decide(&self, sid: &str, gate: &OpenGate, decision: Value) -> TestResult {
        let uri = format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id);
        let body = json!({"expected_version": gate.version, "decision": decision});
        let (status, answer) = send(&self.d, Method::POST, &uri, body).await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(format!("decide: {status} {answer}").into())
        }
    }

    /// The run events of the session, in order.
    async fn run_events(&self, sid: &str) -> TestResult<Vec<RunEvent>> {
        let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let filter = EventFilter {
            session_id: Some(SessionId::new(sid)),
            run_id: None,
        };
        let log = store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        Ok((log.into_iter())
            .filter_map(|e| match e.payload {
                EventPayload::Run(event) => Some(event),
                EventPayload::Session(_) => None,
            })
            .collect())
    }

    /// The session events of the session, in order.
    async fn session_events(&self, sid: &str) -> TestResult<Vec<SessionEvent>> {
        let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let filter = EventFilter {
            session_id: Some(SessionId::new(sid)),
            run_id: None,
        };
        let log = store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        Ok((log.into_iter())
            .filter_map(|e| match e.payload {
                EventPayload::Session(event) => Some(event),
                EventPayload::Run(_) => None,
            })
            .collect())
    }

    /// Sets the project folder's check command, as "Try an example" does from `example.json`.
    async fn set_check_command(&self, command: &str) -> TestResult {
        let folder = &self.project["linked_folders"][0];
        let body = json!({"id": folder["id"], "path": folder["path"], "label": folder["label"],
            "is_primary_output": true, "access": "ReadWrite", "description": "", "check_command": command});
        let uri = format!(
            "/api/projects/{}/folders/{}",
            self.project["id"].as_str().ok_or("no project id")?,
            folder["id"].as_str().ok_or("no folder id")?
        );
        let (status, answer) = send(&self.d, Method::PUT, &uri, body).await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(format!("check command: {status} {answer}").into())
        }
    }

    /// Every value the node `node` produced in the session, with its port, in order.
    async fn outputs(&self, sid: &str, node: &str) -> TestResult<Vec<(String, Value)>> {
        let mut out = Vec::new();
        for e in self.run_events(sid).await? {
            if let RunEvent::NodeOutputProduced {
                node_id,
                port_id,
                value,
                ..
            } = e
                && node_id.as_str() == node
            {
                out.push((port_id.as_str().to_owned(), serde_json::to_value(value)?));
            }
        }
        Ok(out)
    }

    /// Every `result` value the node `node` produced in the session, in order.
    async fn results(&self, sid: &str, node: &str) -> TestResult<Vec<Value>> {
        let mut out = Vec::new();
        for e in self.run_events(sid).await? {
            if let RunEvent::NodeOutputProduced {
                node_id,
                port_id,
                value,
                ..
            } = e
                && node_id.as_str() == node
                && port_id.as_str() == ports::HARNESS_OUT_RESULT
            {
                out.push(serde_json::to_value(value)?["Json"].clone());
            }
        }
        Ok(out)
    }

    /// Each break of the loop `node`: its round and its reason.
    async fn loop_breaks(&self, sid: &str, node: &str) -> TestResult<Vec<Value>> {
        let mut out = Vec::new();
        for e in self.run_events(sid).await? {
            if let RunEvent::LoopBreakTriggered {
                node_id,
                iteration,
                reason,
                ..
            } = e
                && node_id.as_str() == node
            {
                out.push(json!({"round": iteration, "reason": reason}));
            }
        }
        Ok(out)
    }

    /// What the fake was asked, one `{node, role, cli, prompt}` per call, in order.
    fn calls(&self) -> TestResult<Vec<Value>> {
        let log = std::fs::read_to_string(self.rec.join("calls.jsonl")).unwrap_or_default();
        Ok(log
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?)
    }

    /// What the fake CLI logged when it crashed (none when it never did).
    fn errors(&self) -> String {
        std::fs::read_to_string(self.rec.join("errors.log")).unwrap_or_default()
    }

    /// The roles of the calls, in order.
    fn roles(&self) -> TestResult<Vec<String>> {
        Ok((self.calls()?.iter())
            .filter_map(|c| c["role"].as_str().map(str::to_owned))
            .collect())
    }
}

fn ended(s: &Session) -> bool {
    matches!(
        s.status,
        SessionStatus::Completed
            | SessionStatus::Failed
            | SessionStatus::Stopped
            | SessionStatus::StoppedAtLimit
    )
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

fn compiled(id: &str) -> TestResult<Value> {
    let config: FlowConfigFile =
        serde_json::from_value(read(&format!("definitions/flows/{id}.json"))?)?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

/// The own text of the Code node `node` of the shipped flow `flow`.
fn script_of(flow: &str, node: &str) -> TestResult<String> {
    let graph = compiled(flow)?;
    Ok((list(&graph["nodes"]).find(|n| n["id"] == node))
        .and_then(|n| n["kind"]["Code"]["script"].as_str())
        .ok_or(format!("{flow}: no script on {node}"))?
        .to_owned())
}

/// Runs `script` with python3 in `dir` as a Code node runs it (its named inputs as JSON on stdin
/// under `in`): the values it printed, one JSON object a line, merged; and its log lines.
fn run_program(dir: &Path, script: &str, inputs: &Value) -> TestResult<(Value, Vec<String>)> {
    use std::io::Write as _;
    let file = tempfile::Builder::new().suffix(".py").tempfile()?;
    std::fs::write(file.path(), script)?;
    let mut child = std::process::Command::new("python3")
        .arg(file.path())
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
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
    if !out.status.success() {
        return Err(format!("{}", String::from_utf8_lossy(&out.stderr)).into());
    }
    let mut values = serde_json::Map::new();
    let mut log = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(fields)) => values.extend(fields),
            _ => log.push(line.to_owned()),
        }
    }
    Ok((Value::Object(values), log))
}

// ---------------------------------------------------------------------------------------------
// release-notes

const RELEASE_NOTES: &str = "tpl_release_notes_git";

/// The two programs of the release notes, as their nodes run them: on the example's seven
/// commits (no tag), on the commits since a tag, and on a repository with no commit; the check
/// counts a commit as covered when its short hash is in the notes.
#[tokio::test]
async fn the_release_notes_programs_read_the_history_and_check_the_notes() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let read_history = script_of(RELEASE_NOTES, "code-read-history")?;
    let check = script_of(RELEASE_NOTES, "code-check-notes")?;
    let tmp = tempfile::TempDir::new()?;
    let ws = tmp.path().join("ws");
    make_example("release-notes", &ws)?;

    let (history, _) = run_program(&ws, &read_history, &json!({"max_commits": 30}))?;
    assert_eq!(
        (&history["range"], &history["count"]),
        (&json!("the last 7 commits"), &json!(7)),
        "{history}"
    );
    let subjects: Vec<&str> = list(&history["commits"])
        .filter_map(|c| c["subject"].as_str())
        .collect();
    assert_eq!(subjects.first(), Some(&"chore: shorter help text"));
    assert_eq!(subjects.last(), Some(&"Start"));

    let commits = history["commits"].clone();
    let hashes: Vec<&str> = list(&commits).filter_map(|c| c["hash"].as_str()).collect();
    let notes: Vec<String> = (hashes.iter().skip(1))
        .map(|h| format!("- A change. [{h}]\n"))
        .collect();
    let notes = notes.concat();
    std::fs::write(ws.join("RELEASE_NOTES.md"), format!("# Notes\n\n{notes}"))?;
    let (checked, _) = run_program(&ws, &check, &json!({"commits": commits}))?;
    assert_eq!(
        (
            &checked["total"],
            &checked["covered"],
            &checked["missing_count"]
        ),
        (&json!(7), &json!(6), &json!(1)),
        "{checked}"
    );
    assert_eq!(
        checked["missing"],
        json!([format!(
            "{} chore: shorter help text",
            hashes.first().unwrap_or(&"")
        )])
    );

    git(&ws, &["tag", "v1.0", "HEAD~2"])?;
    let (since, _) = run_program(&ws, &read_history, &json!({"max_commits": 30}))?;
    assert_eq!(
        (&since["range"], &since["count"]),
        (&json!("since v1.0"), &json!(2)),
        "{since}"
    );
    // A tag on the last commit counts from the tag before it, and the limit holds with a tag.
    git(&ws, &["tag", "v1.1", "HEAD"])?;
    let (since, _) = run_program(&ws, &read_history, &json!({"max_commits": 30}))?;
    assert_eq!(
        (&since["range"], &since["count"]),
        (&json!("since v1.0"), &json!(2)),
        "{since}"
    );
    let (capped, _) = run_program(&ws, &read_history, &json!({"max_commits": 1}))?;
    assert_eq!(
        (&capped["range"], &capped["count"]),
        (&json!("the last commit since v1.0"), &json!(1)),
        "{capped}"
    );

    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty)?;
    git(&empty, &["init", "-q"])?;
    let (none, log) = run_program(&empty, &read_history, &json!({}))?;
    assert_eq!((&none["count"], &none["commits"]), (&json!(0), &json!([])));
    assert!(
        log.iter().any(|l| l.contains("no history to read")),
        "{log:?}"
    );
    Ok(())
}

/// The release notes example: the history is read, the writer leaves one commit out, the check
/// says so at the person's gate, the person sends it back with a note, the writer hears the note
/// and covers every commit, the person approves, and the notes land on `main` as one commit that
/// adds RELEASE_NOTES.md and nothing else.
#[tokio::test]
async fn the_release_notes_example_waits_for_approval_and_lands_one_commit() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let plan = json!({"roles": {"agent-writer": "notes"}});
    let b = Bench::new("release-notes", plan, false).await?;
    let start = git(&b.ws, &["rev-parse", "main"])?;
    let sid = b
        .start(RELEASE_NOTES, "Write the release notes.", json!({}))
        .await?;

    let (_, gates) = b.wait(&sid, |_, gates| !gates.is_empty()).await?;
    let first = gates.first().ok_or("no gate")?;
    let checks = b.results(&sid, "code-check-notes").await?;
    assert_eq!(
        (
            checks.len(),
            &checks[0]["total"],
            &checks[0]["missing_count"]
        ),
        (1, &json!(7), &json!(1)),
        "{checks:?}"
    );
    let note = "Every commit needs its line.";
    b.decide(&sid, first, json!({"decision": "send_back", "note": note}))
        .await?;

    let first_id = first.gate_id.clone();
    let (_, gates) = b
        .wait(&sid, |_, gates| gates.iter().any(|g| g.gate_id != first_id))
        .await?;
    let second = gates.first().ok_or("no second gate")?;
    let checks = b.results(&sid, "code-check-notes").await?;
    assert_eq!(
        checks.last().map(|c| (&c["covered"], &c["missing_count"])),
        Some((&json!(7), &json!(0))),
        "{checks:?}"
    );
    let calls = b.calls()?;
    let writers: Vec<&Value> = calls.iter().filter(|c| c["role"] == "notes").collect();
    assert_eq!(writers.len(), 2, "{:?}", b.roles()?);
    let told = writers[1]["prompt"].as_str().unwrap_or_default();
    assert!(told.contains(note), "{told}");
    b.decide(&sid, second, json!({"decision": "approve"}))
        .await?;

    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    let landed = git(
        &b.ws,
        &["log", "--format=%H", &format!("{}..main", start.trim())],
    )?;
    assert_eq!(landed.lines().count(), 1, "{landed}");
    let changed = git(&b.ws, &["show", "--format=", "--name-status", "main"])?;
    assert_eq!(changed.trim(), "A\tRELEASE_NOTES.md");
    let notes = git(&b.ws, &["show", "main:RELEASE_NOTES.md"])?;
    let history = git(&b.ws, &["log", "--format=%h", "main~1"])?;
    for short in history.lines() {
        assert_eq!(notes.matches(short).count(), 1, "{short} in {notes}");
    }
    b.d.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// converter-board

const CONVERTER_BOARD: &str = "tpl_converter_board";

/// Runs `args` with python3 in `dir`: its exit status, and what it printed on stdout and stderr.
fn python(dir: &Path, args: &[&str]) -> TestResult<(bool, String, String)> {
    let out = std::process::Command::new("python3")
        .arg("-B")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// The Board example with the person's choices made for them: the PM plans the three converter
/// cards of the example's brief, three developers build them at once, QA approves each, a card
/// that lands after another is tested again on the two together with the check command the
/// example sets, and each card lands on `main` as its own commit; the tests pass there.
#[tokio::test]
async fn the_converter_board_example_lands_three_cards() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let manifest = read("examples/converter-board/example.json")?;
    let plan = json!({"roles": {"agent-pm": "pm", "agent-dev": "dev", "agent-qa": "qa"}});
    let b = Bench::new("converter-board", plan, false).await?;
    b.set_check_command(
        manifest["check_command"]
            .as_str()
            .ok_or("no check command")?,
    )
    .await?;
    let start = git(&b.ws, &["rev-parse", "main"])?;
    let yolo = json!({"auto_resolve_gates": ["select_items", "approve_card"]});
    let brief = manifest["brief"].as_str().ok_or("no brief")?;
    let sid = b
        .start(
            CONVERTER_BOARD,
            brief,
            json!({"yolo_enabled": true, "yolo": yolo}),
        )
        .await?;
    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    let columns: Vec<(&str, BoardColumn)> = s
        .cards
        .iter()
        .map(|c| (c.code.as_str(), c.column))
        .collect();
    assert_eq!(
        columns,
        [
            ("K-1", BoardColumn::Done),
            ("K-2", BoardColumn::Done),
            ("K-3", BoardColumn::Done)
        ],
        "{:?}",
        b.roles()?
    );
    let landed = git(
        &b.ws,
        &["log", "--format=%s", &format!("{}..main", start.trim())],
    )?;
    let mut subjects: Vec<&str> = landed.lines().collect();
    subjects.sort_unstable();
    assert_eq!(
        subjects,
        [
            "K-1: Temperature converter",
            "K-2: Weight converter",
            "K-3: Volume converter"
        ],
        "{landed}"
    );
    let branches = git(&b.ws, &["branch", "--list", "prometheon/card-*"])?;
    assert_eq!(branches.lines().count(), 3, "{branches}");
    let retested = (b.session_events(&sid).await?.into_iter())
        .filter(|e| {
            matches!(e, SessionEvent::CardRetestFinished { outcome: RetestOutcome::Passed, with_cards, .. } if !with_cards.is_empty())
        })
        .count();
    assert!(
        retested >= 1,
        "no card was tested again with the work that landed"
    );

    let copy = b.ws.with_file_name("landed");
    git(
        &b.ws,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &copy.to_string_lossy(),
            "main",
        ],
    )?;
    let (ok, _, report) = python(&copy, &["-m", "unittest", "discover", "-s", "tests", "-q"])?;
    assert!(ok && report.contains("Ran 9 tests"), "{report}");
    let (ok, printed, _) = python(&copy, &["convert.py", "100", "c", "f"])?;
    assert!(ok && printed.trim() == "212", "{printed}");
    b.d.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// plain-words

const PLAIN_WORDS: &str = "tpl_plain_words";

/// The conversation example: Antigravity's writer and Claude Code's editor take turns in order,
/// the writer's second turn hears what the editor asked, the editor agrees on the fourth turn,
/// and the project's own count_words.py finds no rule broken; only README.md lands.
#[tokio::test]
async fn the_plain_words_example_talks_until_the_editor_agrees() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let plan = json!({"roles": {"agent-writer": "writer", "agent-editor": "editor"}});
    let b = Bench::new("plain-words", plan, true).await?;
    let start = git(&b.ws, &["rev-parse", "main"])?;
    let brief = read("examples/plain-words/example.json")?["brief"].clone();
    let sid = b
        .start(PLAIN_WORDS, brief.as_str().ok_or("no brief")?, json!({}))
        .await?;
    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    let calls = b.calls()?;
    let turns: Vec<(&str, &str)> = (calls.iter())
        .map(|c| {
            (
                c["role"].as_str().unwrap_or(""),
                c["cli"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        turns,
        [
            ("writer", "agy"),
            ("editor", "claude"),
            ("writer", "agy"),
            ("editor", "claude")
        ]
    );
    let told = calls[2]["prompt"].as_str().unwrap_or_default();
    assert!(told.contains("remove \"seamless\""), "{told}");
    let counted = b.results(&sid, "code-count").await?;
    assert_eq!(
        counted
            .last()
            .map(|c| (&c["problems"], &c["buzzwords"], &c["commands_kept"])),
        Some((&json!(0), &json!(0), &json!(3))),
        "{counted:?}"
    );
    let changed = git(&b.ws, &["diff", "--name-only", start.trim(), "main"])?;
    assert_eq!(changed.trim(), "README.md");
    b.d.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// pokemon-team

/// The program-only loop: the name reader names no Pokémon (so the fetch program asks the
/// PokeAPI for nothing and its loop ends in round 1), "Write team file", a program that writes
/// code in a Data step with no agent, writes pokemon-team.md, and it lands on `main` with the
/// presenter's summary: its checkpoint is its work, in a step no Code check reads.
#[tokio::test]
async fn the_pokemon_team_example_lands_its_team_file() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let plan = json!({"roles": {"agent-names": "namer", "agent-presenter": "presenter"}});
    let b = Bench::new("pokemon-team", plan, false).await?;
    let start = git(&b.ws, &["rev-parse", "main"])?;
    let brief = read("examples/pokemon-team/example.json")?["brief"].clone();
    let sid = b
        .start(
            "tpl_pokemon_team",
            brief.as_str().ok_or("no brief")?,
            json!({}),
        )
        .await?;
    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    assert_eq!(b.roles()?, ["namer", "presenter"]);
    let written = b.results(&sid, "code-write-team").await?;
    assert_eq!(
        written.last().map(|w| (&w["file"], &w["count"])),
        Some((&json!("pokemon-team.md"), &json!(0))),
        "{written:?}"
    );
    assert_eq!(
        added(&b.ws, &start)?,
        ["pokemon-team-summary.md", "pokemon-team.md"]
    );
    let team = git(&b.ws, &["show", "main:pokemon-team.md"])?;
    assert!(team.contains("No Pokemon could be fetched."), "{team}");
    b.d.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// picture-page

const PICTURE_PAGE: &str = "tpl_picture_page";

/// The pictures example: the art director asks the person which look and the test answers as
/// the person would; Antigravity's painter puts three pictures into assets/ and its step's value
/// is an Asset; the page builder finds them in its folder, leaves one off the page in round 1, is
/// told so by check_page.py and puts it on in round 2, where the loop ends on its condition; the
/// page and the pictures land.
#[tokio::test]
async fn the_picture_page_example_hands_the_pictures_to_the_page() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let plan = json!({"roles": {"agent-director": "director", "agent-painter": "painter",
        "agent-builder": "builder"}});
    let b = Bench::new("picture-page", plan, true).await?;
    let brief = read("examples/picture-page/example.json")?["brief"].clone();
    let sid = b
        .start(PICTURE_PAGE, brief.as_str().ok_or("no brief")?, json!({}))
        .await?;
    // The person answers once the asking run has ended and the step waits for them.
    let (s, _) = (b.wait_driving(&sid, |s, _, driving| {
        let asked = s
            .turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::WaitingForYou);
        (!driving && asked && s.status == SessionStatus::NeedsYou) || ended(s)
    }))
    .await?;
    assert_eq!(
        s.status,
        SessionStatus::NeedsYou,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    let uri = format!("/api/sessions/{sid}/questions");
    let (_, listed) = send(&b.d, Method::GET, &uri, Value::Null).await?;
    let question = list(&listed["questions"]).next().ok_or("no question")?;
    assert_eq!(
        question["choices"].as_array().map(Vec::len),
        Some(3),
        "{question}"
    );
    let answer = json!({"answers": [{"question_id": question["id"], "mode": "choice",
        "answer": "Warm and cosy"}]});
    let (status, answered) = send(&b.d, Method::POST, &format!("{uri}/answer"), answer).await?;
    assert!(status.is_success(), "{status} {answered}");

    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    let roles = b.roles()?;
    assert_eq!(
        roles,
        ["director", "director", "painter", "builder", "builder"],
        "{roles:?}"
    );
    let painted = b.outputs(&sid, "agent-painter").await?;
    assert!(
        painted
            .iter()
            .any(|(port, v)| port == ports::HARNESS_OUT_ASSET && v.get("Asset").is_some()),
        "{painted:?}"
    );
    let calls = b.calls()?;
    let told = calls.iter().filter(|c| c["role"] == "builder").nth(1);
    let told = told.and_then(|c| c["prompt"].as_str()).unwrap_or_default();
    assert!(told.contains("place.png is not on the page"), "{told}");
    assert_eq!(
        b.loop_breaks(&sid, "loop-page").await?,
        [json!({"round": 2, "reason": {"DataConditionMet": {"predicate_index": 0}}})]
    );
    // The builder lists assets/ in its own folder: the page shows the three pictures it found.
    let page = git(&b.ws, &["show", "main:index.html"])?;
    assert_eq!(page.matches("<img ").count(), 3, "{page}");
    let landed = git(&b.ws, &["ls-tree", "--name-only", "main", "assets/"])?;
    assert_eq!(landed.split_whitespace().count(), 3, "{landed}");
    b.d.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// blender-scene

const BLENDER_SCENE: &str = "tpl_blender_scene";

/// A stand-in for Blender in `dir`: a two-line `sh` file over `tests/fixtures/fake-blender.py`
/// that logs each render to `dir/blender.jsonl` and sleeps `sleep` seconds first.
fn fake_blender(dir: &Path, sleep: u32) -> TestResult<PathBuf> {
    let fake = std::fs::canonicalize(repo("tests/fixtures/fake-blender.py"))?;
    let path = dir.join(format!("blender-{sleep}"));
    let log = dir.join("blender.jsonl");
    let body = format!(
        "#!/bin/sh\nFAKE_BLENDER_LOG='{}' FAKE_BLENDER_SLEEP={sleep} exec python3 -B '{}' \"$@\"\n",
        log.display(),
        fake.display()
    );
    std::fs::write(&path, body)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

/// The renders the stand-in in `dir` was asked for, each its arguments.
fn blender_calls(dir: &Path) -> TestResult<Vec<Vec<String>>> {
    let log = std::fs::read_to_string(dir.join("blender.jsonl")).unwrap_or_default();
    Ok(log
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?)
}

/// Runs the program `file` of `dir` as its Code node runs it (input `blender` empty, on stdin
/// and in its variable), with `BLENDER` set to `blender`: its exit status and what it printed.
fn run_blender_program(
    dir: &Path,
    file: &str,
    extra: &[&str],
    blender: &Path,
) -> TestResult<(bool, Value, String)> {
    use std::io::Write as _;
    let mut child = std::process::Command::new("python3")
        .arg(file)
        .args(extra)
        .current_dir(dir)
        .env("BLENDER", blender)
        .env("PROMETHEON_IN_BLENDER", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = json!({"in": {"blender": ""}}).to_string();
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(stdin.as_bytes())?;
    let out = child.wait_with_output()?;
    let mut values = serde_json::Map::new();
    let mut log = String::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(fields)) => values.extend(fields),
            _ => log.push_str(line),
        }
    }
    Ok((out.status.success(), Value::Object(values), log))
}

/// The Blender template as a created flow whose two `blender` inputs name `blender`: a test
/// cannot set `BLENDER` for the daemon it runs in, but it can fill in the input.
async fn post_blender_flow(b: &Bench, blender: &Path) -> TestResult<&'static str> {
    const ID: &str = "flw_blender_test";
    let mut file = read(&format!("definitions/flows/{BLENDER_SCENE}.json"))?;
    file["flow_id"] = json!(ID);
    file["is_template"] = json!(false);
    for node in file["code_nodes"].as_array_mut().into_iter().flatten() {
        node["program"]["inputs"] = json!([{"name": "blender", "value": blender}]);
    }
    let config: FlowConfigFile = serde_json::from_value(file)?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    let (status, body) = send(&b.d, Method::POST, "/api/flows", graph).await?;
    if !status.is_success() {
        return Err(format!("flow: {status} {body}").into());
    }
    Ok(ID)
}

/// The files a session added on `main` since `start`.
fn added(ws: &Path, start: &str) -> TestResult<Vec<String>> {
    let range = format!("{}..main", start.trim());
    let names = git(ws, &["diff", "--name-only", "--diff-filter=A", &range])?;
    let mut names: Vec<String> = names.lines().map(str::to_owned).collect();
    names.sort();
    Ok(names)
}

/// The Blender example over a stand-in: step 1 finds it (`found` 1, `9.9.9`) before any agent
/// runs; the critic is handed the render's values and the idea, rejects the scene without a lamp
/// and approves it once the modeller adds one, so the loop ends on its condition in round 2;
/// `scene.py` changed and the picture and the Blender file are new on `main`, nothing else; each
/// of the two renders was headless, with factory settings and the job.
#[tokio::test]
async fn the_blender_scene_example_renders_until_the_critic_approves() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let plan = json!({"roles": {"agent-modeller": "modeller", "agent-critic": "critic"}});
    let b = Bench::new("blender-scene", plan, true).await?;
    let root = b.rec.parent().ok_or("no folder")?.to_owned();
    let flow = post_blender_flow(&b, &fake_blender(&root, 0)?).await?;
    let start = git(&b.ws, &["rev-parse", "main"])?;
    let brief = read("examples/blender-scene/example.json")?["brief"].clone();
    let brief = brief.as_str().ok_or("no brief")?;
    let sid = b.start(flow, brief, json!({})).await?;
    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );

    let found = b.results(&sid, "code-find-blender").await?;
    assert_eq!(
        found.first().map(|f| (&f["found"], &f["version"])),
        Some((&json!(1), &json!("9.9.9"))),
        "{found:?}"
    );
    assert_eq!(b.roles()?, ["modeller", "critic", "modeller", "critic"]);
    let calls = b.calls()?;
    let judged = calls[1]["prompt"].as_str().unwrap_or_default();
    assert!(
        judged.contains("rendered") && judged.contains(brief),
        "{judged}"
    );
    assert_eq!(
        b.loop_breaks(&sid, "loop-scene").await?,
        [json!({"round": 2, "reason": {"DataConditionMet": {"predicate_index": 0}}})]
    );
    assert_eq!(added(&b.ws, &start)?, ["render.png", "scene.blend"]);
    let changed = git(
        &b.ws,
        &["diff", "--name-only", &format!("{}..main", start.trim())],
    )?;
    assert_eq!(
        changed.lines().collect::<Vec<_>>(),
        ["render.png", "scene.blend", "scene.py"]
    );
    let picture = std::process::Command::new("git")
        .args(["-C", &b.ws.to_string_lossy(), "show", "main:render.png"])
        .output()?
        .stdout;
    assert!(
        picture.starts_with(b"\x89PNG\r\n\x1a\n"),
        "render.png is not a PNG"
    );
    let renders = blender_calls(&root)?;
    assert_eq!(renders.len(), 2, "{renders:?}");
    for args in &renders {
        for flag in ["--background", "--factory-startup", "--python"] {
            assert!(args.iter().any(|a| a == flag), "{flag} in {args:?}");
        }
    }
    b.d.shutdown().await;
    Ok(())
}

/// A critic that never approves: the loop ends on its cap after round 3, the session still
/// completes, and the third round's picture is the one on `main`.
#[tokio::test]
async fn the_blender_scene_example_ends_after_three_rounds_with_its_last_picture() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let plan = json!({"roles": {"agent-modeller": "modeller", "agent-critic": "critic"},
        "critic": "always_reject"});
    let b = Bench::new("blender-scene", plan, true).await?;
    let root = b.rec.parent().ok_or("no folder")?.to_owned();
    let flow = post_blender_flow(&b, &fake_blender(&root, 0)?).await?;
    let start = git(&b.ws, &["rev-parse", "main"])?;
    let sid = b.start(flow, "A desk with a lamp.", json!({})).await?;
    let s = b.ended(&sid).await?;
    assert_eq!(
        s.status,
        SessionStatus::Completed,
        "{}{:?}",
        b.errors(),
        s.turns
    );
    assert_eq!(b.roles()?.iter().filter(|r| *r == "critic").count(), 3);
    assert_eq!(
        b.loop_breaks(&sid, "loop-scene").await?,
        [json!({"round": 3, "reason": "MaxIterationsReached"})]
    );
    assert_eq!(blender_calls(&root)?.len(), 3);
    assert_eq!(added(&b.ws, &start)?, ["render.png", "scene.blend"]);
    let scene = git(&b.ws, &["show", "main:scene.py"])?;
    assert!(scene.contains("# Take 3"), "{scene}");
    b.d.shutdown().await;
    Ok(())
}

/// The two programs say plainly what went wrong, as their nodes run them: a Blender that is not
/// there is the one plain line and exit 1 for both; a scene that imports `os`, or does not parse,
/// is `rendered` 0 with the reason and Blender is not started; a Blender that takes too long is
/// stopped after `--timeout` and said so.
#[tokio::test]
async fn the_blender_launcher_says_plainly_what_went_wrong() -> TestResult {
    if !has_python3() {
        eprintln!("skipped: no python3");
        return Ok(());
    }
    let tmp = tempfile::TempDir::new()?;
    let dir = tmp.path().join("project");
    copy_tree(&repo("examples/blender-scene/project"), &dir)?;
    let not_there =
        "Blender was not found. Install it from blender.org, or set BLENDER to its path.";
    for file in ["find_blender.py", "render.py"] {
        let (ok, _, said) = run_blender_program(&dir, file, &[], &tmp.path().join("nothing"))?;
        assert!(!ok && said == not_there, "{file}: {said}");
    }
    let blender = fake_blender(tmp.path(), 0)?;
    let (ok, found, _) = run_blender_program(&dir, "find_blender.py", &[], &blender)?;
    assert!(ok, "{found}");
    assert_eq!(
        (&found["found"], &found["version"], &found["how"]),
        (&json!(1), &json!("9.9.9"), &json!("BLENDER"))
    );

    for (scene, reason) in [
        ("import bpy\nimport os\n", "imports os"),
        ("def (\n", "line 1"),
    ] {
        std::fs::write(dir.join("scene.py"), scene)?;
        let (ok, result, _) = run_blender_program(&dir, "render.py", &[], &blender)?;
        assert!(ok && result["rendered"] == 0, "{result}");
        assert!(
            result["notes"]
                .as_str()
                .unwrap_or_default()
                .contains(reason),
            "{result}"
        );
    }
    assert!(
        blender_calls(tmp.path())?.is_empty(),
        "Blender was started for a refused scene"
    );

    std::fs::copy(
        repo("examples/blender-scene/project/scene.py"),
        dir.join("scene.py"),
    )?;
    let slow = fake_blender(tmp.path(), 5)?;
    let (ok, result, _) = run_blender_program(&dir, "render.py", &["--timeout", "1"], &slow)?;
    assert!(ok && result["rendered"] == 0, "{result}");
    assert!(
        result["notes"]
            .as_str()
            .unwrap_or_default()
            .contains("took longer"),
        "{result}"
    );

    let (ok, result, _) = run_blender_program(&dir, "render.py", &[], &blender)?;
    assert!(
        ok && result["rendered"] == 1 && result["file"] == "render.png",
        "{result}"
    );
    assert_eq!(result["objects"], 2, "{result}");
    Ok(())
}

/// The hand check, run by name only and never in a gate: the real Blender of this machine (found
/// as the example finds it) renders the starter scene of the example in a scratch copy, headless
/// and with factory settings. `cargo test -p flow-daemon --test examples_run_integration --
/// --ignored a_real_blender_renders_the_starter_scene`
#[test]
#[ignore = "starts the real Blender; run by name only"]
fn a_real_blender_renders_the_starter_scene() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let dir = tmp.path().join("project");
    copy_tree(&repo("examples/blender-scene/project"), &dir)?;
    let (ok, printed, said) = python(&dir, &["render.py"])?;
    assert!(ok, "{printed}{said}");
    assert!(printed.contains("{\"rendered\": 1}"), "{printed}");
    let picture = std::fs::read(dir.join("render.png"))?;
    assert!(picture.starts_with(b"\x89PNG\r\n\x1a\n") && picture.len() > 10_000);
    assert!(!dir.join("scene.blend1").exists() && !dir.join("__pycache__").exists());
    Ok(())
}
